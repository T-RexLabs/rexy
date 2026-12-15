use super::{History, Source};
use crate::{config::workspace_identity, Failure};
use harness_store::Store;
use rexy_protocol::{HistoryFinding, HistoryQuery, HistoryRecord, HistorySource};
use rusqlite::{params, Connection};
use serde_json::{json, Value};
use std::{path::Path, time::Duration};

impl History {
    pub(crate) fn dispatch_pending(
        &self,
        ledger: &Connection,
        database: &Path,
    ) -> Result<(), Failure> {
        let pending = {
            let mut query = ledger.prepare(
                "SELECT s.id, c.session FROM improvement_suggestions s JOIN commands c ON c.id = s.id
                 WHERE s.dismissed = 0 AND s.finding_checked = 0 ORDER BY s.id LIMIT 8"
            )?;
            let rows = query.query_map([], |row| {
                Ok((row.get::<_, i64>(0)?, row.get::<_, String>(1)?))
            })?;
            rows.collect::<rusqlite::Result<Vec<_>>>()?
        };
        if pending.is_empty() {
            return Ok(());
        }
        let mut store = Store::open(database)?;
        for (id, session) in pending {
            let (_, finding) = self.improvement_context(ledger, id)?;
            if let Some(finding) = finding {
                Self::send(
                    &mut store,
                    &session,
                    crate::app::ACTOR,
                    &finding,
                    "failure detector",
                )?;
            }
            ledger.execute(
                "UPDATE improvement_suggestions SET finding_checked = 1 WHERE id = ?1",
                [id],
            )?;
        }
        Ok(())
    }

    pub(crate) fn draft_context(&self, id: i64) -> Result<Value, Failure> {
        let ledger = Connection::open_with_flags(
            self.state.join(format!(
                "{}-{}.sqlite3-commands",
                self.mode,
                workspace_identity(&self.root)
            )),
            rusqlite::OpenFlags::SQLITE_OPEN_READ_ONLY,
        )?;
        // The command store may be writing; wait for it as its own connection does.
        ledger.busy_timeout(Duration::from_secs(2))?;
        let (observed, related) = self.improvement_context(&ledger, id)?;
        let failure = ledger.query_row(
            "SELECT c.argv, c.directory, json_extract(c.output, '$.exit_code'), s.signature
             FROM commands c JOIN improvement_suggestions s ON s.id = c.id WHERE c.id = ?1",
            [id],
            |row| {
                Ok((
                    row.get::<_, String>(0)?,
                    row.get::<_, String>(1)?,
                    row.get::<_, i32>(2)?,
                    row.get::<_, String>(3)?,
                ))
            },
        )?;
        let argv: Vec<String> = serde_json::from_str(&failure.0)?;
        Ok(json!({"observations": observed, "related": related,
                  "failure": {"argv": argv, "directory": failure.1, "exit_code": failure.2, "signature": failure.3}}))
    }

    fn improvement_context(
        &self,
        ledger: &Connection,
        id: i64,
    ) -> Result<(Vec<HistoryFinding>, Option<HistoryFinding>), Failure> {
        let mut query = ledger.prepare(
            "SELECT c.id, c.session FROM commands c JOIN improvement_suggestions s
             ON (c.id IN (s.id, s.first_command, s.second_command) OR c.id IN
                 (SELECT command FROM suggestion_observations WHERE suggestion = s.id))
             WHERE s.id = ?1
             ORDER BY (c.id IN (s.id, s.first_command, s.second_command)) DESC, c.id DESC LIMIT 8",
        )?;
        let rows = query.query_map([id], |row| {
            Ok((row.get::<_, i64>(0)?, row.get::<_, String>(1)?))
        })?;
        let mut observed = Vec::new();
        for row in rows {
            let (record, session) = row?;
            let reference = HistorySource {
                workspace: workspace_identity(&self.root),
                session,
                record,
                kind: HistoryRecord::Command,
            };
            if let Some(finding) = self.read(crate::app::ACTOR, &reference)? {
                observed.push(finding);
            }
        }
        let (repository, signature, cutoff): (String, String, i64) = ledger.query_row(
            "SELECT s.repository, s.signature,
                    (SELECT min(resolved_at) FROM commands WHERE id IN (s.id, s.first_command, s.second_command))
             FROM improvement_suggestions s WHERE id = ?1", params![id],
            |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?)),
        )?;
        let error = signature
            .split_once(':')
            .map(|(_, text)| text)
            .unwrap_or_default();
        let trigger = observed.iter().find(|finding| finding.source.record == id);
        let related = if let Some(trigger) = trigger {
            self.prior_diagnosis(trigger, &repository, error, cutoff)?
        } else {
            None
        };
        Ok((observed, related))
    }

    fn prior_diagnosis(
        &self,
        trigger: &HistoryFinding,
        repository: &str,
        error: &str,
        cutoff: i64,
    ) -> Result<Option<HistoryFinding>, Failure> {
        if repository.is_empty() || super::expression(error).is_none() {
            return Ok(None);
        }
        let query = HistoryQuery {
            query: error.into(),
            repository: Some(repository.into()),
            session: None,
            kind: Some("command".into()),
        };
        let matches = self.search_matching(crate::app::ACTOR, &query, |command| {
            command.at_ms < cutoff
                && command
                    .command
                    .as_ref()
                    .zip(trigger.command.as_ref())
                    .is_some_and(|(previous, current)| {
                        ["argv", "directory", "policy", "signature"]
                            .iter()
                            .all(|key| previous[*key] == current[*key])
                    })
        })?;
        for command in matches.findings {
            let Some(source) = self.sources(Some(&command.source.workspace))?.pop() else {
                continue;
            };
            if let Some(mut reply) = self.diagnosis_in(&source, &command, error, cutoff)? {
                let earlier = command.git.as_ref().and_then(|git| git["head"].as_str());
                let current = trigger.git.as_ref().and_then(|git| git["head"].as_str());
                if earlier
                    .zip(current)
                    .is_some_and(|(left, right)| left != right)
                {
                    reply
                        .reason
                        .push_str(". Recorded at a different commit; check the current state.");
                }
                return Ok(Some(reply));
            }
        }
        Ok(None)
    }

    fn diagnosis_in(
        &self,
        source: &Source,
        command: &HistoryFinding,
        error: &str,
        cutoff: i64,
    ) -> Result<Option<HistoryFinding>, Failure> {
        let request = super::ReadRecords {
            actor: crate::app::ACTOR,
            session: Some(&command.source.session),
            record: None,
        };
        let mut records = self.records(source, &request, HistoryRecord::Event)?;
        let finding = records.iter_mut().find(|record| {
            record.kind == "model_output"
                && record.at_ms >= command.at_ms
                && record.at_ms < cutoff
                && record.excerpt.contains(error)
        });
        Ok(finding.map(|finding| {
            finding.reason = format!(
                "Earlier reply after a matching command failure (command {})",
                command.source.record
            );
            finding.git.clone_from(&command.git);
            finding.snapshot.clone_from(&command.snapshot);
            finding.excerpt = super::excerpt(&finding.excerpt, 1_000);
            finding.clone()
        }))
    }
}
