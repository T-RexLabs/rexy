use super::{document::Document, INTERRUPTED};
use std::collections::VecDeque;
use std::sync::{Arc, Condvar, Mutex, MutexGuard, PoisonError};
use std::time::Duration;

// Leave room for a maximum-density 1 MiB note without limiting mixed notes to two revisions.
const RETAINED_BYTES: usize = 16 * 1024 * 1024;
const RECENT_REVISIONS: usize = 16;
const CANCEL_POLL: Duration = Duration::from_millis(10);

#[derive(Default)]
pub(super) struct Documents {
    state: Mutex<State>,
    ready: Condvar,
}

#[derive(Default)]
struct State {
    recent: VecDeque<Cached>,
    bytes: usize,
    parsing: bool,
}

struct Cached {
    revision: String,
    document: Arc<Document>,
    bytes: usize,
}

impl Cached {
    fn new(revision: &str, document: &Arc<Document>) -> Self {
        let revision = revision.to_owned();
        let bytes = document.retained_bytes() + revision.capacity();
        Self {
            revision,
            document: Arc::clone(document),
            bytes,
        }
    }
}

impl Documents {
    // The caller must compute the revision from these bytes after checking access to the file.
    pub(super) fn get(
        &self,
        revision: &str,
        text: &str,
        stop: &impl Fn() -> bool,
    ) -> Result<Arc<Document>, &'static str> {
        loop {
            if stop() {
                return Err(INTERRUPTED);
            }
            let mut state = self.lock();
            if let Some(document) = state.use_recent(revision) {
                return Ok(document);
            }

            // A single parser also bounds parser scratch space across distinct concurrent misses.
            if !state.parsing {
                state.parsing = true;
                drop(state);
                return ParseSlot(self).parse(revision, text, stop);
            }
            let waited = self.ready.wait_timeout(state, CANCEL_POLL);
            drop(waited.unwrap_or_else(PoisonError::into_inner));
        }
    }

    fn lock(&self) -> MutexGuard<'_, State> {
        self.state.lock().unwrap_or_else(PoisonError::into_inner)
    }
}

impl State {
    fn use_recent(&mut self, revision: &str) -> Option<Arc<Document>> {
        let index = self
            .recent
            .iter()
            .position(|entry| entry.revision == revision)?;
        let entry = self.recent.remove(index)?;
        let document = Arc::clone(&entry.document);
        self.recent.push_front(entry);
        Some(document)
    }

    fn remember(&mut self, entry: Cached, budget: usize) -> Vec<Cached> {
        if entry.bytes > budget {
            return vec![entry];
        }
        let mut evicted = Vec::new();
        while self.bytes > budget - entry.bytes || self.recent.len() == RECENT_REVISIONS {
            let Some(oldest) = self.recent.pop_back() else {
                break;
            };
            self.bytes -= oldest.bytes;
            evicted.push(oldest);
        }
        self.bytes += entry.bytes;
        self.recent.push_front(entry);
        evicted
    }
}

struct ParseSlot<'a>(&'a Documents);

impl ParseSlot<'_> {
    fn parse(
        self,
        revision: &str,
        text: &str,
        stop: &impl Fn() -> bool,
    ) -> Result<Arc<Document>, &'static str> {
        let document = Arc::new(Document::parse(text, stop)?);
        let entry = Cached::new(revision, &document);
        let evicted = self.0.lock().remember(entry, RETAINED_BYTES);
        drop(evicted);
        Ok(document)
    }
}

impl Drop for ParseSlot<'_> {
    fn drop(&mut self) {
        self.0.lock().parsing = false;
        self.0.ready.notify_all();
    }
}

#[cfg(test)]
mod tests {
    use super::{
        Cached, Document, Documents, State, INTERRUPTED, RECENT_REVISIONS, RETAINED_BYTES,
    };
    use crate::workspace::text_revision;
    use std::cell::Cell;
    use std::sync::{mpsc, Arc};
    use std::time::Duration;

    #[test]
    fn alternating_revisions_reuse_the_parsed_documents() -> Result<(), &'static str> {
        let documents = Documents::default();
        let notes = ["# One\n\nText", "# Two\n\n- Item", "# Three\n\n> Quote"];
        let revisions = notes.map(text_revision);
        let first = documents.get(&revisions[0], notes[0], &|| false)?;
        let second = documents.get(&revisions[1], notes[1], &|| false)?;
        let third = documents.get(&revisions[2], notes[2], &|| false)?;

        for ((text, revision), original) in notes.iter().zip(&revisions).zip([first, second, third])
        {
            let reused = documents.get(revision, text, &|| false)?;
            assert!(Arc::ptr_eq(&original, &reused));
        }
        Ok(())
    }

    #[test]
    fn byte_budget_evicts_the_least_recently_used_revision() -> Result<(), &'static str> {
        let mut state = State::default();
        let document = Arc::new(Document::parse("# Title\n", &|| false)?);
        let one = Cached::new("one", &document);
        let two = Cached::new("two", &document);
        let three = Cached::new("new", &document);
        let budget = one.bytes + two.bytes;

        assert!(state.remember(one, budget).is_empty());
        assert!(state.remember(two, budget).is_empty());
        assert!(state.use_recent("one").is_some());

        let evicted = state.remember(three, budget);
        assert_eq!(evicted.len(), 1);
        assert_eq!(evicted[0].revision, "two");
        assert_eq!(state.bytes, budget);
        assert!(state.use_recent("one").is_some());
        assert!(state.use_recent("new").is_some());
        Ok(())
    }

    #[test]
    fn count_cap_evicts_even_when_the_byte_budget_has_room() -> Result<(), &'static str> {
        let documents = Documents::default();
        let first_revision = text_revision("note 0");
        let first = documents.get(&first_revision, "note 0", &|| false)?;
        for index in 1..=RECENT_REVISIONS {
            let text = format!("note {index}");
            documents.get(&text_revision(&text), &text, &|| false)?;
        }

        let reloaded = documents.get(&first_revision, "note 0", &|| false)?;
        assert!(!Arc::ptr_eq(&first, &reloaded));
        let state = documents.lock();
        assert_eq!(state.recent.len(), RECENT_REVISIONS);
        assert!(state.bytes < RETAINED_BYTES);
        Ok(())
    }

    #[test]
    fn maximum_size_empty_heading_document_fits_and_is_reused() -> Result<(), &'static str> {
        let documents = Documents::default();
        let headings = 512 * 1024;
        let text = "#\n".repeat(headings);
        let revision = text_revision(&text);
        let parsed = documents.get(&revision, &text, &|| false)?;
        let reused = documents.get(&revision, &text, &|| false)?;

        let last = format!("section:{}", headings - 1);
        assert_eq!(parsed.range(&last)?, text.len() - 2..text.len());
        assert!(Arc::ptr_eq(&parsed, &reused));
        assert!(documents.lock().bytes <= RETAINED_BYTES);
        Ok(())
    }

    #[test]
    fn interrupted_parse_does_not_publish_and_can_be_retried() -> Result<(), &'static str> {
        let documents = Documents::default();
        let text = "**x** ".repeat(1024);
        let revision = text_revision(&text);
        let polls = Cell::new(0);
        let interrupted = documents.get(&revision, &text, &|| {
            polls.set(polls.get() + 1);
            // After the cache check and parser entry check, stop at the first event poll.
            polls.get() == 3
        });

        assert!(matches!(interrupted, Err(INTERRUPTED)));
        assert!(documents.lock().recent.is_empty());
        let parsed = documents.get(&revision, &text, &|| false)?;
        assert!(parsed.range("block:0")?.contains(&0));
        assert!(matches!(
            documents.get(&revision, &text, &|| true),
            Err(INTERRUPTED)
        ));
        let reused = documents.get(&revision, &text, &|| false)?;
        assert!(Arc::ptr_eq(&parsed, &reused));
        Ok(())
    }

    #[test]
    fn same_revision_waiters_can_cancel_or_reuse_the_in_flight_parse() -> Result<(), &'static str> {
        let documents = Documents::default();
        let text = "# Concurrent\n";
        let revision = text_revision(text);
        let (started_tx, started_rx) = mpsc::channel();
        let (release_tx, release_rx) = mpsc::channel();
        let timeout = Duration::from_secs(5);

        std::thread::scope(|scope| {
            let producer_documents = &documents;
            let producer_revision = &revision;
            let producer = scope.spawn(move || {
                let polls = Cell::new(0);
                producer_documents.get(producer_revision, text, &|| {
                    polls.set(polls.get() + 1);
                    if polls.get() != 2 {
                        return false;
                    }
                    started_tx.send(()).is_err() || release_rx.recv_timeout(timeout).is_err()
                })
            });
            started_rx
                .recv_timeout(timeout)
                .map_err(|_| "parse did not start")?;

            let waiting = Cell::new(false);
            let interrupted = documents.get(&revision, text, &|| waiting.replace(true));
            assert!(matches!(interrupted, Err(INTERRUPTED)));

            let polls = Cell::new(0);
            let reused = documents.get(&revision, text, &|| {
                polls.set(polls.get() + 1);
                polls.get() == 2 && release_tx.send(()).is_err()
            })?;
            let parsed = producer.join().map_err(|_| "parser thread panicked")??;
            assert!(Arc::ptr_eq(&parsed, &reused));
            Ok(())
        })
    }
}
