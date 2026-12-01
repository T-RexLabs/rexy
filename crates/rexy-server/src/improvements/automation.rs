use super::Improvements;
use crate::Failure;
use rexy_protocol::ImprovementSuggestion;
use rusqlite::{params, OptionalExtension};
use serde_json::Value;

impl Improvements {
    pub(crate) fn automation_review(&self, suggestion: i64) -> rusqlite::Result<Option<String>> {
        self.connection
            .query_row(
                "SELECT reason FROM automation_review WHERE suggestion=?1",
                [suggestion],
                |row| row.get(0),
            )
            .optional()
    }

    pub(crate) fn advance_automatic(
        &mut self,
        suggestions: &[ImprovementSuggestion],
        context: impl Fn(i64) -> Result<Value, Failure>,
    ) -> Result<(), Failure> {
        self.reap_trial();
        if self.settings.management.is_err()
            || self.running.is_some()
            || self
                .training
                .as_ref()
                .is_some_and(|job| !job.handle.is_finished())
            || self.connection.query_row(
                "SELECT EXISTS(SELECT 1 FROM drafts WHERE status='running')",
                [],
                |row| row.get::<_, bool>(0),
            )?
        {
            return Ok(());
        }
        let model = self.settings.conversation.default_model().to_owned();
        for suggestion in suggestions.iter().rev() {
            if self.advance_one(suggestion, &model, &context)? {
                break;
            }
        }
        Ok(())
    }

    fn advance_one(
        &mut self,
        suggestion: &ImprovementSuggestion,
        model: &str,
        context: &impl Fn(i64) -> Result<Value, Failure>,
    ) -> Result<bool, Failure> {
        let draft: Option<(i64, String, Option<String>)> = self.connection.query_row(
            "SELECT id, status, revision FROM drafts WHERE suggestion=?1 ORDER BY id DESC LIMIT 1",
            [suggestion.id],
            |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?)),
        ).optional()?;
        if draft
            .as_ref()
            .is_none_or(|(_, status, _)| status == "interrupted")
        {
            let attempts: i64 = self.connection.query_row(
                "SELECT COUNT(*) FROM drafts WHERE suggestion=?1",
                [suggestion.id],
                |row| row.get(0),
            )?;
            if attempts >= 2 {
                return Ok(false);
            }
            let executable: String = suggestion
                .argv
                .first()
                .map_or("command", String::as_str)
                .rsplit(['/', '\\'])
                .next()
                .unwrap_or("command")
                .chars()
                .take(60)
                .collect();
            let description = format!(
                "The approved {executable} command repeatedly failed. Improve workspace guidance for checking its prerequisites and handling the observed failure."
            );
            self.start_draft(
                model,
                &description,
                Some(suggestion.id),
                context(suggestion.id)?,
            )?;
            return Ok(true);
        }
        let Some((id, status, Some(revision))) = draft else {
            return Ok(false);
        };
        if status != "ready" {
            return Ok(false);
        }
        if !self.can_trial(id, &revision)? {
            return Ok(false);
        }

        let planned = self
            .seal_draft(id, &revision)
            .and_then(|_| self.plan(&revision, model));
        let (plan, _, _) = match planned {
            Ok(plan) => plan,
            Err(error) => {
                self.connection.execute(
                    "INSERT INTO automation_review (suggestion, reason) VALUES (?1, ?2)
                     ON CONFLICT(suggestion) DO UPDATE SET reason=excluded.reason
                     WHERE reason <> excluded.reason",
                    params![suggestion.id, error.to_string()],
                )?;
                return Ok(false);
            }
        };
        self.launch(&revision, model, &plan.token()?)?;
        self.connection.execute(
            "DELETE FROM automation_review WHERE suggestion=?1",
            [suggestion.id],
        )?;
        Ok(true)
    }

    fn can_trial(&self, draft: i64, revision: &str) -> rusqlite::Result<bool> {
        self.connection.query_row(
            "SELECT COUNT(*) < 2 AND COALESCE(SUM(trials.status <> 'interrupted'), 0) = 0
             FROM trials JOIN drafts ON trials.baseline = drafts.base
             WHERE drafts.id=?1 AND trials.candidate=?2",
            params![draft, revision],
            |row| row.get(0),
        )
    }
}
