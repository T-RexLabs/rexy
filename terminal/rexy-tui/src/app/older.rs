//! Load older history on demand. Only the forward event stream owns live state.

use super::{App, Phase, Unanswered};
use crate::{actions::Action, connection::Connection};
use rexy_protocol::{Call, EarlierHistory};
use std::io;

#[derive(Default)]
pub(super) struct Older {
    pub(super) through: i64,
    pub(super) want_page: bool,
    read: ReadState,
    pub(super) recover_message: Option<String>,
    pending: Option<Pending>,
}

#[derive(Default, Eq, PartialEq)]
enum ReadState {
    #[default]
    Idle,
    Reading,
    Failed,
}

pub(super) enum Pending {
    Command(Action, String),
    PreviousTurn,
    ToggleActivity(i64),
}

impl Older {
    pub(super) fn accepts(&self, through: i64) -> bool {
        self.read == ReadState::Reading && self.through == through
    }

    pub(super) fn retry(&mut self) {
        if self.read == ReadState::Failed {
            self.read = ReadState::Idle;
        }
    }

    fn failed(&mut self) {
        self.read = ReadState::Failed;
        self.want_page = false;
        self.pending = None;
    }
}

impl App {
    pub(crate) fn loading_history(&self) -> bool {
        self.replaying
            || self.older.read == ReadState::Reading
            || self.unanswered.contains(&Unanswered::Open)
    }

    pub(crate) fn partial_activity(&self, turn: i64) -> bool {
        self.activity.missing_turn_start(turn, self.older.through)
    }

    pub(super) fn toggle_activity(&mut self, turn: i64, connection: &Connection) -> io::Result<()> {
        if self.partial_activity(turn) {
            return self.defer_history(Pending::ToggleActivity(turn), connection);
        }
        self.activity.toggle_turn(turn);
        Ok(())
    }

    pub(super) fn cancel_history_action(&mut self) {
        self.older.retry();
        if self.older.pending.take().is_some() {
            self.status = None;
        }
    }

    pub(super) fn history_action(
        &mut self,
        action: Action,
        arguments: &str,
        connection: &Connection,
    ) -> io::Result<()> {
        if self.older.through > 0 {
            return self.defer_history(Pending::Command(action, arguments.into()), connection);
        }
        match action {
            Action::Context => {
                self.session_call(|session| Call::SessionContext { session }, connection)?;
            }
            Action::Activity => self.show_activity(),
            Action::TaskResult => self.show_task_result(arguments),
            _ => return Err(io::Error::other("Unexpected history action")),
        }
        Ok(())
    }

    pub(super) fn reject_earlier(&mut self, session: &str, through: i64, message: String) {
        if self.session.as_deref() == Some(session) && self.older.accepts(through) {
            self.older.failed();
            self.status = None;
            self.error = Some(message);
        }
    }

    pub(super) fn defer_history(
        &mut self,
        action: Pending,
        connection: &Connection,
    ) -> io::Result<()> {
        self.older.pending = Some(action);
        self.status = Some("Loading earlier history…".into());
        self.request_older(connection)
    }

    pub(crate) fn request_older(&mut self, connection: &Connection) -> io::Result<()> {
        let Some(session) = &self.session else {
            return Ok(());
        };
        if self.older.through > 0
            && self.older.read == ReadState::Idle
            && self.phase != Phase::Disconnected
            && !self.unanswered.contains(&Unanswered::Open)
            && (self.older.want_page
                || self.older.pending.is_some()
                || self.search.is_some()
                || self.older.recover_message.is_some())
        {
            connection.send(Call::Earlier {
                session: session.clone(),
                through: self.older.through,
            })?;
            self.older.read = ReadState::Reading;
            self.older.want_page = false;
        }
        Ok(())
    }

    pub(super) fn earlier_reply(
        &mut self,
        mut page: EarlierHistory,
        connection: &Connection,
    ) -> io::Result<()> {
        let after = page.earlier_through;
        if after < 0 || after >= page.through || page.through != self.older.through {
            return Err(io::Error::other(
                "Server returned an invalid earlier history window",
            ));
        }
        if !page.sub_agent_results.is_empty() {
            page.events.append(&mut page.sub_agent_results);
            page.events.sort_unstable_by_key(|event| event.sequence);
        }
        if page
            .events
            .iter()
            .any(|event| event.sequence <= after || event.sequence > page.through)
        {
            return Err(io::Error::other(
                "Server returned an event outside its earlier history window",
            ));
        }
        self.older.through = after;
        self.older.read = ReadState::Idle;
        let live = self.activity.live;
        self.activity.live = false;
        self.activity.ingest_updates(page.updates, page.through);
        self.activity
            .ingest_records(page.records, page.tool_calls, after, page.through);
        // Everything before this window came from the opening exchange. It can
        // overlap older pages when many tools ran between a prompt and its reply.
        let overlap = self
            .transcript
            .partition_point(|line| line.sequence <= page.through);
        let mut newer = self.transcript.split_off(overlap);
        for event in page.events {
            if self.transcript[..overlap]
                .iter()
                .any(|line| line.sequence == event.sequence)
            {
                continue;
            }
            if let rexy_protocol::EventItem::User { message_id, .. } = &event.item {
                if self.older.recover_message.as_ref() == Some(message_id) {
                    self.observe_sent_draft(message_id);
                    self.older.recover_message = None;
                }
            }
            let anchor = rexy_protocol::Conversation::anchor(&page.replies, event.sequence);
            self.record_event(event, anchor, true);
        }
        self.activity.live = live;
        self.transcript.sort_by_key(|line| line.sequence);
        self.transcript.append(&mut newer);
        if after == 0 {
            self.older.recover_message = None;
            if self.older.pending.is_some() {
                self.status = None;
            }
            match self.older.pending.take() {
                Some(Pending::Command(action, arguments)) => {
                    self.history_action(action, &arguments, connection)?;
                }
                Some(Pending::PreviousTurn) => self.navigate_turn(false),
                Some(Pending::ToggleActivity(record)) => {
                    let turn = self
                        .activity
                        .turns(i64::MAX)
                        .into_iter()
                        .rfind(|turn| turn.id <= record)
                        .map(|turn| turn.id);
                    if let Some(turn) = turn {
                        self.activity.toggle_turn(turn);
                    }
                }
                None => {}
            }
        }
        self.request_older(connection)
    }
}
