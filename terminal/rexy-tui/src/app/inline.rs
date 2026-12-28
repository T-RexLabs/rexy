//! Focus and routing for decisions shown in place of the idle composer.
use super::{App, Phase};
use crate::connection::Connection;
use crossterm::event::{KeyCode, KeyEvent, KeyEventKind, KeyModifiers};
use rexy_protocol::{Call, ChildReview, CommandDecision, CommandState, EditState, WorkspaceMode};
use std::io;

#[derive(Clone, Debug, Eq, PartialEq)]
pub(crate) enum Target {
    Access(String),
    Command(i64, String),
    Edit(i64, String),
    Patch(i64, i64, i64, i64),
}

impl Target {
    fn patch(child: &ChildReview) -> Option<Self> {
        Some(Self::Patch(
            child.parent_goal,
            child.parent_attempt,
            child.child_goal,
            child.proposal_attempt?,
        ))
    }

    pub(crate) fn actions(&self, delegated: bool) -> &'static [&'static str] {
        match self {
            Self::Access(_) if delegated => &["Start once", "Continue alone"],
            Self::Access(_) => &["Allow once", "Deny"],
            Self::Command(..) => &["Allow once", "Details", "Reject"],
            Self::Edit(..) => &["Review diff"],
            Self::Patch(..) => &["Review patch"],
        }
    }

    pub(crate) fn patch_call(&self, session: String) -> Option<Call> {
        let Self::Patch(goal_id, attempt, child_goal_id, child_attempt) = *self else {
            return None;
        };
        Some(Call::SubAgentProposal {
            session,
            goal_id,
            attempt,
            child_goal_id,
            child_attempt,
        })
    }
}

pub(crate) struct Review {
    pub(crate) target: Target,
    pub(crate) selected: Option<usize>,
    pub(crate) scroll: u16,
    pub(crate) expanded: bool,
}

impl Review {
    pub(crate) fn scroll(&mut self, down: bool, rows: u16) {
        self.scroll = if down {
            self.scroll.saturating_add(rows)
        } else {
            self.scroll.saturating_sub(rows)
        };
    }
}

impl App {
    pub(crate) fn pending_patch(&self) -> Option<Target> {
        self.child_reviews.iter().find_map(Target::patch)
    }

    pub(crate) fn delegated_access(&self) -> bool {
        self.access
            .as_ref()
            .is_some_and(|request| !request.assignments.is_empty())
    }

    pub(crate) fn review_count(&self) -> usize {
        usize::from(self.access.is_some())
            + usize::from(self.question.is_some())
            + self.commands.pending()
            + self
                .edits
                .items()
                .iter()
                .filter(|e| e.state == EditState::Pending)
                .count()
            + self
                .child_reviews
                .iter()
                .filter(|item| item.proposal_attempt.is_some())
                .count()
    }

    fn review_targets(&self) -> Vec<Target> {
        let mut targets = Vec::new();
        if let Some(request) = &self.access {
            targets.push(Target::Access(request.id.clone()));
        }
        if self
            .workspace_mode
            .is_some_and(|mode| mode != WorkspaceMode::Work)
        {
            return targets;
        }
        for item in &self.commands.items {
            if item.state == CommandState::Pending
                && !item.permission.as_ref().is_some_and(|p| p.optional)
            {
                targets.push(Target::Command(item.id, item.snapshot.clone()));
            }
        }
        for item in self
            .edits
            .items()
            .iter()
            .filter(|e| e.state == EditState::Pending)
        {
            targets.push(Target::Edit(item.id, item.digest.clone()));
        }
        if !self.edits.pending() {
            targets.extend(self.child_reviews.iter().filter_map(Target::patch));
        }
        targets
    }

    fn can_focus_review(&self) -> bool {
        self.empty_composer()
            && !self.has_surface()
            && self.access_review.is_none()
            && !self.sending_prompt()
            && !self.replaying
            && !self.viewport.focus_held
            && self.scroll == 0
            && self.jump.is_none()
            && matches!(
                self.phase,
                Phase::Ready
                    | Phase::Running
                    | Phase::WaitingForAgent
                    | Phase::Queued
                    | Phase::Starting
            )
    }

    // Reconcile only the last page, after the draft and run phase have settled.
    pub(super) fn present_decision(&mut self) {
        let targets = self.review_targets();
        self.presented.retain(|id| targets.contains(id));
        if self
            .inline
            .as_ref()
            .is_some_and(|review| !targets.contains(&review.target))
        {
            self.inline = None;
        }
        if matches!(
            self.phase,
            Phase::Paused | Phase::Pausing | Phase::Disconnected | Phase::Stopped(_)
        ) {
            self.inline = None;
        }
        if !self.can_focus_review() {
            return;
        }
        if self.access.is_none()
            && self.phase == Phase::Ready
            && self
                .question
                .as_ref()
                .is_some_and(|q| q.blocking && self.presented_question != Some(q.sequence))
        {
            self.open_question();
            return;
        }
        if self.access_sending.is_some() || self.commands.deciding || self.edits.deciding {
            return;
        }
        if let Some(target) = targets.into_iter().find(|id| !self.presented.contains(id)) {
            self.presented.push(target.clone());
            self.inline = Some(Review {
                target,
                selected: None,
                scroll: 0,
                expanded: false,
            });
        }
    }

    pub(super) fn inline_key(
        &mut self,
        key: KeyEvent,
        connection: &Connection,
    ) -> io::Result<bool> {
        let delegated = self.delegated_access();
        let Some(review) = self.inline.as_mut() else {
            return Ok(false);
        };
        let count = review.target.actions(delegated).len();
        if key.modifiers.contains(KeyModifiers::CONTROL) && key.code == KeyCode::Char('f') {
            review.expanded = !review.expanded;
            review.scroll = 0;
            return Ok(true);
        }
        if key
            .modifiers
            .intersects(KeyModifiers::ALT | KeyModifiers::CONTROL)
        {
            self.inline = None;
            return Ok(false);
        }
        match key.code {
            KeyCode::Left | KeyCode::BackTab => {
                review.selected = Some((review.selected.unwrap_or(0) + count - 1) % count);
            }
            KeyCode::Right | KeyCode::Tab => {
                review.selected = Some(review.selected.map_or(0, |i| (i + 1) % count));
            }
            KeyCode::Up | KeyCode::Down => review.scroll(key.code == KeyCode::Down, 1),
            KeyCode::PageUp | KeyCode::PageDown => review.scroll(key.code == KeyCode::PageDown, 6),
            KeyCode::Esc if review.expanded => review.expanded = false,
            KeyCode::Esc => self.inline = None,
            KeyCode::Enter if key.kind == KeyEventKind::Press && key.modifiers.is_empty() => {
                let Some(index) = review.selected.or((count == 1).then_some(0)) else {
                    return Ok(true);
                };
                if self.viewport.review_target.as_ref() == Some(&review.target) {
                    if index == 0 && count > 1 {
                        if let Some(next) = self.viewport.review_next_page {
                            review.scroll = next;
                            review.selected = None;
                            return Ok(true);
                        }
                    }
                    self.confirm_inline(index, connection)?;
                }
            }
            KeyCode::Char(_) | KeyCode::F(_) => {
                self.inline = None;
                return Ok(false);
            }
            _ => {}
        }
        Ok(true)
    }

    fn confirm_inline(&mut self, index: usize, connection: &Connection) -> io::Result<()> {
        let (Some(review), Some(session)) = (self.inline.take(), self.session.clone()) else {
            return Ok(());
        };
        if !self.review_targets().contains(&review.target) || self.replaying {
            return Ok(());
        }
        match review.target {
            Target::Access(id) => self.send_access(session, id, index == 0, connection),
            Target::Command(id, _) if index == 1 => {
                self.commands.review_pending(id);
                Ok(())
            }
            Target::Command(id, snapshot) => {
                let decision = if index == 0 {
                    CommandDecision::Approve
                } else {
                    CommandDecision::Reject
                };
                connection.send(Call::CommandDecide {
                    session,
                    id,
                    snapshot,
                    decision,
                })?;
                self.commands.deciding = true;
                Ok(())
            }
            Target::Edit(id, _) => {
                self.edits.open_prepared(id);
                let action = self.edits.key(KeyCode::Enter);
                self.edit_action(action, connection)
            }
            target @ Target::Patch(..) => {
                if let Some(call) = target.patch_call(session) {
                    connection.send(call)?;
                }
                Ok(())
            }
        }
    }

    pub(super) fn send_access(
        &mut self,
        session: String,
        id: String,
        approve: bool,
        connection: &Connection,
    ) -> io::Result<()> {
        if self.access_sending.is_some()
            || self.access.as_ref().is_none_or(|request| request.id != id)
        {
            return Ok(());
        }
        connection.send(Call::AccessDecide {
            session,
            id: id.clone(),
            approve,
        })?;
        self.access_sending = Some(id);
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{app::Input, composer::Composer, ui::Ui};
    use serde_json::{json, Value};

    fn session() -> App {
        let mut app = App::new(None, Ui::default());
        app.session = Some("parent".into());
        app.phase = Phase::Running;
        app
    }

    fn refresh(app: &mut App, connection: &Connection, changes: Value) -> io::Result<()> {
        let mut page =
            json!({"through":1,"more":false,"paused":false,"events":[],"edits":[],"commands":[]});
        if let Value::Object(fields) = changes {
            for (key, value) in fields {
                page[key] = value;
            }
        }
        app.events(serde_json::from_value(page)?, connection)?;
        app.viewport.review_target = app.inline.as_ref().map(|view| view.target.clone());
        Ok(())
    }

    fn access(id: &str) -> Value {
        json!({"access":{"id":id,"operation":"Read file","path":"/tmp/input"}})
    }

    fn command(optional: bool) -> Value {
        json!({"id":4,"snapshot":"snap","argv":["git","status"],"directory":".","state":"pending",
            "policy":"Host","permission":{"reason":"Needs approval","optional":optional}})
    }

    #[test]
    fn only_a_deliberate_choice_can_approve_the_displayed_request() -> io::Result<()> {
        let (connection, calls) = Connection::test_requests();
        let mut app = session();
        refresh(&mut app, &connection, access("a"))?;
        app.key(KeyCode::Enter.into(), &connection)?;
        app.key(KeyCode::Right.into(), &connection)?;
        let mut repeat: KeyEvent = KeyCode::Enter.into();
        repeat.kind = KeyEventKind::Repeat;
        app.key(repeat, &connection)?;
        assert!(calls.try_recv().is_err());
        refresh(&mut app, &connection, access("b"))?;
        app.key(KeyCode::Enter.into(), &connection)?;
        assert!(calls.try_recv().is_err());
        app.key(KeyCode::Right.into(), &connection)?;
        refresh(&mut app, &connection, access("b"))?;
        app.key(KeyCode::Enter.into(), &connection)?;
        assert!(
            matches!(calls.try_recv(),Ok(Call::AccessDecide{session,id,approve:true}) if session=="parent" && id=="b")
        );
        refresh(&mut app, &connection, access("b"))?;
        assert!(app.inline.is_none());
        assert!(calls.try_recv().is_err());
        Ok(())
    }

    #[test]
    fn approval_pages_through_remaining_scope_and_clears_the_choice() -> io::Result<()> {
        let (connection, calls) = Connection::test_requests();
        let mut app = session();
        refresh(&mut app, &connection, access("long"))?;
        app.viewport.review_next_page = Some(5);
        app.key(KeyCode::Right.into(), &connection)?;
        app.key(KeyCode::Enter.into(), &connection)?;
        assert!(app
            .inline
            .as_ref()
            .is_some_and(|r| r.scroll == 5 && r.selected.is_none()));
        app.viewport.review_next_page = None;
        app.key(KeyCode::Enter.into(), &connection)?;
        assert!(calls.try_recv().is_err());
        Ok(())
    }

    #[test]
    fn typing_paste_and_defer_never_send_or_reopen_on_poll() -> io::Result<()> {
        let (connection, calls) = Connection::test_requests();
        for (input, expected) in [
            (Input::Paste("approve".into()), "approve"),
            (Input::Key(KeyCode::Char('a').into()), "a"),
            (Input::Key(KeyCode::Char('2').into()), "2"),
            (Input::Key(KeyCode::Esc.into()), ""),
        ] {
            let mut app = session();
            refresh(&mut app, &connection, access("first"))?;
            app.input(input, &connection)?;
            refresh(&mut app, &connection, access("first"))?;
            assert!(app.inline.is_none());
            assert_eq!(app.composer.text, expected);
            assert!(calls.try_recv().is_err());
        }
        let mut app = session();
        app.composer = Composer::from_draft("Draft".into(), 2);
        refresh(&mut app, &connection, access("first"))?;
        assert!(app.inline.is_none());
        assert_eq!(app.composer.cursor, 2);
        app.composer = Composer::default();
        app.viewport.focus_held = true;
        refresh(&mut app, &connection, access("first"))?;
        assert!(app.inline.is_none());
        app.viewport.focus_held = false;
        refresh(&mut app, &connection, access("first"))?;
        app.key(KeyCode::Left.into(), &connection)?;
        app.key(KeyCode::Enter.into(), &connection)?;
        assert!(matches!(
            calls.try_recv(),
            Ok(Call::AccessDecide { approve: false, .. })
        ));
        Ok(())
    }

    #[test]
    fn command_focus_survives_new_access_and_details_open_the_exact_command() -> io::Result<()> {
        let (connection, calls) = Connection::test_requests();
        let mut app = session();
        refresh(&mut app, &connection, json!({"commands":[command(true)]}))?;
        assert!(app.inline.is_none());
        refresh(&mut app, &connection, json!({"commands":[command(false)]}))?;
        app.key(KeyCode::Right.into(), &connection)?;
        let mut page = access("new");
        page["commands"] = json!([command(false)]);
        refresh(&mut app, &connection, page)?;
        app.key(KeyCode::Right.into(), &connection)?;
        app.key(KeyCode::Enter.into(), &connection)?;
        assert!(app.commands.reviewing());
        assert_eq!(app.commands.selected, Some(4));
        assert!(calls.try_recv().is_err());
        Ok(())
    }

    #[test]
    fn one_shot_command_keeps_snapshot_and_cannot_repeat() -> io::Result<()> {
        for (key, expected) in [
            (KeyCode::Right, CommandDecision::Approve),
            (KeyCode::Left, CommandDecision::Reject),
        ] {
            let (connection, calls) = Connection::test_requests();
            let mut app = session();
            refresh(&mut app, &connection, json!({"commands":[command(false)]}))?;
            app.key(key.into(), &connection)?;
            app.key(KeyCode::Enter.into(), &connection)?;
            assert!(
                matches!(calls.try_recv(),Ok(Call::CommandDecide{id:4,snapshot,decision,..}) if decision==expected && snapshot=="snap")
            );
            refresh(&mut app, &connection, json!({"commands":[command(false)]}))?;
            assert!(app.inline.is_none());
            assert!(calls.try_recv().is_err());
        }
        Ok(())
    }

    #[test]
    fn patch_decision_clears_only_the_acknowledged_review_before_the_next_poll() -> io::Result<()> {
        let (connection, _) = Connection::test_requests();
        let mut app = session();
        let child =
            |id| json!({"parent_goal":5,"parent_attempt":2,"child_goal":id,"proposal_attempt":1});
        refresh(
            &mut app,
            &connection,
            json!({"child_reviews":[child(8),child(9)]}),
        )?;
        let decision = |id, approve| Call::SubAgentProposalDecide {
            session: "parent".into(),
            goal_id: 5,
            attempt: 2,
            child_goal_id: id,
            child_attempt: 1,
            digest: "a".repeat(64),
            approve,
        };
        app.delegation_reply(&decision(8, true), json!({"state":"applied"}))?;
        assert_eq!(app.pending_patch(), Some(Target::Patch(5, 2, 9, 1)));
        app.delegation_reply(&decision(9, false), json!({"state":"rejected"}))?;
        assert!(app.pending_patch().is_none());
        assert!(app.inline.is_none());
        Ok(())
    }

    #[test]
    fn inspection_only_fetches_a_diff_and_edits_precede_child_patches() -> io::Result<()> {
        let (connection, calls) = Connection::test_requests();
        let mut app = session();
        let child = json!({"parent_goal":5,"parent_attempt":2,"child_goal":8,"proposal_attempt":1});
        refresh(
            &mut app,
            &connection,
            json!({"edits":[{"id":7,"digest":"abc","path":"src/lib.rs","state":"pending"}],"child_reviews":[child]}),
        )?;
        app.key(KeyCode::Enter.into(), &connection)?;
        assert!(matches!(calls.try_recv(), Ok(Call::EditDiff { id: 7, .. })));
        app.key(KeyCode::F(3).into(), &connection)?;
        refresh(&mut app, &connection, json!({"child_reviews":[child]}))?;
        app.key(KeyCode::Enter.into(), &connection)?;
        assert!(matches!(
            calls.try_recv(),
            Ok(Call::SubAgentProposal {
                goal_id: 5,
                attempt: 2,
                child_goal_id: 8,
                child_attempt: 1,
                ..
            })
        ));
        assert!(calls.try_recv().is_err());
        Ok(())
    }
}
