//! Event ingestion: polling, pushed progress, saved events, and the paced draft.

use super::{App, Draft, Line, LineKind, MessageMetadata, Phase, Submission, Unanswered};
use crate::connection::Connection;
use rexy_protocol::{Call, EventItem, EventPage, ImprovementCall};
use std::{io, rc::Rc, time::Duration, time::Instant};

impl App {
    /// Services the UI and fetches new events now.
    pub(crate) fn refresh(&mut self, connection: &Connection) -> io::Result<()> {
        self.refresh_with(connection, true)
    }

    /// The timer tick. While the server pushes progress, the event poll is
    /// only a fallback and runs less often.
    pub(crate) fn tick(&mut self, connection: &Connection) -> io::Result<()> {
        self.poll_model_catalog(connection)?;
        let poll = self.following.poll_due(Instant::now());
        self.refresh_with(connection, poll)
    }

    pub(super) fn refresh_with(
        &mut self,
        connection: &Connection,
        poll_events: bool,
    ) -> io::Result<()> {
        // View callbacks run while drawing, so their effects wait for this tick.
        self.request_older(connection)?;
        self.ui.run_timers(Instant::now());
        self.apply_ui_effects(connection)?;
        if poll_events {
            self.request_events(connection)?;
        }
        if let Some(session) = &self.session {
            if self.phase != Phase::Disconnected
                && self.improvement_poll.is_none()
                && self.training_poll.is_none()
                && Instant::now() >= self.next_improvement_poll
            {
                if let Some(id) = self.watched_draft() {
                    connection.send(Call::Improvement {
                        session: session.clone(),
                        request: ImprovementCall::DraftStatus { id },
                    })?;
                    self.improvement_poll = Some((session.clone(), id));
                    self.next_improvement_poll = Instant::now() + Duration::from_secs(1);
                } else if let Some(id) = self.watched_training() {
                    connection.send(Call::Improvement {
                        session: session.clone(),
                        request: ImprovementCall::TrainingStatus { id },
                    })?;
                    self.training_poll = Some((session.clone(), id));
                    self.next_improvement_poll = Instant::now() + Duration::from_secs(1);
                }
            }
        }
        Ok(())
    }

    /// Asks for events after the cursor unless a read is already in flight.
    pub(super) fn request_events(&mut self, connection: &Connection) -> io::Result<()> {
        let Some(session) = &self.session else {
            return Ok(());
        };
        if self.phase != Phase::Disconnected
            && !self.unanswered.contains(&Unanswered::History)
            && !self.unanswered.contains(&Unanswered::Open)
        {
            connection.send(Call::Events {
                session: session.clone(),
                after: self.cursor,
            })?;
            self.unanswered.insert(Unanswered::History);
            self.following.polled(Instant::now());
        }
        Ok(())
    }

    pub(super) fn subscribed(&mut self, session: &str) {
        if self.session.as_deref() == Some(session) {
            self.following.subscribed();
        }
    }

    /// An older server cannot push, so the timer poll stays at its full rate.
    #[allow(
        clippy::unnecessary_wraps,
        reason = "Matches the notice handler's result"
    )]
    pub(super) fn subscription_rejected(&mut self) -> io::Result<()> {
        self.following.unsupported();
        Ok(())
    }

    /// Reads the change the server reported. A read in flight may have missed
    /// it, so the reply to that read triggers one more.
    pub(super) fn progress(&mut self, session: &str, connection: &Connection) -> io::Result<()> {
        if self.session.as_deref() != Some(session) {
            return Ok(());
        }
        if self.unanswered.contains(&Unanswered::History)
            || self.unanswered.contains(&Unanswered::Open)
        {
            self.following.missed();
            return Ok(());
        }
        self.request_events(connection)
    }

    /// Advances the paced draft. Returns whether more text became visible.
    pub(crate) fn pace_draft(&mut self, now: Instant) -> bool {
        if !self.pacer.advance(now) {
            return false;
        }
        self.show_paced_draft();
        true
    }

    /// Returns how long until the paced draft reveals more text.
    pub(crate) fn pace_due(&self, now: Instant) -> Option<Duration> {
        self.pacer.next_due(now)
    }

    pub(super) fn show_paced_draft(&mut self) {
        let text = self.pacer.visible();
        if self.draft.as_ref().map(|draft| draft.text.as_str()) != text {
            self.draft =
                text.map(|text| Rc::new(Draft::new(text.to_owned(), self.ui.theme.markdown)));
        }
    }

    pub(super) fn clear_draft(&mut self) {
        self.pacer.target(None, Instant::now());
        self.draft = None;
    }

    pub(super) fn watched_draft(&self) -> Option<i64> {
        self.result.as_ref()?.improvement_actions.watched_draft
    }

    pub(super) fn watched_training(&self) -> Option<i64> {
        self.result.as_ref()?.improvement_actions.watched_training
    }

    pub(super) fn take_training_poll(
        &mut self,
        session: &str,
        request: &ImprovementCall,
    ) -> Option<i64> {
        let ImprovementCall::TrainingStatus { id } = request else {
            return None;
        };
        if self
            .training_poll
            .as_ref()
            .is_some_and(|(owner, run)| owner == session && run == id)
        {
            self.training_poll = None;
            return Some(*id);
        }
        None
    }

    pub(super) fn take_improvement_poll(
        &mut self,
        session: &str,
        request: &ImprovementCall,
    ) -> Option<i64> {
        let ImprovementCall::DraftStatus { id } = request else {
            return None;
        };
        if self
            .improvement_poll
            .as_ref()
            .is_some_and(|(owner, draft)| owner == session && draft == id)
        {
            self.improvement_poll = None;
            return Some(*id);
        }
        None
    }

    pub(super) fn events(
        &mut self,
        mut page: EventPage,
        connection: &Connection,
    ) -> io::Result<()> {
        self.update_workspace_policy(&mut page);
        self.current_model = page.model;
        self.context_window_tokens = page.context_window_tokens;
        self.current_provider = page.model_provider;
        self.pending_findings = page.pending_findings;
        if !page.more {
            self.work_goal = page.work_goal;
            self.delegation = page.delegation;
            self.verification = page.verification;
            self.suspended_children = page.suspended_children;
            self.child_reviews = page.child_reviews;
            self.activity.observe_edits(&page.edits);
            self.improvement_suggestion = page.improvement_suggestion;
        }
        self.edits.update(page.edits);
        let action = self.commands.update(page.commands);
        self.command_action(action, connection)?;
        if page.through < self.cursor {
            return Err(io::Error::other(
                "Server returned an invalid history cursor",
            ));
        }
        self.activity.ingest_updates(page.updates, page.through);
        let detailed = page.activity.is_some();
        if let Some(activity) = page.activity {
            self.activity.ingest(activity, self.cursor, page.through);
        }
        if !page.task_events.is_empty() || !page.sub_agent_results.is_empty() {
            page.events.append(&mut page.task_events);
            page.events.append(&mut page.sub_agent_results);
            page.events.sort_unstable_by_key(|event| event.sequence);
        }
        for event in page.events {
            if event.sequence <= self.cursor || event.sequence > page.through {
                return Err(io::Error::other(
                    "Server returned an invalid event sequence",
                ));
            }
            self.cursor = event.sequence;
            let sequence = event.sequence;
            let anchor = page.conversation.as_ref().map_or(sequence, |view| {
                rexy_protocol::Conversation::anchor(&view.replies, sequence)
            });
            self.append_event(event, anchor, detailed);
        }
        self.cursor = page.through;
        self.paused = page.paused;
        self.replaying = page.more;
        // Events recorded before this point belong to the replayed history.
        self.activity.live |= !page.more;
        if !page.more && self.submission == Submission::Acknowledged {
            self.submission = Submission::Idle;
        }
        self.update_draft(page.draft);
        self.conversation = if page.more { None } else { page.conversation };
        if page.more {
            self.refresh(connection)?;
        } else if self.paused && !matches!(self.phase, Phase::Stopped(_)) {
            self.phase = match self.phase {
                Phase::Running | Phase::Pausing => Phase::Pausing,
                _ => Phase::Paused,
            };
        } else if self.phase == Phase::Paused {
            self.phase = Phase::Ready;
        }
        if !page.more {
            self.update_question(page.question);
        }
        Ok(())
    }

    pub(super) fn append_event(
        &mut self,
        event: rexy_protocol::Event,
        anchor: i64,
        detailed: bool,
    ) {
        match &event.item {
            EventItem::Started => {
                self.activity.paused_elapsed_ms = None;
                self.suspension_detail = None;
                self.phase = Phase::Running;
            }
            EventItem::Ended if matches!(self.phase, Phase::Running | Phase::Pausing) => {
                self.phase = Phase::Ready;
            }
            EventItem::Suspended { reason, .. } if reason == "user_paused" => {
                self.activity.paused_elapsed_ms = event.turn_elapsed_ms;
                self.phase = Phase::Paused;
            }
            EventItem::Suspended { reason, .. }
                if matches!(reason.as_str(), "shutdown_requested" | "next_model_route") =>
            {
                self.suspension_detail = None;
                self.phase = Phase::Queued;
            }
            EventItem::Suspended { reason, .. } if reason == "subagent_wait" => {
                self.phase = Phase::WaitingForAgent;
                self.suspension_detail = None;
            }
            EventItem::Suspended { reason, detail } => {
                self.phase = if reason == "provider_retry_scheduled" {
                    Phase::Queued
                } else {
                    Phase::Stopped(reason.clone())
                };
                self.suspension_detail.clone_from(detail);
            }
            EventItem::User { message_id, .. } => self.observe_sent_draft(message_id),
            _ => {}
        }
        self.record_event(event, anchor, detailed);
    }

    /// Inserts immutable history without changing the live run or its draft.
    pub(super) fn record_event(
        &mut self,
        event: rexy_protocol::Event,
        anchor: i64,
        detailed: bool,
    ) {
        let sequence = event.sequence;
        let metadata = MessageMetadata {
            at_ms: event.at_ms,
            generation: event.generation,
            turn_elapsed_ms: event.turn_elapsed_ms,
        };
        self.add_edit_diff(event.edit_diff, event.edit_diff_id, sequence, anchor);
        match event.item {
            EventItem::Task { update } => {
                let source = update.source_sequence;
                if crate::task_result::stopped_before_verification(&update) {
                    self.activity.observe_task_stop(sequence, source);
                }
                self.tasks
                    .entry(source)
                    .or_default()
                    .record(sequence, *update);
            }
            EventItem::User { text, message_id } => {
                // A decision answers the existing request. Keep recall and task
                // navigation anchored to the prompt that started the work.
                let (kind, text) = if message_id.starts_with("answer:") {
                    (LineKind::Tool, format!("You answered · {text}"))
                } else {
                    (LineKind::User, text)
                };
                self.transcript
                    .push(Line::message(sequence, anchor, kind, text, metadata));
            }
            EventItem::Assistant { text } => {
                self.activity.observe_reply(sequence, anchor);
                self.transcript.push(Line::message(
                    sequence,
                    anchor,
                    LineKind::Assistant,
                    text,
                    metadata,
                ));
            }
            EventItem::RelatedFinding { finding } => {
                self.transcript.push(Line::message(
                    sequence,
                    anchor,
                    LineKind::Tool,
                    format!(
                        "Related finding · {} · {}\n{}",
                        finding.workspace_path, finding.source.session, finding.excerpt
                    ),
                    metadata,
                ));
            }
            EventItem::SubAgentResult {
                sub_agent_goal_id,
                sub_agent_attempt,
                status,
                preview,
                ..
            } => {
                let status = child_result_label(&status);
                let mut text = format!(
                    "Sub-agent #{sub_agent_goal_id} · attempt {sub_agent_attempt} · {status}"
                );
                if let Some(id) = event.edit_diff_id {
                    use std::fmt::Write as _;
                    let _ = write!(text, " · Edit #{id} · Alt+D");
                }
                if let Some(preview) = preview {
                    text.push('\n');
                    text.push_str(&preview);
                }
                let mut line = Line::message(sequence, anchor, LineKind::Tool, text, metadata);
                line.delegated_edit = event.edit_diff_id;
                self.transcript.push(line);
            }
            EventItem::Tool { name, outcome } => {
                if let Some(command) = event.operator_command {
                    let mut line = Line::message(
                        sequence,
                        anchor,
                        LineKind::Tool,
                        format!("!{}\n{}", command.command, command.output),
                        metadata,
                    );
                    line.command_expanded = Some(false);
                    self.transcript.push(line);
                }
                if !detailed {
                    self.activity.legacy_tool(sequence, name, outcome);
                }
            }
            EventItem::Started | EventItem::Ended | EventItem::Suspended { .. } => {}
        }
    }

    pub(crate) fn update_draft(&mut self, text: Option<String>) {
        let now = Instant::now();
        self.pacer.target(text, now);
        self.pacer.advance(now);
        self.show_paced_draft();
    }

    pub(crate) fn displayed_draft(&self) -> Option<&Draft> {
        if self.jump.is_some() {
            None
        } else if self.scroll == 0 {
            self.draft.as_deref()
        } else {
            self.scroll_draft.as_deref()
        }
    }
}

fn child_result_label(status: &str) -> &'static str {
    match status {
        "needs_review" => "Needs review",
        "patch_failed" => "Patch failed",
        "check_failed" => "Check failed",
        "patch_submitted" => "Patch submitted",
        "patch_applied" => "Patch applied",
        "patch_applying" => "Applying patch",
        "patch_rejected" => "Patch rejected",
        "patch_stale" => "Patch outdated",
        "patch_interrupted" => "Check workspace",
        "cancelled" => "Cancelled",
        "completed" => "Completed",
        "failed" => "Failed",
        _ => "Settled",
    }
}
