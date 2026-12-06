//! Reveals a streamed reply at a readable pace.
//!
//! The server sends the draft as a growing text. Chunks can be large or late,
//! so showing each one as it lands makes the reply jump. The pacer commits one
//! unit of text per tick, and drains a growing backlog faster. The idea follows
//! the two-speed policy of the Codex TUI: steady while the backlog is short,
//! catching up when it is old or deep.

use std::{
    collections::VecDeque,
    time::{Duration, Instant},
};

/// Time between two commits.
const TICK: Duration = Duration::from_millis(50);
/// A backlog whose oldest text is this old is drained faster.
const CATCH_UP_AGE: Duration = Duration::from_millis(120);
/// A backlog this many units deep is drained faster.
const CATCH_UP_UNITS: usize = 8;
/// Longest unit that ends without a newline.
const UNIT_BYTES: usize = 72;

/// Decides how much of the streamed draft is visible.
#[derive(Default)]
pub(crate) struct Pacer {
    full: String,
    shown: usize,
    /// End offset and arrival time of each received chunk, oldest first.
    arrivals: VecDeque<(usize, Instant)>,
    committed: Option<Instant>,
}

impl Pacer {
    /// Sets the draft the server reports now. `None` ends the stream, and the
    /// saved reply takes over in full.
    pub(crate) fn target(&mut self, text: Option<String>, now: Instant) {
        let Some(text) = text else {
            *self = Self::default();
            return;
        };
        if text == self.full {
            return;
        }
        if !text.starts_with(&self.full[..self.shown]) {
            *self = Self::default();
        }
        self.full = text;
        self.arrivals.push_back((self.full.len(), now));
    }

    /// Commits text that is due at `now`. Returns whether the visible text grew.
    pub(crate) fn advance(&mut self, now: Instant) -> bool {
        if self.shown >= self.full.len() {
            return false;
        }
        if self
            .committed
            .is_some_and(|at| now.duration_since(at) < TICK)
        {
            return false;
        }
        let end = if self.catching_up(now) {
            self.catch_up_end()
        } else {
            unit_end(&self.full, self.shown)
        };
        self.shown = end;
        self.committed = Some(now);
        while self
            .arrivals
            .front()
            .is_some_and(|(end, _)| *end <= self.shown)
        {
            self.arrivals.pop_front();
        }
        true
    }

    /// Returns the text to show, or `None` when no stream is active.
    pub(crate) fn visible(&self) -> Option<&str> {
        (!self.full.is_empty() && self.shown > 0).then(|| &self.full[..self.shown])
    }

    /// Returns how long until the next commit, or `None` when nothing waits.
    pub(crate) fn next_due(&self, now: Instant) -> Option<Duration> {
        if self.shown >= self.full.len() {
            return None;
        }
        Some(self.committed.map_or(Duration::ZERO, |at| {
            TICK.saturating_sub(now.duration_since(at))
        }))
    }

    fn catching_up(&self, now: Instant) -> bool {
        let old = self
            .arrivals
            .front()
            .is_some_and(|(_, arrived)| now.duration_since(*arrived) >= CATCH_UP_AGE);
        old || self.backlog_units(CATCH_UP_UNITS) >= CATCH_UP_UNITS
    }

    /// Counts backlog units, stopping at `limit`.
    fn backlog_units(&self, limit: usize) -> usize {
        let mut at = self.shown;
        let mut units = 0;
        while at < self.full.len() && units < limit {
            at = unit_end(&self.full, at);
            units += 1;
        }
        units
    }

    /// Ends a catch-up commit at the unit boundary nearest half the backlog.
    fn catch_up_end(&self) -> usize {
        let half = self.shown + (self.full.len() - self.shown).div_ceil(2);
        let mut end = unit_end(&self.full, self.shown);
        while end < half {
            end = unit_end(&self.full, end);
        }
        end
    }
}

/// Returns the end of the unit that starts at `from`. A unit is a line, a
/// stretch of at most `UNIT_BYTES` ending at a space, or a short unfinished tail.
fn unit_end(text: &str, from: usize) -> usize {
    let rest = &text[from..];
    let mut limit = rest.len().min(UNIT_BYTES);
    while !rest.is_char_boundary(limit) {
        limit -= 1;
    }
    if let Some(newline) = rest[..limit].find('\n') {
        return from + newline + 1;
    }
    if rest.len() <= UNIT_BYTES {
        return text.len();
    }
    match rest[..limit].rfind(char::is_whitespace) {
        Some(space) if space > 0 => from + space + 1,
        _ => from + limit.max(1),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fmt::Write as _;

    fn lines(count: usize) -> String {
        (0..count).fold(String::new(), |mut text, line| {
            let _ = writeln!(text, "line {line} of a long streamed reply");
            text
        })
    }

    #[test]
    fn a_large_chunk_is_revealed_progressively_and_ends_complete() {
        let start = Instant::now();
        let text = lines(40);
        let mut pacer = Pacer::default();
        pacer.target(Some(text.clone()), start);

        let mut lengths = Vec::new();
        let mut now = start;
        while pacer.next_due(now).is_some() {
            now += Duration::from_millis(50);
            if pacer.advance(now) {
                lengths.push(pacer.visible().map_or(0, str::len));
            }
        }

        assert!(lengths.len() > 3, "revealed in {} steps", lengths.len());
        assert!(
            lengths[0] < text.len() * 3 / 4,
            "the first step is not everything"
        );
        assert!(lengths.windows(2).all(|pair| pair[0] < pair[1]));
        assert_eq!(pacer.visible(), Some(text.as_str()));
        assert!(
            lengths.len() <= 14,
            "catch-up drains 40 lines in {} steps",
            lengths.len()
        );
    }

    #[test]
    fn a_short_backlog_reveals_one_unit_per_tick() {
        let start = Instant::now();
        let mut pacer = Pacer::default();
        pacer.target(Some(lines(3)), start);

        assert!(pacer.advance(start));
        let first = pacer.visible().map(str::to_owned);
        assert_eq!(first.as_deref(), Some("line 0 of a long streamed reply\n"));
        assert!(
            !pacer.advance(start + Duration::from_millis(10)),
            "ticks are paced"
        );
        assert!(pacer.advance(start + Duration::from_millis(50)));
        assert_eq!(
            pacer.visible().map(str::len),
            Some(2 * first.map_or(0, |text| text.len()))
        );
    }

    #[test]
    fn an_old_backlog_catches_up_even_when_shallow() {
        let start = Instant::now();
        let mut pacer = Pacer::default();
        pacer.target(Some(lines(4)), start);
        assert!(pacer.advance(start));
        let slow = start + Duration::from_millis(200);

        assert!(pacer.advance(slow));

        let shown = pacer.visible().map_or(0, str::len);
        assert!(shown > 2 * "line 0 of a long streamed reply\n".len());
    }

    #[test]
    fn the_end_of_the_stream_clears_the_draft_immediately() {
        let start = Instant::now();
        let mut pacer = Pacer::default();
        pacer.target(Some(lines(40)), start);
        pacer.advance(start);
        assert!(pacer.visible().is_some());

        pacer.target(None, start + Duration::from_millis(10));

        assert_eq!(pacer.visible(), None);
        assert_eq!(pacer.next_due(start), None);
    }

    #[test]
    fn growing_text_extends_what_is_visible_and_a_rewrite_starts_over() {
        let start = Instant::now();
        let mut pacer = Pacer::default();
        pacer.target(Some("alpha beta".into()), start);
        pacer.advance(start);
        assert_eq!(pacer.visible(), Some("alpha beta"));

        pacer.target(Some("alpha beta gamma".into()), start);
        pacer.advance(start + Duration::from_millis(50));
        assert_eq!(pacer.visible(), Some("alpha beta gamma"));

        pacer.target(Some("different".into()), start);
        assert_eq!(pacer.visible(), None);
        pacer.advance(start + Duration::from_millis(100));
        assert_eq!(pacer.visible(), Some("different"));
    }

    #[test]
    fn a_long_line_is_cut_at_a_space_inside_a_character_safe_unit() {
        let text = "wörd ".repeat(40);
        let end = unit_end(&text, 0);

        assert!(end <= UNIT_BYTES);
        assert!(text.is_char_boundary(end));
        assert!(text[..end].ends_with(' '));
    }
}
