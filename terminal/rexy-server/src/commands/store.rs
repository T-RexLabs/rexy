use rexy_protocol::{
    CommandDecision, CommandOutput, CommandPermission, CommandState, CommandSummary,
    ImprovementSuggestion,
};
use rusqlite::{params, Connection, OptionalExtension, Row, TransactionBehavior};
use std::{
    path::{Path, PathBuf},
    time::Duration,
};

pub(super) struct CommandResult {
    pub command: CommandSummary,
    pub output: Option<CommandOutput>,
    pub started: Option<i64>,
    pub reported: Option<i64>,
}

impl CommandResult {
    pub(super) fn timing(&self) -> Option<serde_json::Value> {
        if self.command.state != CommandState::Running
            || !crate::sandbox::on_host(&self.command.policy)
            || super::is_service(&self.command.argv)
        {
            return None;
        }
        let started = self.started?;
        let now = crate::now_ms();
        let elapsed = now.saturating_sub(started).max(0);
        let silent = now
            .saturating_sub(self.reported.unwrap_or(started))
            .clamp(0, elapsed);
        Some(serde_json::json!({
            "elapsed_ms": elapsed,
            "timeout_ms": crate::sandbox::HOST_RUNTIME.as_millis(),
            "no_output_ms": silent,
            "quiet": Duration::from_millis(silent.unsigned_abs()) >= super::background::QUIET,
        }))
    }
}

pub(super) struct Ledger {
    connection: Connection,
    database: PathBuf,
    history: Option<crate::workspace_history::History>,
}

const COLUMNS: &str = "id, argv, directory, snapshot, policy, state, edit_id";
/// The command columns followed by the permission check's reason and rules.
const REVIEW: &str = "id, argv, directory, snapshot, policy, state, edit_id, reason, rules,
     EXISTS(SELECT 1 FROM command_session_grants WHERE command = id),
     NOT EXISTS(SELECT 1 FROM command_resumptions WHERE command = id),
     (SELECT pattern FROM command_prefix_offers WHERE command = id),
     (SELECT program FROM command_tool_offers WHERE command = id)
     FROM commands LEFT JOIN command_permissions ON command = id";

impl Ledger {
    pub(super) fn open(path: &Path) -> rusqlite::Result<Self> {
        let mut connection = Connection::open(path)?;
        connection.busy_timeout(Duration::from_secs(2))?;
        // Write-ahead logging lets history readers attach this ledger while a command
        // is recorded; the rollback journal makes a reader fail once its wait ends.
        connection.pragma_update(None, "journal_mode", "WAL")?;
        let transaction = connection.transaction_with_behavior(TransactionBehavior::Immediate)?;
        transaction.execute_batch(include_str!("schema.sql"))?;
        let has_signature: bool = transaction.query_row(
            "SELECT EXISTS(SELECT 1 FROM pragma_table_info('improvement_suggestions') WHERE name = 'signature')",
            [], |row| row.get(0),
        )?;
        if !has_signature {
            transaction.execute_batch(include_str!("upgrade_suggestions.sql"))?;
        }
        transaction.execute_batch(
            "CREATE TABLE IF NOT EXISTS suggestion_observations (
    suggestion INTEGER NOT NULL REFERENCES improvement_suggestions(id),
    command INTEGER NOT NULL REFERENCES commands(id),
    PRIMARY KEY(suggestion, command)
) STRICT;",
        )?;
        let has_edit: bool = transaction.query_row(
            "SELECT EXISTS(SELECT 1 FROM pragma_table_info('commands') WHERE name = 'edit_id')",
            [],
            |row| row.get(0),
        )?;
        if !has_edit {
            transaction.execute_batch("ALTER TABLE commands ADD COLUMN edit_id INTEGER;")?;
        }
        transaction.execute_batch(
            "CREATE TRIGGER IF NOT EXISTS command_edit_immutable BEFORE UPDATE OF edit_id ON commands
             BEGIN SELECT RAISE(ABORT, 'command edit is immutable'); END;"
        )?;
        transaction.commit()?;
        Ok(Self {
            connection,
            database: path.to_path_buf(),
            history: None,
        })
    }

    pub(super) fn with_history(mut self, history: crate::workspace_history::History) -> Self {
        self.history = Some(history);
        self
    }

    /// Opens another connection to this ledger for a thread of its own.
    pub(super) fn reopen(&self) -> rusqlite::Result<Self> {
        let mut ledger = Self::open(&self.database)?;
        ledger.history.clone_from(&self.history);
        Ok(ledger)
    }

    pub(super) fn dispatch_findings(&self) -> Result<(), crate::Failure> {
        if let Some(history) = &self.history {
            history.dispatch_pending(&self.connection, &self.database.with_extension("sqlite3"))?;
        }
        Ok(())
    }

    pub(super) fn database(&self) -> &Path {
        &self.database
    }

    pub(super) fn session(&self, id: i64) -> rusqlite::Result<String> {
        self.connection
            .query_row("SELECT session FROM commands WHERE id = ?1", [id], |row| {
                row.get(0)
            })
    }

    pub(super) fn find_action(&self, action: &str) -> rusqlite::Result<Option<i64>> {
        self.connection
            .query_row(
                "SELECT id FROM commands WHERE action = ?1",
                [action],
                |row| row.get(0),
            )
            .optional()
    }

    pub(super) fn request(
        &mut self,
        action: &str,
        session: &str,
        command: &super::Arguments,
        snapshot: &str,
        git: Option<&serde_json::Value>,
        policy: &str,
    ) -> rusqlite::Result<Option<i64>> {
        let argv = serde_json::to_string(&command.argv)
            .map_err(|error| rusqlite::Error::ToSqlConversionFailure(error.into()))?;
        let guidance = self.guidance(session);
        let transaction = self
            .connection
            .transaction_with_behavior(TransactionBehavior::Immediate)?;
        let new = transaction.query_row(
            "INSERT INTO commands (action, session, argv, directory, snapshot, policy, state, created_at, edit_id)
             SELECT ?1, ?2, ?3, ?4, ?5, ?6, 'pending', ?7, ?8
             WHERE (SELECT count(*) FROM commands WHERE session = ?2 AND state IN ('pending','approved','running')) < 12
             ON CONFLICT(action) DO NOTHING RETURNING id",
            params![action, session, argv, command.directory, snapshot, policy, crate::now_ms(), command.edit_id],
            |row| row.get(0),
        ).optional()?;
        let id = if let Some(id) = new {
            transaction.execute(
                "INSERT INTO command_observations VALUES (?1, '', ?2)",
                params![id, guidance],
            )?;
            if let Some(git) = git {
                transaction.execute(
                    "INSERT INTO command_git VALUES (?1, ?2)",
                    params![id, git.to_string()],
                )?;
            }
            // A background command always wakes the session when it settles.
            if command.background {
                transaction.execute(
                    "INSERT INTO command_background VALUES (?1, ?2)",
                    params![id, super::background::owner()],
                )?;
            }
            if command.resumes(policy) {
                transaction.execute("INSERT INTO command_resumptions VALUES (?1)", [id])?;
            }
            Some(id)
        } else {
            transaction.query_row(
                "SELECT id FROM commands WHERE action = ?1 AND session = ?2 AND argv = ?3 AND directory = ?4 AND snapshot = ?5 AND policy = ?6 AND edit_id IS ?7",
                params![action, session, argv, command.directory, snapshot, policy, command.edit_id], |row| row.get(0),
            ).optional()?
        };
        transaction.commit()?;
        Ok(id)
    }

    /// Only the immediate response to this exact pending action can go stale.
    /// An opt-out stops the wake-up, but a decision still invalidates a late
    /// status reply. A newer delivery or another tool keeps its reply.
    pub(super) fn reply_guard(
        &self,
        request: &harness_runtime::model::Request,
    ) -> harness_runtime::gateway::ReplyGuard {
        use harness_runtime::gateway::ReplyGuard;
        let Some(last) = request.messages.iter().rev().find(|m| m.sequence > 0) else {
            return ReplyGuard::Publish;
        };
        let Some(action) = last
            .action_id
            .as_deref()
            .filter(|_| last.kind == "tool_result" && !last.truncated)
        else {
            return ReplyGuard::Publish;
        };
        let Ok(result) = serde_json::from_str::<serde_json::Value>(&last.text) else {
            return ReplyGuard::Publish;
        };
        let foreground = result["foreground"] == true;
        let resumes = result["resumes"] == true;
        if result["approval_required"] != true || (!foreground && !resumes) {
            return ReplyGuard::Publish;
        }
        let Some(id) = result["command_id"].as_i64() else {
            return ReplyGuard::Publish;
        };
        match self.connection.query_row(
            "SELECT state = 'pending' FROM commands WHERE session = ?1 AND id = ?2 AND action = ?3",
            params![request.session, id, action],
            |row| row.get::<_, bool>(0),
        ) {
            // Even a fast decision can precede its completion message.
            // Do not race the durable wake-up with another model request.
            Ok(_) if foreground && resumes => ReplyGuard::WaitForHost,
            Ok(true) => ReplyGuard::HoldDraft,
            Ok(false) => ReplyGuard::Superseded,
            Err(_) => ReplyGuard::Publish,
        }
    }

    /// A reviewed command already has a completion wake-up. Leave it intact
    /// and deliver a separate, idempotent progress notice to its owner.
    pub(super) fn notify_quiet(&self, id: i64) -> Result<(), crate::Failure> {
        let session: Option<String> = self.connection.query_row(
            "SELECT session FROM commands WHERE id=?1 AND state='running' AND cancel_requested=0
             AND id IN (SELECT command FROM command_resumptions)
             AND id NOT IN (SELECT command FROM command_background)",
            [id], |row| row.get(0),
        ).optional()?;
        let Some(session) = session else {
            return Ok(());
        };
        let Some(timing) = self.result(&session, id)?.and_then(|saved| saved.timing()) else {
            return Ok(());
        };
        if timing["quiet"] != true {
            return Ok(());
        }
        let payload = serde_json::to_vec(&serde_json::json!({"command_quiet":{
            "id":id, "state":"running", "timing":timing,
            "detail":"Read workspace.command_result for current output. Do not repeat this command. Continue independent work. Completion will arrive separately."
        }}))?;
        let mut store = harness_store::Store::open(self.database.with_extension("sqlite3"))?;
        store.enqueue_waking_finding(
            &harness_store::Message {
                session: &session,
                id: &format!("rexy-command-quiet:{id}"),
                actor: crate::app::ACTOR,
                payload: &payload,
            },
            crate::now_ms(),
        )?;
        Ok(())
    }

    pub(super) fn dispatch_resumptions(&self) -> Result<(), crate::Failure> {
        let mut query = self.connection.prepare(
            "SELECT c.id, c.session, c.state, c.snapshot FROM command_resumptions r
             JOIN commands c ON c.id = r.command
             WHERE c.state NOT IN ('pending', 'approved', 'running') ORDER BY c.id LIMIT 16",
        )?;
        let rows = query
            .query_map([], |row| {
                Ok((
                    row.get::<_, i64>(0)?,
                    row.get::<_, String>(1)?,
                    row.get::<_, String>(2)?,
                    row.get::<_, String>(3)?,
                ))
            })?
            .collect::<rusqlite::Result<Vec<_>>>()?;
        if rows.is_empty() {
            return Ok(());
        }
        let mut store = harness_store::Store::open(self.database.with_extension("sqlite3"))?;
        for (id, session, state, snapshot) in rows {
            let payload = serde_json::to_vec(&serde_json::json!({"command_completion":{
                "id":id, "state":state, "snapshot":snapshot
            }}))?;
            store.enqueue_waking_finding(
                &harness_store::Message {
                    session: &session,
                    id: &format!("rexy-command-result:{id}"),
                    actor: crate::app::ACTOR,
                    payload: &payload,
                },
                crate::now_ms(),
            )?;
            // The session inbox deduplicates replay if interrupted before this delete.
            self.connection
                .execute("DELETE FROM command_resumptions WHERE command = ?1", [id])?;
        }
        Ok(())
    }

    fn guidance(&self, session: &str) -> String {
        let path = self.database.with_extension("improvements.sqlite3");
        rusqlite::Connection::open_with_flags(path, rusqlite::OpenFlags::SQLITE_OPEN_READ_ONLY)
            .and_then(|db| {
                db.busy_timeout(Duration::from_secs(2))?;
                db.query_row(
                    "SELECT digest FROM session_revisions WHERE session = ?1",
                    [session],
                    |row| row.get(0),
                )
            })
            .unwrap_or_default()
    }

    pub(super) fn observe_git(
        &self,
        id: i64,
        metadata: Option<&serde_json::Value>,
    ) -> rusqlite::Result<()> {
        if let Some(metadata) = metadata {
            self.connection.execute(
                "INSERT INTO command_git VALUES (?1, ?2) ON CONFLICT(command) DO UPDATE SET metadata=excluded.metadata",
                params![id, metadata.to_string()],
            )?;
        } else {
            self.connection
                .execute("DELETE FROM command_git WHERE command = ?1", [id])?;
        }
        Ok(())
    }

    /// Attach only facts from the saved launch and exit, never the current
    /// working tree or a claim that the child printed to stdout.
    pub(super) fn checkout_evidence(
        &self,
        command: &CommandSummary,
        result: &mut serde_json::Value,
    ) -> rusqlite::Result<()> {
        if command.state != CommandState::Succeeded || !crate::sandbox::on_host(&command.policy) {
            return Ok(());
        }
        let args: Vec<_> = command.argv.iter().map(String::as_str).collect();
        let directory = &command.directory;
        let (key, path, operation) = match args.as_slice() {
            ["git", "clone", ".", dest]
            | ["git", "clone", "--no-hardlinks" | "--no-local", ".", dest]
                if directory == "."
                    && !dest.starts_with('-')
                    && crate::workspace::valid_path(dest) =>
            {
                ("created", *dest, None)
            }
            _ if directory != "." => {
                let Some(operation) = checkout_operation(&args) else {
                    return Ok(());
                };
                ("checked", directory.as_str(), Some(operation))
            }
            _ => return Ok(()),
        };
        let root = if directory == "." {
            ""
        } else {
            directory.as_str()
        };
        let saved = self
            .connection
            .query_row(
                "SELECT json_extract(g.metadata,'$.head'), c.started_at, c.resolved_at
             FROM command_git g JOIN commands c ON c.id=g.command
             WHERE c.id=?1 AND json_extract(g.metadata,'$.root')=?2
               AND json_extract(g.metadata,'$.head') IS NOT NULL AND c.state='succeeded'",
                params![command.id, root],
                |r| {
                    Ok((
                        r.get::<_, String>(0)?,
                        r.get::<_, i64>(1)?,
                        r.get::<_, i64>(2)?,
                    ))
                },
            )
            .optional()?;
        if let Some((head, start, end)) = saved {
            let at = if key == "created" { end } else { start };
            result["checkout"] = serde_json::json!({(key):path, "head":head, "at_ms":at});
            if let Some(operation) = operation {
                result["checkout"]["operation"] = operation.into();
            }
        }
        Ok(())
    }

    pub(super) fn list(&self, session: &str) -> rusqlite::Result<Vec<CommandSummary>> {
        let sql = format!(
            "SELECT {REVIEW} WHERE session = ?1
             ORDER BY CASE WHEN state IN ('pending','approved','running') THEN 0 ELSE 1 END, id DESC LIMIT 32"
        );
        let mut statement = self.connection.prepare(&sql)?;
        let rows = statement.query_map([session], reviewed)?;
        rows.collect()
    }

    pub(super) fn get(&self, session: &str, id: i64) -> rusqlite::Result<Option<CommandSummary>> {
        let sql = format!("SELECT {REVIEW} WHERE session = ?1 AND id = ?2");
        self.connection
            .query_row(&sql, params![session, id], reviewed)
            .optional()
    }

    /// Records why the permission check asked about a host command.
    pub(super) fn note_permission(
        &self,
        id: i64,
        reason: &str,
        rules: &[String],
    ) -> rusqlite::Result<()> {
        let rules = serde_json::to_string(rules)
            .map_err(|error| rusqlite::Error::ToSqlConversionFailure(error.into()))?;
        self.connection.execute(
            "INSERT OR IGNORE INTO command_permissions VALUES (?1, ?2, ?3)",
            params![id, reason, rules],
        )?;
        Ok(())
    }

    pub(super) fn trusted(&self, binding: &str) -> rusqlite::Result<bool> {
        self.connection.query_row(
            "SELECT EXISTS(SELECT 1 FROM command_tool_offers WHERE selected = 1 AND binding = ?1)",
            [binding],
            |row| row.get(0),
        )
    }

    pub(super) fn trusted_tools(&self) -> rusqlite::Result<Vec<String>> {
        let mut query = self.connection.prepare(
            "SELECT DISTINCT program, policy FROM command_tool_offers JOIN commands ON command = id
             WHERE selected = 1 ORDER BY program, policy",
        )?;
        let rows = query.query_map([], |row| {
            let program: String = row.get(0)?;
            let policy: String = row.get(1)?;
            Ok(format!(
                "{program} · {}",
                policy.trim_end_matches(" · once")
            ))
        })?;
        rows.collect()
    }

    pub(super) fn untrust(&self, program: &str) -> rusqlite::Result<bool> {
        self.connection
            .execute(
                "DELETE FROM command_tool_offers WHERE selected = 1 AND program = ?1",
                [program],
            )
            .map(|n| n > 0)
    }

    pub(super) fn offer_session(
        &mut self,
        id: i64,
        prefix: Option<&super::user_config::Prefix>,
        tool: Option<(&str, &str)>,
    ) -> rusqlite::Result<()> {
        let transaction = self.connection.transaction()?;
        transaction.execute(
            "INSERT OR IGNORE INTO command_session_grants(command) VALUES (?1)",
            [id],
        )?;
        if let Some((program, binding)) = tool {
            transaction.execute(
                "INSERT OR IGNORE INTO command_tool_offers(command, program, binding) VALUES (?1, ?2, ?3)",
                params![id, program, binding],
            )?;
        }
        if let Some(prefix) = prefix {
            transaction.execute(
                "INSERT OR IGNORE INTO command_prefix_offers(command, pattern, binding) VALUES (?1, ?2, ?3)",
                params![id, prefix.pattern, prefix.binding],
            )?;
        }
        transaction.commit()
    }

    pub(super) fn granted(&self, session: &str, args: &super::Arguments) -> rusqlite::Result<bool> {
        self.granted_scope(session, args, super::HOST_SNAPSHOT, None)
    }

    pub(super) fn granted_scope(
        &self,
        session: &str,
        args: &super::Arguments,
        binding: &str,
        prefix: Option<&super::user_config::Prefix>,
    ) -> rusqlite::Result<bool> {
        let encoded = serde_json::json!(args.argv).to_string();
        self.connection.query_row(
            "SELECT EXISTS(SELECT 1 FROM commands JOIN command_session_grants g ON g.command = id
             LEFT JOIN command_prefix_offers p ON p.command = id
             WHERE session = ?1 AND directory = ?2 AND granted = 1
               AND ((argv = ?3 AND snapshot = ?4) OR (p.selected = 1 AND p.binding = ?5)))",
            params![
                session,
                args.directory,
                encoded,
                binding,
                prefix.map(|p| &p.binding)
            ],
            |row| row.get(0),
        )
    }

    pub(super) fn session_grants(
        &self,
        session: &str,
        clear: bool,
    ) -> rusqlite::Result<Vec<String>> {
        if clear {
            self.connection.execute(
                "DELETE FROM command_session_grants WHERE granted = 1 AND command IN
                 (SELECT id FROM commands WHERE session = ?1)",
                [session],
            )?;
        }
        let mut query = self.connection.prepare(
            "SELECT DISTINCT directory, COALESCE(p.pattern, argv), snapshot, policy
             FROM commands JOIN command_session_grants g ON g.command = id
             LEFT JOIN command_prefix_offers p ON p.command = id AND p.selected = 1
             WHERE session = ?1 AND granted = 1 ORDER BY directory, argv",
        )?;
        let rows = query.query_map([session], |row| {
            let directory: String = row.get(0)?;
            let argv: String = row.get(1)?;
            let scope = if row.get::<_, String>(2)? == super::HOST_SNAPSHOT {
                "offline".into()
            } else {
                let policy: String = row.get(3)?;
                policy.trim_end_matches(" · once").to_owned()
            };
            Ok(format!("{directory}  {argv}  · {scope}"))
        })?;
        rows.collect()
    }

    pub(super) fn earlier(&self, id: i64, arrival: i64) -> rusqlite::Result<bool> {
        self.connection.query_row(
            "SELECT created_at < ?2 FROM commands WHERE id = ?1",
            params![id, arrival],
            |row| row.get(0),
        )
    }

    /// Withdraw only a pending review. Removing its wake-up belongs to the same write.
    pub(super) fn withdraw(
        &mut self,
        session: &str,
        id: i64,
        snapshot: &str,
    ) -> rusqlite::Result<bool> {
        let transaction = self
            .connection
            .transaction_with_behavior(TransactionBehavior::Immediate)?;
        let changed = transaction.execute(
            "UPDATE commands SET state = 'cancelled', cancel_requested = 1, resolved_at = ?4
             WHERE session = ?1 AND id = ?2 AND snapshot = ?3 AND state = 'pending'",
            params![session, id, snapshot, crate::now_ms()],
        )?;
        if changed == 1 {
            transaction.execute("DELETE FROM command_resumptions WHERE command = ?1", [id])?;
        }
        transaction.commit()?;
        Ok(changed == 1)
    }

    /// Allow rules saved with "always allow", oldest first.
    pub(super) fn saved_rules(&self) -> rusqlite::Result<Vec<String>> {
        let mut statement = self
            .connection
            .prepare("SELECT rule FROM saved_command_rules ORDER BY created_at, rule")?;
        let rules = statement.query_map([], |row| row.get(0))?;
        rules.collect()
    }

    /// Removes a saved allow rule, reporting whether it existed.
    pub(super) fn forget_rule(&self, rule: &str) -> rusqlite::Result<bool> {
        Ok(self
            .connection
            .execute("DELETE FROM saved_command_rules WHERE rule = ?1", [rule])?
            != 0)
    }

    /// Read state and output together so a finishing command cannot look like a live success.
    pub(super) fn result(&self, session: &str, id: i64) -> rusqlite::Result<Option<CommandResult>> {
        let sql = format!(
            "SELECT {COLUMNS}, output, started_at, json_extract(output, '$.reported_at_ms')
             FROM commands WHERE session = ?1 AND id = ?2"
        );
        self.connection
            .query_row(&sql, params![session, id], |row| {
                let text: Option<String> = row.get(7)?;
                Ok(CommandResult {
                    command: summary(row)?,
                    output: text.map(|value| read_json(&value, 7)).transpose()?,
                    started: row.get(8)?,
                    reported: row.get(9)?,
                })
            })
            .optional()
    }

    pub(super) fn output(&self, session: &str, id: i64) -> rusqlite::Result<Option<CommandOutput>> {
        let text: Option<String> = self
            .connection
            .query_row(
                "SELECT output FROM commands WHERE session = ?1 AND id = ?2",
                params![session, id],
                |row| row.get(0),
            )
            .optional()?
            .flatten();
        text.map(|text| read_json(&text, 0)).transpose()
    }

    fn select_offer(
        tx: &rusqlite::Transaction<'_>,
        decision: CommandDecision,
        id: i64,
    ) -> rusqlite::Result<bool> {
        let sql = match decision {
            CommandDecision::PrefixSessionApprove => {
                "UPDATE command_prefix_offers SET selected = 1 WHERE command = ?1"
            }
            CommandDecision::ToolWorkspaceApprove => {
                "UPDATE command_tool_offers SET selected = 1 WHERE command = ?1"
            }
            _ => return Ok(true),
        };
        Ok(tx.execute(sql, [id])? == 1)
    }

    /// Records the operator's decision. Approval needs the command's policy to
    /// be the current sandbox policy or `host_policy`, the current policy for
    /// reviewed host commands.
    pub(super) fn decide(
        &mut self,
        session: &str,
        id: i64,
        snapshot: &str,
        decision: CommandDecision,
        host_policy: Option<&str>,
    ) -> rusqlite::Result<bool> {
        let transaction = self
            .connection
            .transaction_with_behavior(TransactionBehavior::Immediate)?;
        // Old clients describe SessionApprove as offline. They must never
        // turn that choice into account or network authority.
        let remember = matches!(
            decision,
            CommandDecision::SessionApprove
                | CommandDecision::ConfigSessionApprove
                | CommandDecision::PrefixSessionApprove
        );
        if remember
            && !transaction.query_row(
                "SELECT EXISTS(SELECT 1 FROM command_session_grants JOIN commands ON command = id
                 WHERE id = ?1 AND (snapshot = ?2) = ?3)",
                params![
                    id,
                    super::HOST_SNAPSHOT,
                    decision == CommandDecision::SessionApprove
                ],
                |row| row.get::<_, bool>(0),
            )?
        {
            return Ok(false);
        }
        if decision == CommandDecision::AlwaysApprove && !transaction.query_row(
            "SELECT EXISTS(SELECT 1 FROM command_permissions WHERE command = ?1 AND json_array_length(rules) > 0)",
            [id], |row| row.get::<_,bool>(0))? {
            return Ok(false);
        }
        let (sql, label) = match decision {
            CommandDecision::Approve | CommandDecision::SessionApprove | CommandDecision::ConfigSessionApprove | CommandDecision::PrefixSessionApprove | CommandDecision::ToolWorkspaceApprove | CommandDecision::AlwaysApprove => (
                "UPDATE commands SET decision = ?4, state = 'approved', decided_at = ?6
                 WHERE session = ?1 AND id = ?2 AND snapshot = ?3 AND state = 'pending' AND policy IN (?5, ?7)", "approve",
            ),
            CommandDecision::Reject => (
                "UPDATE commands SET decision = ?4, state = 'rejected', decided_at = ?5, resolved_at = ?5
                 WHERE session = ?1 AND id = ?2 AND snapshot = ?3 AND state = 'pending'", "reject",
            ),
            CommandDecision::Withdraw => return Ok(false),
            CommandDecision::Cancel => (
                "UPDATE commands SET cancel_requested = 1,
                     state = CASE WHEN state = 'approved' THEN 'cancelled' ELSE state END,
                     resolved_at = CASE WHEN state = 'approved' THEN ?4 ELSE resolved_at END
                 WHERE session = ?1 AND id = ?2 AND snapshot = ?3 AND state IN ('approved','running')", "",
            ),
        };
        let now = crate::now_ms();
        let changed = match decision {
            CommandDecision::Approve
            | CommandDecision::SessionApprove
            | CommandDecision::ConfigSessionApprove
            | CommandDecision::PrefixSessionApprove
            | CommandDecision::ToolWorkspaceApprove
            | CommandDecision::AlwaysApprove => transaction.execute(
                sql,
                params![
                    session,
                    id,
                    snapshot,
                    label,
                    super::POLICY,
                    now,
                    host_policy.unwrap_or(super::POLICY)
                ],
            )?,
            CommandDecision::Reject => {
                transaction.execute(sql, params![session, id, snapshot, label, now])?
            }
            CommandDecision::Withdraw => return Ok(false),
            CommandDecision::Cancel => {
                transaction.execute(sql, params![session, id, snapshot, now])?
            }
        };
        if changed != 0 && !Self::select_offer(&transaction, decision, id)? {
            // Dropping the transaction rolls back the provisional approval.
            return Ok(false);
        }
        if changed != 0 && remember {
            transaction.execute(
                "UPDATE command_session_grants SET granted = 1 WHERE command = ?1",
                [id],
            )?;
        }
        if changed != 0 && decision == CommandDecision::AlwaysApprove {
            transaction.execute(
                "INSERT OR IGNORE INTO saved_command_rules
                 SELECT value, ?2 FROM command_permissions, json_each(rules) WHERE command = ?1",
                params![id, now],
            )?;
        }
        let accepted = changed != 0 || transaction.query_row(
            "SELECT EXISTS(SELECT 1 FROM commands WHERE session = ?1 AND id = ?2 AND snapshot = ?3
             AND ((?4 <> '' AND decision = ?4) OR (?4 = '' AND cancel_requested = 1)))",
            params![session, id, snapshot, label], |row| row.get(0),
        )?;
        transaction.commit()?;
        Ok(accepted)
    }

    /// Claims the oldest approved command. Commands for the isolated sandbox
    /// wait until it is ready; host commands do not need it.
    pub(super) fn claim(
        &mut self,
        sandbox_ready: bool,
    ) -> rusqlite::Result<Option<CommandSummary>> {
        let sql = format!(
            "UPDATE commands SET state = 'running', started_at = ?1
             WHERE id = (SELECT id FROM commands WHERE state = 'approved'
                 AND (?2 OR substr(policy, 1, length(?3)) = ?3) ORDER BY id LIMIT 1)
             RETURNING {COLUMNS}"
        );
        self.connection
            .query_row(
                &sql,
                params![crate::now_ms(), sandbox_ready, crate::sandbox::HOST_PREFIX],
                summary,
            )
            .optional()
    }

    pub(super) fn claim_automatic(&self, id: i64) -> rusqlite::Result<Option<CommandSummary>> {
        let sql = format!(
            "UPDATE commands SET state = 'running', started_at = ?2
             WHERE id = ?1 AND state = 'pending'
               AND (policy = ?3 OR substr(policy, 1, length(?4)) = ?4 OR substr(policy, 1, length(?5)) = ?5 OR substr(policy, 1, length(?6)) = ?6)
             RETURNING {COLUMNS}"
        );
        self.connection
            .query_row(
                &sql,
                params![
                    id,
                    crate::now_ms(),
                    crate::sandbox::AUTOMATIC_POLICY,
                    crate::sandbox::DEVELOPMENT_POLICY_PREFIX,
                    crate::sandbox::HOST_AUTOMATIC_PREFIX,
                    crate::sandbox::VERIFICATION_POLICY_PREFIX
                ],
                summary,
            )
            .optional()
    }

    pub(super) fn interrupt_automatic(&self, id: i64) -> rusqlite::Result<()> {
        self.connection.execute(
            "UPDATE commands SET state = 'interrupted', resolved_at = ?2
             WHERE id = ?1 AND state IN ('pending','running')
               AND id NOT IN (SELECT command FROM command_background)
               AND (policy = ?3 OR substr(policy, 1, length(?4)) = ?4 OR substr(policy, 1, length(?5)) = ?5 OR substr(policy, 1, length(?6)) = ?6)",
            params![
                id,
                crate::now_ms(),
                crate::sandbox::AUTOMATIC_POLICY,
                crate::sandbox::DEVELOPMENT_POLICY_PREFIX,
                crate::sandbox::HOST_AUTOMATIC_PREFIX,
                    crate::sandbox::VERIFICATION_POLICY_PREFIX
            ],
        )?;
        Ok(())
    }

    /// Settles commands that a stopped process left running. A background
    /// command belongs to the process that started it, so this process's own
    /// background commands stay running.
    pub(super) fn recover_running(&mut self) -> rusqlite::Result<()> {
        self.connection.execute(
            "UPDATE commands SET state = CASE WHEN cancel_requested = 1 THEN 'cancelled' ELSE 'interrupted' END,
                 resolved_at = ?1 WHERE state = 'running' AND (
                 id IN (SELECT command FROM command_background WHERE owner <> ?6)
                 OR (id NOT IN (SELECT command FROM command_background) AND policy <> ?2
                 AND substr(policy, 1, length(?3)) <> ?3 AND substr(policy, 1, length(?4)) <> ?4 AND substr(policy, 1, length(?5)) <> ?5))",
            params![
                crate::now_ms(),
                crate::sandbox::AUTOMATIC_POLICY,
                crate::sandbox::DEVELOPMENT_POLICY_PREFIX,
                crate::sandbox::HOST_AUTOMATIC_PREFIX,
                crate::sandbox::VERIFICATION_POLICY_PREFIX,
                super::background::owner()
            ],
        )?;
        Ok(())
    }

    /// Install recovery and completion delivery before returning a running
    /// receipt. The process and its original deadline stay with this worker.
    pub(super) fn release_quiet(&self, id: i64) -> rusqlite::Result<bool> {
        let tx = self.connection.unchecked_transaction()?;
        let changed = tx.execute(
            "INSERT INTO command_background SELECT id, ?2 FROM commands
             WHERE id=?1 AND state='running' AND cancel_requested=0
             AND decision IS NULL AND id NOT IN (SELECT command FROM command_background)",
            params![id, super::background::owner()],
        )?;
        if changed != 0 {
            tx.execute("INSERT INTO command_resumptions VALUES (?1)", [id])?;
        }
        tx.commit()?;
        Ok(changed != 0)
    }

    pub(super) fn is_background(&self, id: i64) -> rusqlite::Result<bool> {
        self.connection.query_row(
            "SELECT EXISTS(SELECT 1 FROM command_background WHERE command = ?1)",
            [id],
            |row| row.get(0),
        )
    }

    /// Records the request to stop a background command of this session and
    /// reports whether the command was still waiting to run or running.
    pub(super) fn request_stop(&self, session: &str, id: i64) -> rusqlite::Result<bool> {
        let changed = self.connection.execute(
            "UPDATE commands SET cancel_requested = 1,
                 state = CASE WHEN state = 'approved' THEN 'cancelled' ELSE state END,
                 resolved_at = CASE WHEN state = 'approved' THEN ?3 ELSE resolved_at END
             WHERE session = ?1 AND id = ?2 AND state IN ('approved','running')
               AND id IN (SELECT command FROM command_background)",
            params![session, id, crate::now_ms()],
        )?;
        Ok(changed != 0)
    }

    pub(super) fn progress(&self, id: i64) -> impl Fn(&str, &str) + '_ {
        move |stdout, stderr| {
            let partial = CommandOutput {
                exit_code: None,
                detail: "Running. This is the output so far.".into(),
                stdout: stdout.into(),
                stderr: stderr.into(),
            };
            if let Err(error) = self.record_progress(id, &partial) {
                eprintln!("Could not save command output: {error}");
            }
        }
    }

    /// Saves the output a running command has produced so far.
    pub(super) fn record_progress(&self, id: i64, output: &CommandOutput) -> rusqlite::Result<()> {
        let output = serde_json::to_string(output)
            .map_err(|error| rusqlite::Error::ToSqlConversionFailure(error.into()))?;
        self.connection.execute(
            "UPDATE commands SET output = json_set(?2, '$.reported_at_ms', ?3)
             WHERE id = ?1 AND state = 'running'",
            params![id, output, crate::now_ms()],
        )?;
        Ok(())
    }

    pub(super) fn cancelled(&self, id: i64) -> rusqlite::Result<bool> {
        self.connection.query_row(
            "SELECT cancel_requested FROM commands WHERE id = ?1",
            [id],
            |row| row.get(0),
        )
    }

    pub(super) fn finish(
        &mut self,
        id: i64,
        state: &str,
        output: &CommandOutput,
    ) -> rusqlite::Result<()> {
        let failed_exit = state == "failed"
            && output.detail == crate::sandbox::COMMAND_EXIT_ERROR
            && output.exit_code.is_some_and(|code| code != 0);
        let signature =
            super::failure_signature(output.exit_code.unwrap_or_default(), &output.stderr);
        let output = serde_json::to_string(output)
            .map_err(|error| rusqlite::Error::ToSqlConversionFailure(error.into()))?;
        let transaction = self
            .connection
            .transaction_with_behavior(TransactionBehavior::Immediate)?;
        let changed = transaction.execute(
            "UPDATE commands SET state = ?2, output = ?3, resolved_at = ?4 WHERE state = 'running' AND id = ?1",
            params![id, state, output, crate::now_ms()],
        )?;
        if changed == 1 && failed_exit {
            transaction.execute(
                "UPDATE command_observations SET signature = ?2 WHERE command = ?1",
                params![id, signature],
            )?;
            record_suggestion(&transaction, id)?;
        }
        transaction.commit()?;
        if changed == 1 && failed_exit {
            if let Err(error) = self.dispatch_findings() {
                eprintln!("Could not deliver a related finding: {error}");
            }
        }
        Ok(())
    }

    pub(super) fn pending_suggestion(&self) -> rusqlite::Result<Option<i64>> {
        self.connection.query_row(
            "SELECT id FROM improvement_suggestions WHERE dismissed = 0 ORDER BY id DESC LIMIT 1",
            [], |row| row.get(0),
        ).optional()
    }

    pub(super) fn suggestions(&self) -> rusqlite::Result<Vec<ImprovementSuggestion>> {
        let mut statement = self.connection.prepare(
            "SELECT id, argv, directory, first_command, second_command FROM improvement_suggestions
             WHERE dismissed = 0 ORDER BY id DESC LIMIT 8",
        )?;
        let rows = statement.query_map([], read_suggestion)?;
        rows.collect()
    }

    pub(super) fn suggestion(&self, id: i64) -> rusqlite::Result<Option<ImprovementSuggestion>> {
        self.connection.query_row(
            "SELECT id, argv, directory, first_command, second_command FROM improvement_suggestions
             WHERE id = ?1 AND dismissed = 0",
            [id], read_suggestion,
        ).optional()
    }

    pub(super) fn dismiss_suggestion(&self, id: i64) -> rusqlite::Result<bool> {
        let matched = self.connection.execute(
            "UPDATE improvement_suggestions SET dismissed = 1 WHERE id = ?1",
            [id],
        )?;
        Ok(matched != 0)
    }
}

fn record_suggestion(connection: &Connection, id: i64) -> rusqlite::Result<()> {
    connection.execute(
        "WITH scope AS (
             SELECT c.id, c.argv, c.directory, c.policy, o.signature, o.guidance,
                    COALESCE(json_extract(g.metadata, '$.repository'), '') AS repository
             FROM commands c JOIN command_observations o ON o.command = c.id
             LEFT JOIN command_git g ON g.command = c.id WHERE c.id = ?1 AND c.edit_id IS NULL
         ), previous AS (
             SELECT c.id, c.state, o.signature, c.resolved_at
             FROM scope JOIN commands c USING (argv, directory, policy)
             JOIN command_observations o ON o.command = c.id AND o.guidance = scope.guidance
             LEFT JOIN command_git g ON g.command = c.id
             WHERE c.id <> ?1 AND c.edit_id IS NULL AND c.state IN ('succeeded', 'failed')
               AND COALESCE(json_extract(g.metadata, '$.repository'), '') = scope.repository
             ORDER BY c.resolved_at DESC, c.id DESC LIMIT 2
         ), failures AS (
             SELECT id, resolved_at FROM previous
             WHERE state = 'failed' AND signature = (SELECT signature FROM scope)
         )
         INSERT INTO improvement_suggestions
              (id, first_command, second_command, argv, directory, policy, repository, signature, guidance)
         SELECT id,
                (SELECT id FROM failures ORDER BY resolved_at DESC, id DESC LIMIT 1 OFFSET 1),
                (SELECT id FROM failures ORDER BY resolved_at DESC, id DESC LIMIT 1),
                argv, directory, policy, repository, signature, guidance
         FROM scope WHERE (SELECT count(*) FROM failures) = 2
         ON CONFLICT(argv, directory, policy, repository, signature, guidance) DO NOTHING",
        [id],
    )?;
    connection.execute(
        "INSERT OR IGNORE INTO suggestion_observations
         SELECT s.id, c.id FROM commands c JOIN improvement_suggestions s USING (argv, directory, policy)
         JOIN command_observations o ON o.command = c.id
         LEFT JOIN command_git g ON g.command = c.id
         WHERE c.id = ?1 AND c.edit_id IS NULL AND s.dismissed = 0
           AND s.guidance = o.guidance AND s.signature = o.signature
           AND s.repository = COALESCE(json_extract(g.metadata, '$.repository'), '')",
        [id],
    )?;
    Ok(())
}

fn read_suggestion(row: &Row<'_>) -> rusqlite::Result<ImprovementSuggestion> {
    let id = row.get(0)?;
    Ok(ImprovementSuggestion {
        id,
        argv: read_json(row.get_ref(1)?.as_str()?, 1)?,
        directory: row.get(2)?,
        commands: [row.get(3)?, row.get(4)?, id],
    })
}

fn read_json<T: serde::de::DeserializeOwned>(text: &str, column: usize) -> rusqlite::Result<T> {
    serde_json::from_str(text).map_err(|error| {
        rusqlite::Error::FromSqlConversionFailure(column, rusqlite::types::Type::Text, error.into())
    })
}

// Recognize direct invocations only. Flags can redirect a check to another
// project, list tests, print help or skip execution.
fn checkout_operation<'a>(args: &[&'a str]) -> Option<&'a str> {
    match args {
        ["cargo", op @ ("test" | "check" | "build")]
        | ["go" | "dotnet" | "pnpm" | "yarn", op @ ("test" | "build")]
        | ["go", op @ ("test" | "build"), "./..."]
        | ["make", op @ ("check" | "test" | "build" | "ci")]
        | ["mise" | "npm" | "pnpm", "run", op @ ("ci" | "check" | "build" | "test")] => Some(op),
        ["pytest"] | ["npm", "test"] => Some("test"),
        _ => None,
    }
}

fn summary(row: &Row<'_>) -> rusqlite::Result<CommandSummary> {
    let state = match row.get_ref(5)?.as_str()? {
        "pending" => CommandState::Pending,
        "approved" => CommandState::Approved,
        "running" => CommandState::Running,
        "rejected" => CommandState::Rejected,
        "stale" => CommandState::Stale,
        "succeeded" => CommandState::Succeeded,
        "failed" => CommandState::Failed,
        "cancelled" => CommandState::Cancelled,
        "interrupted" => CommandState::Interrupted,
        _ => return Err(rusqlite::Error::InvalidQuery),
    };
    Ok(CommandSummary {
        id: row.get(0)?,
        argv: read_json(row.get_ref(1)?.as_str()?, 1)?,
        directory: row.get(2)?,
        snapshot: row.get(3)?,
        policy: row.get(4)?,
        state,
        edit_id: row.get(6)?,
        permission: None,
    })
}

/// A command row selected with `REVIEW`, including the permission reason.
fn reviewed(row: &Row<'_>) -> rusqlite::Result<CommandSummary> {
    let mut command = summary(row)?;
    if let Some(reason) = row.get::<_, Option<String>>(7)? {
        let rules: Option<String> = row.get(8)?;
        command.permission = Some(CommandPermission {
            reason,
            session_allowed: command.snapshot == super::HOST_SNAPSHOT && row.get(9)?,
            config_session_allowed: super::user_config::requested(&command) && row.get(9)?,
            optional: row.get(10)?,
            session_prefix: row.get(11)?,
            workspace_tool: row.get(12)?,
            suggested_rules: rules
                .map(|text| read_json(&text, 8))
                .transpose()?
                .unwrap_or_default(),
        });
    }
    Ok(command)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn checkout_receipts_use_launch_metadata_and_direct_invocations() -> Result<(), crate::Failure>
    {
        use super::super::{Arguments, HOST_SNAPSHOT};
        use serde_json::json;
        let root = tempfile::tempdir()?;
        let mut ledger = Ledger::open(&root.path().join("commands.sqlite3"))?;
        let policy = crate::sandbox::host_policy(false, true);
        for (index, (argv, directory, git_root, key)) in [
            (
                json!(["git", "clone", "--no-hardlinks", ".", "verify"]),
                ".",
                "",
                Some("created"),
            ),
            (json!(["git", "clone", ".", "--help"]), ".", "", None),
            (json!(["make", "test"]), "verify", "verify", Some("checked")),
            (json!(["make", "test"]), "verify", "", None),
            (json!(["cargo", "test", "--help"]), "verify", "verify", None),
            (json!(["mise", "run", "build"]), ".", "", None),
            (json!(["echo", "passed"]), "verify", "verify", None),
        ]
        .into_iter()
        .enumerate()
        {
            let args =
                Arguments::parse(&json!({"argv":argv,"preview":false,"directory":directory}))?;
            let git = json!({"root":git_root,"head":"abc"});
            let id = ledger
                .request(
                    &index.to_string(),
                    "main",
                    &args,
                    HOST_SNAPSHOT,
                    Some(&git),
                    &policy,
                )?
                .ok_or("command")?;
            ledger.claim_automatic(id)?.ok_or("claim")?;
            let mut output = super::super::detail("completed");
            output.exit_code = Some(0);
            ledger.finish(id, "succeeded", &output)?;
            let saved = ledger.get("main", id)?.ok_or("missing command")?;
            let mut receipt = json!({});
            ledger.checkout_evidence(&saved, &mut receipt)?;
            if let Some(key) = key {
                assert_eq!(receipt["checkout"][key], "verify");
                assert_eq!(receipt["checkout"]["head"], "abc");
                if key == "checked" {
                    assert_eq!(receipt["checkout"]["operation"], "test");
                }
            } else {
                assert!(receipt.get("checkout").is_none());
            }
        }
        Ok(())
    }

    #[test]
    fn running_command_reports_silence_until_output_arrives() -> Result<(), crate::Failure> {
        use super::super::{output, tools::ResultTool, Arguments, HOST_SNAPSHOT};
        let root = tempfile::tempdir()?;
        let mut ledger = Ledger::open(&root.path().join("commands.sqlite3"))?;
        let args =
            Arguments::parse(&serde_json::json!({"argv":["git","status"], "preview":false}))?;
        let id = ledger
            .request(
                "host",
                "main",
                &args,
                HOST_SNAPSHOT,
                None,
                &crate::sandbox::host_policy(false, true),
            )?
            .ok_or("command")?;
        ledger.claim_automatic(id)?.ok_or("claim")?;
        ledger.connection.execute(
            "UPDATE commands SET started_at = ?1 WHERE id = ?2",
            params![crate::now_ms() - 65_000, id],
        )?;
        let tool = ResultTool::new(ledger.reopen()?);
        let request = output::Request::parse(&serde_json::json!({"id":id}))?;
        let read = || tool.read("main", &request);
        assert!(tool.read("other", &request).is_err());
        let silent = read()?;
        assert_eq!(silent["state"], "running");
        assert_eq!(silent["timing"]["quiet"], true);
        assert_eq!(silent["timing"]["timeout_ms"], 600_000);
        assert!(silent["timing"]["elapsed_ms"]
            .as_i64()
            .is_some_and(|ms| ms >= 65_000));
        let mut partial = super::super::detail("Running");
        partial.stdout = "still working".into();
        ledger.record_progress(id, &partial)?;
        let live = read()?;
        assert_eq!(live["timing"]["quiet"], false);
        assert_eq!(live["output"]["stdout"], "still working");
        assert!(live["output"]["exit_code"].is_null());
        ledger.finish(id, "failed", &super::super::detail("Timeout"))?;
        ledger.record_progress(id, &partial)?;
        let done = read()?;
        assert_eq!(done["state"], "failed");
        assert_eq!(done["output"]["detail"], "Timeout");
        assert!(done.get("timing").is_none());
        Ok(())
    }

    #[test]
    fn exact_grants_keep_argv_boundaries_directory_and_session() -> Result<(), crate::Failure> {
        let root = tempfile::tempdir()?;
        let mut ledger = Ledger::open(&root.path().join("commands.sqlite3"))?;
        let snapshot = super::super::HOST_SNAPSHOT;
        let policy = crate::sandbox::host_policy(false, false);
        let mut args = super::super::Arguments::parse(&serde_json::json!({
            "argv":["touch","a b"], "preview":false,
        }))?;
        let id = ledger
            .request("grant", "session", &args, snapshot, None, &policy)?
            .ok_or("command")?;
        ledger.offer_session(id, None, None)?;
        assert!(ledger.decide(
            "session",
            id,
            snapshot,
            CommandDecision::SessionApprove,
            Some(&policy)
        )?);
        assert!(ledger.granted("session", &args)?);
        assert!(!ledger.granted("fork", &args)?);
        args.directory = "sub".into();
        assert!(!ledger.granted("session", &args)?);
        args.directory = ".".into();
        args.argv = vec!["touch".into(), "a".into(), "b".into()];
        assert!(!ledger.granted("session", &args)?);
        Ok(())
    }

    #[test]
    fn withdrawing_a_review_is_terminal_and_does_not_wake_the_worker() -> Result<(), crate::Failure>
    {
        let root = tempfile::tempdir()?;
        let mut ledger = Ledger::open(&root.path().join("commands.sqlite3"))?;
        let policy = crate::sandbox::host_policy(false, false);
        let snapshot = super::super::HOST_SNAPSHOT;
        let args = super::super::Arguments::parse(&serde_json::json!({
            "argv":["cargo","fmt","--all"], "preview":false,
        }))?;
        let id = ledger
            .request("shadow", "session", &args, snapshot, None, &policy)?
            .ok_or("command")?;
        assert!(!ledger.withdraw("other", id, snapshot)?);
        assert!(ledger.withdraw("session", id, snapshot)?);
        let ledger = ledger.reopen()?;
        assert_eq!(
            ledger.get("session", id)?.ok_or("missing history")?.state,
            CommandState::Cancelled
        );
        let remaining: i64 =
            ledger
                .connection
                .query_row("SELECT count(*) FROM command_resumptions", [], |row| {
                    row.get(0)
                })?;
        assert_eq!(remaining, 0);
        Ok(())
    }

    #[test]
    fn resumption_tracks_reviewed_commands_only() -> Result<(), crate::Failure> {
        let root = tempfile::tempdir()?;
        let mut ledger = Ledger::open(&root.path().join("commands.sqlite3"))?;
        let reviewed = crate::sandbox::host_policy(false, false);
        let automatic = crate::sandbox::host_policy(false, true);
        let cases = [
            (&reviewed, false, None, true),
            (&reviewed, false, Some(false), false),
            (&reviewed, true, None, false),
            (&reviewed, true, Some(true), true),
            (&automatic, false, Some(true), false),
        ];
        for (index, (policy, preview, resume, expected)) in cases.into_iter().enumerate() {
            let args = super::super::Arguments::parse(&serde_json::json!({
                "argv":["false"], "preview":preview, "resume":resume,
            }))?;
            let id = ledger
                .request(
                    &format!("action-{index}"),
                    "session",
                    &args,
                    super::super::HOST_SNAPSHOT,
                    None,
                    policy,
                )?
                .ok_or("missing command")?;
            let registered: bool = ledger.connection.query_row(
                "SELECT EXISTS(SELECT 1 FROM command_resumptions WHERE command=?1)",
                [id],
                |row| row.get(0),
            )?;
            assert_eq!(registered, expected, "case {index}");
        }
        Ok(())
    }

    #[test]
    fn verification_preflight_is_automatically_claimed_once() -> Result<(), crate::Failure> {
        let root = tempfile::tempdir()?;
        let mut ledger = Ledger::open(&root.path().join("commands.sqlite3"))?;
        let args = super::super::Arguments::parse(&serde_json::json!({
            "argv":["go","version"], "preview":false, "verification":true,
        }))?;
        let policy = format!(
            "{}{}",
            crate::sandbox::VERIFICATION_POLICY_PREFIX,
            "a".repeat(64)
        );
        let id = ledger
            .request(
                "preflight",
                "session",
                &args,
                &"b".repeat(64),
                None,
                &policy,
            )?
            .ok_or("missing preflight")?;
        assert!(ledger.claim(true)?.is_none());
        let command = ledger.claim_automatic(id)?.ok_or("preflight not claimed")?;
        assert_eq!(command.policy, policy);
        assert!(ledger.claim_automatic(id)?.is_none());
        ledger.interrupt_automatic(id)?;
        assert_eq!(
            ledger.get("session", id)?.ok_or("preflight missing")?.state,
            CommandState::Interrupted
        );
        Ok(())
    }

    #[test]
    fn verification_preflight_cannot_request_additional_authority() {
        let command = serde_json::json!({
            "argv":["printf","ok"], "preview":false, "verification":true,
        });
        for (key, value) in [
            ("preview", serde_json::json!(true)),
            ("edit_id", serde_json::json!(1)),
            ("outputs", serde_json::json!(["result"])),
            ("external_input", serde_json::json!("/tmp/data")),
            ("https_origin", serde_json::json!("https://example.invalid")),
        ] {
            let mut conflicting = command.clone();
            conflicting[key] = value;
            assert!(
                super::super::Arguments::parse(&conflicting).is_err(),
                "{key}"
            );
        }
    }

    #[test]
    fn command_migration_retains_pending_reviews() -> Result<(), crate::Failure> {
        let root = tempfile::tempdir()?;
        let path = root.path().join("commands.sqlite3");
        let old = Connection::open(&path)?;
        let schema = include_str!("schema.sql").replace(",\n    edit_id INTEGER", "");
        old.execute_batch(&schema)?;
        old.execute(
            "INSERT INTO commands (action,session,argv,directory,snapshot,policy,state,created_at)
             VALUES ('previous','session','[\"echo\"]','.',?1,?2,'pending',1)",
            params!["b".repeat(64), super::super::POLICY],
        )?;
        drop(old);

        let ledger = Ledger::open(&path)?;
        let row = ledger
            .get("session", 1)?
            .ok_or("missing migrated command")?;
        assert_eq!(row.argv, ["echo"]);
        assert_eq!(row.state, CommandState::Pending);
        assert_eq!(row.edit_id, None);
        Ok(())
    }

    #[test]
    fn only_an_exact_reviewed_request_dispatches_once_across_reopen() -> Result<(), crate::Failure>
    {
        let root = tempfile::tempdir()?;
        let db = root.path().join("commands.sqlite3");
        let mut ledger = Ledger::open(&db)?;
        let args = super::super::Arguments {
            argv: vec!["printf".into(), "two words".into()],
            directory: ".".into(),
            ..super::super::Arguments::default()
        };
        let snap = "a".repeat(64);
        let id = ledger
            .request(
                "tool-1",
                "session",
                &args,
                &snap,
                None,
                super::super::POLICY,
            )?
            .ok_or("command not saved")?;
        assert!(ledger.claim(true)?.is_none());
        drop(ledger);

        let mut ledger = Ledger::open(&db)?;
        assert_eq!(
            ledger.request(
                "tool-1",
                "session",
                &args,
                &snap,
                None,
                super::super::POLICY
            )?,
            Some(id)
        );
        assert!(!ledger.decide("other", id, &snap, CommandDecision::Approve, None)?);
        assert!(!ledger.decide(
            "session",
            id,
            &"b".repeat(64),
            CommandDecision::Approve,
            None
        )?);
        assert!(ledger.decide("session", id, &snap, CommandDecision::Approve, None)?);
        let claimed = ledger.claim(true)?.ok_or("approval not claimed")?;
        assert_eq!(claimed.argv, args.argv);
        assert!(ledger.decide("session", id, &snap, CommandDecision::Approve, None)?);
        assert!(ledger.claim(true)?.is_none());
        assert!(!ledger.decide("session", id, &snap, CommandDecision::Reject, None)?);
        drop(ledger);

        let mut ledger = Ledger::open(&db)?;
        ledger.recover_running()?;
        assert_eq!(
            ledger
                .get("session", id)?
                .ok_or("missing recovered command")?
                .state,
            CommandState::Interrupted
        );
        assert!(ledger.claim(true)?.is_none());
        Ok(())
    }

    #[test]
    fn repeated_exits_suggest_one_workspace_improvement() -> Result<(), crate::Failure> {
        let root = tempfile::tempdir()?;
        let db = root.path().join("commands.sqlite3");
        let mut ledger = Ledger::open(&db)?;
        let failed = ("failed", Some(1), crate::sandbox::COMMAND_EXIT_ERROR);
        let success = ("succeeded", Some(0), "Command completed.");
        let timeout = ("failed", Some(1), "Command exceeded its time limit.");

        for (number, outcome) in [failed, failed, success, failed, timeout, failed, failed]
            .into_iter()
            .enumerate()
        {
            run_command(&mut ledger, number, "make", outcome)?;
            assert!(ledger.pending_suggestion()?.is_none());
        }
        run_command(&mut ledger, 7, "cargo", failed)?;
        assert!(ledger.pending_suggestion()?.is_none());
        let id = run_command(&mut ledger, 8, "make", failed)?;
        let suggestion = ledger.suggestion(id)?.ok_or("missing suggestion")?;
        assert_eq!(suggestion.commands, [6, 7, id]);
        assert_eq!(ledger.pending_suggestion()?, Some(id));
        assert!(Ledger::open(&root.path().join("another-workspace"))?
            .suggestions()?
            .is_empty());

        drop(ledger);
        let mut ledger = Ledger::open(&db)?;
        assert_eq!(ledger.pending_suggestion()?, Some(id));
        assert!(ledger.dismiss_suggestion(id)?);
        assert!(ledger.dismiss_suggestion(id)?);
        run_command(&mut ledger, 9, "make", failed)?;
        assert!(ledger.pending_suggestion()?.is_none());
        assert!(ledger.suggestion(id)?.is_none());
        assert!(ledger.suggestions()?.is_empty());
        Ok(())
    }

    #[test]
    #[allow(
        clippy::too_many_lines,
        reason = "Keep the failure, diagnosis and delivery in one fixture"
    )]
    fn repeated_failure_sends_prior_diagnosis_and_preserves_draft_sources(
    ) -> Result<(), crate::Failure> {
        use harness_store::{EventKind, Message, ModelEventKind, Store};
        use serde_json::json;

        let temp = tempfile::tempdir()?;
        let workspace = temp.path().join("workspace");
        std::fs::create_dir(&workspace)?;
        let workspace = workspace.canonicalize()?;
        let identity = crate::config::workspace_identity(&workspace);
        let database = temp.path().join(format!("offline-{identity}.sqlite3"));
        let history = crate::workspace_history::History::register(&workspace, &database, true)?;
        let mut store = Store::open(&database)?;
        for session in ["prior", "wrong-repo", "current"] {
            store.open_session(session, crate::app::ACTOR)?;
        }
        let path = database.with_extension("sqlite3-commands");
        let mut ledger = Ledger::open(&path)?.with_history(history.clone());
        let command = super::super::Arguments {
            argv: vec!["make".into(), "check".into()],
            directory: ".".into(),
            ..super::super::Arguments::default()
        };
        let snapshot = "a".repeat(64);
        let mut ids = Vec::new();
        for (index, (session, repository)) in [
            ("prior", "repo"),
            ("wrong-repo", "other"),
            ("current", "repo"),
            ("current", "repo"),
            ("current", "repo"),
        ]
        .into_iter()
        .enumerate()
        {
            let git = json!({"repository": repository});
            let id = ledger
                .request(
                    &format!("fixture-{index}"),
                    session,
                    &command,
                    &snapshot,
                    Some(&git),
                    super::super::POLICY,
                )?
                .ok_or("missing command")?;
            assert!(ledger.decide(session, id, &snapshot, CommandDecision::Approve, None)?);
            assert_eq!(ledger.claim(true)?.ok_or("missing claim")?.id, id);
            ledger.finish(
                id,
                "failed",
                &CommandOutput {
                    exit_code: Some(6),
                    detail: crate::sandbox::COMMAND_EXIT_ERROR.into(),
                    stdout: String::new(),
                    stderr: "missing fixture prerequisite".into(),
                },
            )?;
            if index < 2 {
                let earlier = i64::try_from(index)? * 10 + 1;
                ledger.connection.execute(
                    "UPDATE command_observations SET guidance = 'earlier revision' WHERE command = ?1",
                    [id],
                )?;
                ledger.connection.execute(
                    "UPDATE commands SET resolved_at = ?2 WHERE id = ?1",
                    params![id, earlier],
                )?;
                store.enqueue_owned(
                    &Message {
                        session,
                        id: "turn",
                        actor: crate::app::ACTOR,
                        payload: b"Diagnose the failure",
                    },
                    earlier,
                )?;
                store.activate(session, earlier)?;
                let lease = store
                    .claim_next(earlier, 5)?
                    .ok_or("missing fixture session")?;
                store.import_inbox(&lease, earlier + 1)?;
                store.append_model_event(&lease, ModelEventKind::Output,
                    &serde_json::to_vec(&json!({"content": {"text": format!("missing fixture prerequisite in {session}")}}))?,
                    earlier + 2)?;
            }
            ids.push(id);
        }
        let suggestion = ledger.pending_suggestion()?.ok_or("missing suggestion")?;
        assert_eq!(suggestion, ids[4]);
        assert_eq!(ledger.suggestions()?.len(), 1);
        assert_eq!(store.reconcile(crate::now_ms())?, 2); // Expired fixture runs only.
        assert!(store.activations("current")?.is_empty());
        let context = history.draft_context(suggestion)?;
        assert_eq!(context["related"]["source"]["session"], "prior");
        assert_eq!(
            context["observations"]
                .as_array()
                .ok_or("missing observations")?
                .len(),
            3
        );

        store.enqueue_owned(
            &Message {
                session: "current",
                id: "turn",
                actor: crate::app::ACTOR,
                payload: b"Continue",
            },
            100,
        )?;
        store.activate("current", 100)?;
        let lease = store.claim_next(100, 5)?.ok_or("missing current session")?;
        assert_eq!(lease.session(), "current");
        ledger.dispatch_findings()?;
        store.import_inbox(&lease, 101)?;
        let events = store.events("current", 0)?;
        let findings: Vec<_> = events
            .iter()
            .filter(|event| event.kind == EventKind::RelatedFinding)
            .collect();
        assert_eq!(findings.len(), 1);
        assert!(
            String::from_utf8(store.payload(&findings[0].payload_digest)?)?
                .contains("missing fixture prerequisite in prior")
        );
        Ok(())
    }

    fn run_command(
        ledger: &mut Ledger,
        number: usize,
        executable: &str,
        outcome: (&str, Option<i32>, &str),
    ) -> Result<i64, crate::Failure> {
        let session = if number % 2 == 0 { "one" } else { "two" };
        let args = super::super::Arguments {
            argv: vec![executable.into(), "test".into()],
            directory: ".".into(),
            ..super::super::Arguments::default()
        };
        let snap = "a".repeat(64);
        let id = ledger
            .request(
                &format!("tool-{number}"),
                session,
                &args,
                &snap,
                None,
                super::super::POLICY,
            )?
            .ok_or("command not saved")?;
        assert!(ledger.decide(session, id, &snap, CommandDecision::Approve, None)?);
        assert_eq!(ledger.claim(true)?.ok_or("approval not claimed")?.id, id);
        ledger.finish(
            id,
            outcome.0,
            &CommandOutput {
                exit_code: outcome.1,
                detail: outcome.2.into(),
                stdout: String::new(),
                stderr: String::new(),
            },
        )?;
        Ok(id)
    }
}
