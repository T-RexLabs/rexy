//! Workspace revisions and operator-controlled matched trials.

pub(crate) mod assessment;
mod automation;
mod draft;
mod replay;
mod training;
mod trajectory;
mod trial;

use crate::{
    app::rpc_error,
    config::ModelProfile,
    extensions::{Registry, SkillLibrary},
    now_ms, Failure,
};
use harness_runtime::worker::Limits;
use rexy_protocol::{Guidance, ImprovementCall, RemoteError};
use rusqlite::{params, Connection, OptionalExtension, TransactionBehavior};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use sha2::{Digest, Sha256};
use std::{
    collections::{BTreeMap, BTreeSet},
    fs::File,
    io::Read,
    path::{Path, PathBuf},
    sync::{
        atomic::{AtomicBool, Ordering},
        Arc,
    },
    thread::{self, JoinHandle},
    time::Duration,
};

const MAX_SUITE_BYTES: usize = 1024 * 1024;
const MAX_GUIDANCE_BYTES: usize = 64 * 1024;

const SCHEMA: &str = "
    CREATE TABLE IF NOT EXISTS bundles (
        digest TEXT PRIMARY KEY, guidance TEXT NOT NULL
    );
    CREATE TABLE IF NOT EXISTS revisions (
        digest TEXT PRIMARY KEY REFERENCES bundles(digest),
        base TEXT NOT NULL REFERENCES bundles(digest), description TEXT NOT NULL
    );
    CREATE TABLE IF NOT EXISTS active_revision (
        slot INTEGER PRIMARY KEY CHECK(slot = 1), current TEXT NOT NULL REFERENCES bundles(digest),
        previous TEXT REFERENCES bundles(digest), original TEXT NOT NULL REFERENCES bundles(digest)
    );
    CREATE TABLE IF NOT EXISTS session_revisions (
        session TEXT PRIMARY KEY, digest TEXT NOT NULL REFERENCES bundles(digest)
    );
    CREATE TABLE IF NOT EXISTS trials (
        id INTEGER PRIMARY KEY, baseline TEXT NOT NULL REFERENCES bundles(digest),
        candidate TEXT NOT NULL REFERENCES bundles(digest), plan TEXT NOT NULL, suite TEXT NOT NULL,
        contract TEXT NOT NULL, configuration TEXT NOT NULL, epoch INTEGER NOT NULL, status TEXT NOT NULL,
        report TEXT, failure TEXT
    );
    CREATE TABLE IF NOT EXISTS drafts (
        id INTEGER PRIMARY KEY, base TEXT NOT NULL REFERENCES bundles(digest), description TEXT NOT NULL,
        status TEXT NOT NULL, proposal TEXT, revision TEXT, failure TEXT
    );
    CREATE TABLE IF NOT EXISTS revision_suggestions (
        revision TEXT NOT NULL REFERENCES revisions(digest),
        suggestion INTEGER NOT NULL,
        context TEXT NOT NULL,
        PRIMARY KEY(revision, suggestion)
    );
    CREATE TABLE IF NOT EXISTS revision_decisions (
        id INTEGER PRIMARY KEY, kind TEXT NOT NULL, previous TEXT NOT NULL, revision TEXT NOT NULL,
        trial INTEGER REFERENCES trials(id), at_ms INTEGER NOT NULL
    );
    CREATE TABLE IF NOT EXISTS automation_review (
        suggestion INTEGER PRIMARY KEY, reason TEXT NOT NULL
    );
    CREATE TABLE IF NOT EXISTS training_runs (
        id INTEGER PRIMARY KEY, task TEXT NOT NULL, status TEXT NOT NULL, stage TEXT NOT NULL,
        result TEXT, failure TEXT
    );";

pub(crate) struct Improvements {
    connection: Connection,
    path: PathBuf,
    settings: Settings,
    running: Option<Running>,
    training: Option<Running>,
}

struct Settings {
    workspace: PathBuf,
    task_registry: PathBuf,
    conversation: ModelProfile,
    management: Result<Management, String>,
}

struct Management {
    fixtures: Result<Option<PathBuf>, String>,
    registry: Result<Option<PathBuf>, String>,
    evaluation: Result<Option<Evaluation>, String>,
}

struct Evaluation {
    path: PathBuf,
    digest: String,
    profile: ModelProfile,
}

struct Running {
    id: i64,
    stop: Arc<AtomicBool>,
    handle: JoinHandle<()>,
}

pub(super) struct Bundle {
    guidance: Guidance,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Suite {
    cases: Vec<Case>,
    model_calls: u32,
    tokens: u32,
    duration_ms: u32,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Case {
    name: String,
    prompt: String,
    files: BTreeMap<String, String>,
    expected: BTreeMap<String, String>,
    #[serde(default)]
    replay: Option<replay::Script>,
    #[serde(default)]
    completion_reply: Option<String>,
}

impl Suite {
    fn limits(&self) -> Limits {
        Limits {
            model_calls: self.model_calls,
            tokens: self.tokens,
            duration_ms: self.duration_ms,
            ..Limits::default()
        }
    }

    fn read(bytes: &[u8]) -> Result<(Self, String), Failure> {
        let suite: Self = serde_json::from_slice(bytes)?;
        if suite.cases.is_empty()
            || suite.cases.len() > 16
            || !(1..=8).contains(&suite.model_calls)
            || !(1..=32_768).contains(&suite.tokens)
            || !(1..=60_000).contains(&suite.duration_ms)
        {
            return Err("Invalid fixture count or trial budget".into());
        }
        let mut names = BTreeSet::new();
        let mut replays = BTreeSet::new();
        for case in &suite.cases {
            if case.name.trim().is_empty()
                || !names.insert(&case.name)
                || case.prompt.trim().is_empty()
                || case.prompt.len() > 2_048
                || case.completion_reply.as_ref().is_some_and(|reply| {
                    reply.is_empty() || reply.len() > 128 || reply.trim() != reply
                })
                || (case.expected.is_empty() && case.replay.is_none())
                || case.replay.as_ref().is_some_and(|replay| {
                    !replay.valid() || replay.suggestion.is_some_and(|id| !replays.insert(id))
                })
                || case.expected.len() > 4
                || case.files.len() > 32
                || case.files.iter().chain(&case.expected).any(|(path, text)| {
                    !crate::workspace::valid_path(path) || !crate::workspace::valid_text(text)
                })
            {
                return Err("Invalid fixture path, name, prompt or text".into());
            }
        }
        Ok((suite, digest(bytes)))
    }
}

#[derive(Serialize)]
struct Plan {
    baseline: String,
    epoch: i64,
    candidate: String,
    suite: String,
    contract: String,
    configuration: String,
    provider: &'static str,
    model: String,
    cases: usize,
    required_replays: Vec<i64>,
    model_calls_per_run: u32,
    tokens_per_run: u32,
    duration_ms_per_run: u32,
}

impl Plan {
    fn token(&self) -> Result<String, Failure> {
        Ok(digest(&serde_json::to_vec(self)?))
    }
}

impl Improvements {
    pub(crate) fn has_decisions(database: &Path) -> Result<bool, Failure> {
        let path = database.with_extension("improvements.sqlite3");
        if !path.try_exists()? {
            return Ok(false);
        }
        let connection =
            Connection::open_with_flags(path, rusqlite::OpenFlags::SQLITE_OPEN_READ_ONLY)?;
        connection.busy_timeout(Duration::from_secs(2))?;
        Ok(epoch(&connection)? != 0)
    }

    pub(crate) fn start(
        workspace: &Path,
        database: &Path,
        profile: Option<&ModelProfile>,
        registry: &Registry,
        local_management: bool,
        existing_sessions: impl FnOnce() -> Result<Vec<String>, harness_store::Error>,
    ) -> Result<Self, Failure> {
        let path = database.with_extension("improvements.sqlite3");
        let management =
            Management::open(workspace, local_management).map_err(|error| error.to_string());
        if !path.exists() {
            if let Err(reason) = &management {
                return Err(reason.clone().into());
            }
        }
        let settings = Settings {
            workspace: workspace.to_owned(),
            task_registry: database.with_extension("task-contracts"),
            conversation: profile
                .ok_or("Configure a conversation provider to load pinned guidance")?
                .clone(),
            management,
        };
        if database
            .parent()
            .ok_or("Missing state directory")?
            .canonicalize()?
            .starts_with(workspace)
        {
            return Err("Keep Rexy's improvement state outside the workspace".into());
        }
        let mut connection = connect(&path)?;
        connection.execute_batch(SCHEMA)?;
        let tx = connection.transaction_with_behavior(TransactionBehavior::Immediate)?;
        let has_suggestion: bool = tx.query_row(
            "SELECT EXISTS(SELECT 1 FROM pragma_table_info('drafts') WHERE name = 'suggestion')",
            [],
            |row| row.get(0),
        )?;
        if !has_suggestion {
            tx.execute_batch("ALTER TABLE drafts ADD COLUMN suggestion INTEGER;")?;
        }
        let has_context: bool = tx.query_row(
            "SELECT EXISTS(SELECT 1 FROM pragma_table_info('drafts') WHERE name = 'context')",
            [],
            |row| row.get(0),
        )?;
        if !has_context {
            tx.execute_batch(
                "ALTER TABLE drafts ADD COLUMN context TEXT NOT NULL DEFAULT 'null';",
            )?;
            tx.execute_batch(
                "INSERT OR IGNORE INTO revision_suggestions
                 SELECT d.revision, d.suggestion, d.context FROM drafts d JOIN revisions r ON r.digest = d.revision
                 WHERE d.suggestion IS NOT NULL;",
            )?;
        }
        let existing = active(&tx).optional()?;
        if existing.is_none() || local_management && epoch(&tx)? == 0 {
            let initial = Guidance {
                instructions: settings.conversation.instructions().to_owned(),
                skills: registry.workspace_skill_sources(),
            };
            let first = store_bundle(&tx, &initial)?;
            tx.execute(
                "INSERT INTO active_revision VALUES (1, ?1, NULL, ?1)
                 ON CONFLICT(slot) DO UPDATE SET current=excluded.current, original=excluded.original
                 WHERE active_revision.current<>excluded.current",
                [&first],
            )?;
            if existing.is_none() {
                for session in existing_sessions()? {
                    tx.execute(
                        "INSERT INTO session_revisions SELECT ?1, original FROM active_revision WHERE slot=1
                         ON CONFLICT(session) DO NOTHING", [&session],
                    )?;
                }
            }
        }
        tx.execute("UPDATE trials SET status='interrupted', failure='Server restarted' WHERE status='running'", [])?;
        tx.execute("UPDATE drafts SET status='interrupted', failure='Server restarted' WHERE status='running'", [])?;
        tx.execute("UPDATE training_runs SET status='interrupted', failure='Server restarted' WHERE status='running'", [])?;
        tx.commit()?;
        Ok(Self {
            connection,
            path,
            settings,
            running: None,
            training: None,
        })
    }

    pub(crate) fn catalog(&self) -> Result<Vec<rexy_protocol::Extension>, Failure> {
        let revision = active(&self.connection)?;
        let bundle = load_bundle(&self.connection, &revision)?;
        let registry = Registry::from_sources(&bundle.guidance.skills)?;
        Ok(registry.catalog().to_vec())
    }

    pub(crate) fn routes(&self, library: SkillLibrary) -> Result<Routes, Failure> {
        Ok(Routes {
            connection: connect(&self.path)?,
            loaded: BTreeMap::new(),
            registered: BTreeSet::new(),
            library,
        })
    }

    pub(crate) fn pin(
        &self,
        store: &mut harness_store::Store,
        session: &str,
    ) -> Result<(), Failure> {
        self.connection.execute(
            "INSERT INTO session_revisions SELECT ?1, current FROM active_revision WHERE slot=1
             ON CONFLICT(session) DO NOTHING",
            [session],
        )?;
        let (_, bundle) = session_bundle(&self.connection, session)?;
        let registry = Registry::from_sources(&bundle.guidance.skills)?;
        store.pin_session_tools(session, crate::app::ACTOR, &registry.pins())?;
        Ok(())
    }

    pub(crate) fn call(
        &mut self,
        session: &str,
        current_model: &str,
        request: ImprovementCall,
    ) -> Result<Value, RemoteError> {
        if let Err(reason) = &self.settings.management {
            return Err(rpc_error(-32002, reason));
        }
        self.operate(session, current_model, request)
            .map_err(|error| rpc_error(-32002, &error.to_string()))
    }

    pub(crate) fn setup_needed(&self) -> Option<&str> {
        self.settings.management.as_ref().err().map(String::as_str)
    }

    pub(crate) fn suggestion_review(
        &self,
        id: i64,
    ) -> Result<(Option<Value>, Option<Value>), Failure> {
        let draft = self
            .connection
            .query_row(
                "SELECT id FROM drafts WHERE suggestion = ?1 ORDER BY id DESC LIMIT 1",
                [id],
                |row| row.get::<_, i64>(0),
            )
            .optional()?;
        let Some(id) = draft else {
            return Ok((None, None));
        };
        let draft = self.draft_status(id)?;
        let trial = self.connection.query_row(
            "SELECT trials.id, trials.candidate, trials.status, trials.report, trials.failure
             FROM trials JOIN drafts ON trials.candidate = drafts.revision AND trials.baseline = drafts.base
             WHERE drafts.id = ?1 ORDER BY trials.id DESC LIMIT 1",
            [id], read_trial,
        ).optional()?;
        Ok((Some(draft), trial))
    }

    fn reap_trial(&mut self) {
        if self
            .running
            .as_ref()
            .is_some_and(|job| job.handle.is_finished())
        {
            if let Some(job) = self.running.take() {
                let _ = job.handle.join();
            }
        }
    }

    fn operate(
        &mut self,
        session: &str,
        model: &str,
        request: ImprovementCall,
    ) -> Result<Value, Failure> {
        self.reap_trial();
        match request {
            ImprovementCall::Train { task } => self.start_training(session, model, task, None),
            ImprovementCall::TrainingImport { profile, cases } => {
                self.start_training(session, model, profile.task.clone(), Some((profile, cases)))
            }
            ImprovementCall::TrainingList => self.training_list(),
            ImprovementCall::TrainingStatus { id } => self.training_status(id),
            ImprovementCall::TrainingExport { id } => self.training_export(id),
            ImprovementCall::TrainingCancel { id } => self.cancel_training(id),
            ImprovementCall::TrainingUse { .. } => {
                Err("Open a new session with the training profile".into())
            }
            ImprovementCall::List => self.list(),
            ImprovementCall::Draft { description } => {
                self.start_draft(model, &description, None, Value::Null)
            }
            ImprovementCall::ReviewSuggestion { .. }
            | ImprovementCall::DismissSuggestion { .. }
            | ImprovementCall::DraftSuggestion { .. } => {
                Err("Review the workspace suggestion first".into())
            }
            ImprovementCall::DraftStatus { id } => self.draft_status(id),
            ImprovementCall::SealDraft { id, revision } => self.seal_draft(id, &revision),
            ImprovementCall::Inspect { revision } => self.inspect(&revision),
            ImprovementCall::Stage {
                base,
                description,
                guidance,
            } => self.stage(&base, &description, &guidance, None),
            ImprovementCall::Preview { revision } => {
                let (plan, _, _) = self.plan(&revision, model)?;
                Ok(json!({ "plan": plan.token()?, "configuration": plan }))
            }
            ImprovementCall::Run { revision, plan } => self.launch(&revision, model, &plan),
            ImprovementCall::ReviewTrial { id } => self.trial_review(id),
            ImprovementCall::Cancel { id } => self.cancel(id),
            ImprovementCall::Promote { id, revision } => self.promote(id, &revision),
            ImprovementCall::Rollback { active, epoch } => self.rollback(&active, epoch),
        }
    }

    fn inspect(&self, revision: &str) -> Result<Value, Failure> {
        let revision = if revision == "active" {
            active(&self.connection)?
        } else {
            revision.to_owned()
        };
        let current = load_bundle(&self.connection, &revision)?;
        let previous: Option<String> = self
            .connection
            .query_row(
                "SELECT base FROM revisions WHERE digest=?1",
                [&revision],
                |row| row.get(0),
            )
            .optional()?;
        let can_preview = previous.as_deref() == Some(active(&self.connection)?.as_str());
        let diff = if let Some(previous) = previous {
            let baseline = load_bundle(&self.connection, &previous)?;
            let left = serde_json::to_string_pretty(&baseline.guidance)?;
            let right = serde_json::to_string_pretty(&current.guidance)?;
            similar::TextDiff::from_lines(&left, &right)
                .unified_diff()
                .header("baseline", "candidate")
                .to_string()
        } else {
            String::new()
        };
        Ok(
            json!({ "revision": revision, "guidance": current.guidance, "diff": diff, "can_preview": can_preview }),
        )
    }

    fn list(&self) -> Result<Value, Failure> {
        let mut trials = self.connection.prepare(
            "SELECT id, candidate, status, report, failure FROM trials ORDER BY id DESC LIMIT 8",
        )?;
        let results = trials
            .query_map([], read_trial)?
            .collect::<rusqlite::Result<Vec<_>>>()?;
        let mut staged = self
            .connection
            .prepare("SELECT digest, description FROM revisions ORDER BY rowid DESC LIMIT 8")?;
        let revisions = staged
            .query_map([], |row| {
                Ok(json!({
                    "revision": row.get::<_, String>(0)?, "description": row.get::<_, String>(1)?
                }))
            })?
            .collect::<rusqlite::Result<Vec<_>>>()?;
        let previous: Option<String> = self.connection.query_row(
            "SELECT previous FROM active_revision WHERE slot=1",
            [],
            |row| row.get(0),
        )?;
        let mut decisions = self.connection.prepare(
            "SELECT id,revision,previous,trial FROM revision_decisions ORDER BY id DESC LIMIT 8",
        )?;
        let decisions = decisions
            .query_map([], |row| {
                Ok(harness_runtime::evaluation::ReviewDecision {
                    generation: row.get(0)?,
                    active: row.get(1)?,
                    previous: row.get(2)?,
                    trial: row.get(3)?,
                })
            })?
            .collect::<rusqlite::Result<Vec<_>>>()?;
        Ok(
            json!({ "active": active(&self.connection)?, "previous": previous, "epoch": epoch(&self.connection)?, "trials": results, "candidates": revisions, "drafts": self.recent_drafts()?, "decisions": decisions }),
        )
    }

    fn trial_review(&self, id: i64) -> Result<Value, Failure> {
        let trial = self.connection.query_row(
            "SELECT id, candidate, status, report, failure FROM trials WHERE id = ?1",
            [id],
            read_trial,
        )?;
        let (older, newer, previous): (Option<i64>, Option<i64>, Option<String>) =
            self.connection.query_row(
                "SELECT (SELECT MAX(id) FROM trials WHERE id < ?1),
                        (SELECT MIN(id) FROM trials WHERE id > ?1), previous
                 FROM active_revision WHERE slot = 1",
                [id],
                |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?)),
            )?;
        Ok(json!({
            "trial": trial, "older": older, "newer": newer, "previous": previous,
            "active": active(&self.connection)?, "epoch": epoch(&self.connection)?,
        }))
    }

    fn stage(
        &mut self,
        base: &str,
        description: &str,
        guidance: &Guidance,
        suggestion: Option<(i64, String)>,
    ) -> Result<Value, Failure> {
        if description.trim().is_empty() || description.len() > 512 {
            return Err("Describe the improvement in 1 to 512 bytes".into());
        }
        let tx = self
            .connection
            .transaction_with_behavior(TransactionBehavior::Immediate)?;
        let base = if base == "active" {
            active(&tx)?
        } else {
            base.to_owned()
        };
        if active(&tx)? != base {
            return Err(
                "The active revision changed. Review the change against the new active revision."
                    .into(),
            );
        }
        let revision = store_bundle(&tx, guidance)?;
        if revision == base {
            return Err("The candidate matches the active revision".into());
        }
        tx.execute(
            "INSERT INTO revisions VALUES (?1, ?2, ?3) ON CONFLICT(digest) DO UPDATE SET base=excluded.base, description=excluded.description",
            params![revision, base, description],
        )?;
        if let Some((id, context)) = suggestion {
            tx.execute(
                "INSERT INTO revision_suggestions VALUES (?1, ?2, ?3)
                 ON CONFLICT(revision,suggestion) DO UPDATE SET context=excluded.context
                 WHERE revision_suggestions.context = 'null'",
                params![revision, id, context],
            )?;
        }
        tx.commit()?;
        self.inspect(&revision)
    }

    fn plan(&self, candidate: &str, model: &str) -> Result<(Plan, Suite, trial::Driver), Failure> {
        let baseline = active(&self.connection)?;
        let base: String = self.connection.query_row(
            "SELECT base FROM revisions WHERE digest=?1",
            [candidate],
            |row| row.get(0),
        )?;
        if baseline != base || candidate == baseline {
            return Err("The candidate must be sealed against the current active revision".into());
        }
        let (mut suite, digest) = self.settings.read_suite()?;
        let required_replays = replay::required(&self.connection, candidate, &mut suite)?;
        let (registry, contract) = self.settings.verifier(&suite)?;
        let (profile, model) = self.settings.evaluation()?.map_or_else(
            || (&self.settings.conversation, model),
            |evaluation| (&evaluation.profile, evaluation.profile.default_model()),
        );
        let plan = Plan {
            baseline,
            epoch: epoch(&self.connection)?,
            candidate: candidate.to_owned(),
            suite: digest,
            contract: contract.clone(),
            configuration: self.settings.configuration_digest()?,
            provider: profile.provider_name(),
            model: model.to_owned(),
            cases: suite.cases.len(),
            required_replays: required_replays.clone(),
            model_calls_per_run: suite.model_calls,
            tokens_per_run: suite.tokens,
            duration_ms_per_run: suite.duration_ms,
        };
        let driver = trial::Driver {
            profile: profile.clone(),
            model: model.to_owned(),
            registry,
            contract,
            required_replays,
        };
        Ok((plan, suite, driver))
    }

    fn launch(&mut self, revision: &str, model: &str, token: &str) -> Result<Value, Failure> {
        if self.running.is_some() {
            return Err("A comparison is already running".into());
        }
        let (plan, suite, driver) = self.plan(revision, model)?;
        if plan.token()? != token {
            return Err("Preview the current comparison before starting it".into());
        }
        let baseline = load_bundle(&self.connection, &plan.baseline)?;
        let candidate = load_bundle(&self.connection, &plan.candidate)?;
        let diff = self.inspect(revision)?["diff"]
            .as_str()
            .unwrap_or_default()
            .to_owned();
        let identity = harness_runtime::evaluation::ComparisonIdentity {
            baseline: plan.baseline.clone(),
            candidate: plan.candidate.clone(),
            suite: plan.suite.clone(),
            contract: plan.contract.clone(),
            configuration: plan.configuration.clone(),
            generation: plan.epoch,
        };
        let id: i64 = self.connection.query_row(
            "INSERT INTO trials(baseline,candidate,plan,suite,contract,configuration,epoch,status)
             VALUES (?1,?2,?3,?4,?5,?6,?7,'running') RETURNING id",
            params![
                plan.baseline,
                plan.candidate,
                token,
                plan.suite,
                plan.contract,
                plan.configuration,
                plan.epoch,
            ],
            |row| row.get(0),
        )?;
        let worker_db = connect(&self.path)?;
        let stop = Arc::new(AtomicBool::new(false));
        let worker_stop = stop.clone();
        let spawned = thread::Builder::new().name("rexy-improvement-trial".into()).spawn(move || {
            let result = driver.compare(&suite, &baseline, &candidate, &worker_stop);
            let (status, report, error) = match result.and_then(|mut report| {
                report.identity = Some(identity);
                report.diff = diff;
                Ok(serde_json::to_string(&report)?)
            }) {
                Ok(report) => ("completed", Some(report), None),
                Err(error) => ("failed", None, Some(error.to_string())),
            };
            if let Err(error) = worker_db.execute(
                "UPDATE trials SET status=?2, report=?3, failure=?4 WHERE id=?1 AND status='running'",
                params![id, status, report, error],
            ) {
                eprintln!("Could not save trial result: {error}");
            }
        });
        match spawned {
            Ok(handle) => self.running = Some(Running { id, stop, handle }),
            Err(error) => {
                self.connection.execute("UPDATE trials SET status='failed', failure='Could not start worker' WHERE id=?1", [id])?;
                return Err(error.into());
            }
        }
        Ok(json!({ "id": id, "status": "running" }))
    }

    fn cancel(&self, id: i64) -> Result<Value, Failure> {
        let running = self
            .running
            .as_ref()
            .filter(|job| job.id == id)
            .ok_or("That trial is not running")?;
        let changed = self.connection.execute(
            "UPDATE trials SET status='cancelled', failure='Operator cancelled' WHERE id=?1 AND status='running'", [id]
        )?;
        if changed == 0 {
            return Err("That trial has already finished".into());
        }
        running.stop.store(true, Ordering::Relaxed);
        Ok(json!({ "id": id, "status": "cancelled" }))
    }

    fn promote(&mut self, trial: i64, revision: &str) -> Result<Value, Failure> {
        let (mut fixtures, suite) = self.settings.read_suite()?;
        let (_, contract) = self.settings.verifier(&fixtures)?;
        let configuration = self.settings.configuration_digest()?;
        let tx = self
            .connection
            .transaction_with_behavior(TransactionBehavior::Immediate)?;
        let baseline = active(&tx)?;
        let report: Option<String> = tx.query_row(
            "SELECT report FROM trials WHERE id=?1 AND candidate=?2 AND baseline=?3 AND suite=?4
             AND contract=?5 AND configuration=?6 AND status='completed'
             AND epoch=(SELECT COALESCE(MAX(id),0) FROM revision_decisions)",
            params![trial, revision, baseline, suite, contract, configuration], |row| row.get(0),
        ).optional()?.flatten();
        let report: harness_runtime::evaluation::ComparisonReport = serde_json::from_str(
            report
                .as_deref()
                .ok_or("The comparison is incomplete or out of date")?,
        )?;
        let required = replay::required(&tx, revision, &mut fixtures)?;
        if !required.is_empty() && report.required_replays != required {
            return Err("Run the comparison with the linked failure replays".into());
        }
        if !report.eligible || !harness_runtime::evaluation::qualifies(&report.cases, &required) {
            return Err(
                "Promotion requires every candidate check to pass and at least one improvement"
                    .into(),
            );
        }
        record_revision(&tx, "promote", &baseline, revision, Some(trial))?;
        tx.commit()?;
        Ok(json!({ "active": revision, "previous": baseline }))
    }

    fn rollback(&mut self, confirmed: &str, confirmed_epoch: i64) -> Result<Value, Failure> {
        let tx = self
            .connection
            .transaction_with_behavior(TransactionBehavior::Immediate)?;
        let current = active(&tx)?;
        if current != confirmed || epoch(&tx)? != confirmed_epoch {
            return Err("The active revision changed. Confirm the current revision first.".into());
        }
        let previous: Option<String> = tx.query_row(
            "SELECT previous FROM active_revision WHERE slot=1",
            [],
            |row| row.get(0),
        )?;
        let previous = previous.ok_or("No previous revision to restore")?;
        record_revision(&tx, "rollback", &current, &previous, None)?;
        tx.commit()?;
        Ok(json!({ "active": previous, "previous": current }))
    }
}

impl Drop for Improvements {
    fn drop(&mut self) {
        if let Some(training) = self.training.take() {
            training.stop.store(true, Ordering::Relaxed);
            let _ = self.connection.execute(
                "UPDATE training_runs SET status='interrupted', failure='Server stopped' WHERE id=?1 AND status='running'",
                [training.id],
            );
        }
        if let Some(running) = self.running.take() {
            running.stop.store(true, Ordering::Relaxed);
            let _ = self.connection.execute(
                "UPDATE trials SET status='interrupted', failure='Server stopped' WHERE id=?1 AND status='running'",
                [running.id],
            );
            // A provider may still be finishing a bounded request.
            thread::spawn(move || {
                let _ = running.handle.join();
            });
        }
    }
}

fn read_trial(row: &rusqlite::Row<'_>) -> rusqlite::Result<Value> {
    let report: Option<String> = row.get(3)?;
    Ok(
        json!({ "id": row.get::<_, i64>(0)?, "candidate": row.get::<_, String>(1)?,
        "status": row.get::<_, String>(2)?, "results": report.as_deref().and_then(|text| serde_json::from_str::<Value>(text).ok()),
        "reason": row.get::<_, Option<String>>(4)? }),
    )
}

impl Evaluation {
    fn open(path: PathBuf) -> Result<Self, Failure> {
        let id = digest(&bounded_read(&path, MAX_GUIDANCE_BYTES)?);
        let profile = ModelProfile::evaluation(&path)?;
        if id != digest(&bounded_read(&path, MAX_GUIDANCE_BYTES)?) {
            return Err("Evaluation configuration changed while loading".into());
        }
        Ok(Self {
            path,
            digest: id,
            profile,
        })
    }
}

impl Management {
    fn open(workspace: &Path, local: bool) -> Result<Self, Failure> {
        if !local {
            return Err("Open Rexy locally to manage improvements".into());
        }
        let fixtures =
            trusted_path("REXY_IMPROVEMENT_SUITE", workspace).map_err(|error| error.to_string());
        let registry =
            trusted_path("REXY_GOAL_REGISTRY", workspace).map_err(|error| error.to_string());
        let evaluation = trusted_path("REXY_EVALUATION_CONFIG", workspace)
            .and_then(|path| path.map(Evaluation::open).transpose())
            .map_err(|error| error.to_string());
        Ok(Self {
            fixtures,
            registry,
            evaluation,
        })
    }
}

impl Settings {
    fn management(&self) -> Result<&Management, Failure> {
        self.management
            .as_ref()
            .map_err(|reason| reason.clone().into())
    }

    fn read_suite(&self) -> Result<(Suite, String), Failure> {
        let path = self.management()?.fixtures.as_ref().map_err(Clone::clone)?;
        let Some(path) = path else {
            return Suite::read(include_bytes!("improvements/default-suite.json"));
        };
        if path.canonicalize()?.starts_with(&self.workspace) {
            return Err("Keep evaluation fixtures outside the workspace".into());
        }
        Suite::read(&bounded_read(path, MAX_SUITE_BYTES)?)
    }

    fn verifier(&self, suite: &Suite) -> Result<(Option<PathBuf>, String), Failure> {
        let management = self.management()?;
        let file_checks = suite.cases.iter().any(|case| !case.expected.is_empty());
        if file_checks
            || management
                .fixtures
                .as_ref()
                .map_err(Clone::clone)?
                .is_some()
        {
            if let Some(registry) = management.registry.as_ref().map_err(Clone::clone)? {
                if registry.canonicalize()?.starts_with(&self.workspace) {
                    return Err("Keep the goal registry outside the workspace".into());
                }
                return Ok((
                    Some(registry.clone()),
                    crate::goals::contract_digest(registry)?,
                ));
            }
        }
        if file_checks {
            return Err("Configure the workspace file contract to evaluate file fixtures".into());
        }
        Ok((None, "workspace-command-replay/fixture-1".into()))
    }

    fn evaluation(&self) -> Result<Option<&Evaluation>, Failure> {
        Ok(self
            .management()?
            .evaluation
            .as_ref()
            .map_err(Clone::clone)?
            .as_ref())
    }

    fn configuration_digest(&self) -> Result<String, Failure> {
        if let Some(evaluation) = self.evaluation()? {
            if evaluation.path.canonicalize()?.starts_with(&self.workspace)
                || evaluation.digest != digest(&bounded_read(&evaluation.path, MAX_GUIDANCE_BYTES)?)
            {
                return Err("Reload Rexy after changing the evaluation configuration".into());
            }
            return Ok(evaluation.digest.clone());
        }
        self.conversation.runtime_fingerprint()
    }
}

pub(crate) struct Routes {
    connection: Connection,
    loaded: BTreeMap<String, Registry>,
    registered: BTreeSet<String>,
    library: SkillLibrary,
}

impl Routes {
    pub(crate) fn instruction(&self, session: &str) -> Result<(String, String), Failure> {
        let (digest, bundle) = session_bundle(&self.connection, session)?;
        Ok((digest, bundle.guidance.instructions))
    }

    pub(crate) fn configure(
        &mut self,
        session: &str,
        gateway: &mut harness_runtime::gateway::Gateway<'_>,
    ) -> Result<(), Failure> {
        let (digest, bundle) = session_bundle(&self.connection, session)?;
        if !self.loaded.contains_key(&digest) {
            self.loaded.insert(
                digest.clone(),
                Registry::from_sources(&bundle.guidance.skills)?,
            );
        }
        self.loaded
            .get(&digest)
            .ok_or("missing skill revision")?
            .register_new(gateway, &mut self.registered, &self.library)?;
        Ok(())
    }
}

fn session_bundle(connection: &Connection, session: &str) -> Result<(String, Bundle), Failure> {
    let revision: String = connection.query_row(
        "SELECT digest FROM session_revisions WHERE session=?1",
        [session],
        |row| row.get(0),
    )?;
    Ok((revision.clone(), load_bundle(connection, &revision)?))
}

fn epoch(connection: &Connection) -> rusqlite::Result<i64> {
    connection.query_row(
        "SELECT COALESCE(MAX(id),0) FROM revision_decisions",
        [],
        |row| row.get(0),
    )
}

fn active(connection: &Connection) -> rusqlite::Result<String> {
    connection.query_row(
        "SELECT current FROM active_revision WHERE slot=1",
        [],
        |row| row.get(0),
    )
}

fn store_bundle(connection: &Connection, guidance: &Guidance) -> Result<String, Failure> {
    let payload = serde_json::to_string(guidance)?;
    if payload.len() > MAX_GUIDANCE_BYTES || guidance.instructions.chars().any(|ch| ch == '\0') {
        return Err("Workspace guidance exceeds the supported text size".into());
    }
    Registry::from_sources(&guidance.skills)?;
    let id = digest(payload.as_bytes());
    connection.execute(
        "INSERT INTO bundles VALUES (?1,?2) ON CONFLICT DO NOTHING",
        params![id, payload],
    )?;
    Ok(id)
}

fn load_bundle(connection: &Connection, id: &str) -> Result<Bundle, Failure> {
    let payload: String = connection.query_row(
        "SELECT guidance FROM bundles WHERE digest=?1",
        [id],
        |row| row.get(0),
    )?;
    if digest(payload.as_bytes()) != id {
        return Err("Stored guidance digest does not match".into());
    }
    Ok(Bundle {
        guidance: serde_json::from_str(&payload)?,
    })
}

fn record_revision(
    connection: &Connection,
    kind: &str,
    old: &str,
    new: &str,
    trial: Option<i64>,
) -> Result<(), Failure> {
    let updated = connection.execute(
        "UPDATE active_revision SET current=?1, previous=?2 WHERE slot=1 AND current=?2",
        params![new, old],
    )?;
    if updated != 1 {
        return Err("The active revision changed".into());
    }
    connection.execute(
        "INSERT INTO revision_decisions(kind,previous,revision,trial,at_ms) VALUES (?1,?2,?3,?4,?5)",
        params![kind, old, new, trial, now_ms()],
    )?;
    Ok(())
}

fn connect(path: &Path) -> rusqlite::Result<Connection> {
    let connection = Connection::open(path)?;
    connection.busy_timeout(Duration::from_secs(2))?;
    connection.pragma_update(None, "journal_mode", "WAL")?;
    connection.pragma_update(None, "foreign_keys", "ON")?;
    Ok(connection)
}

fn bounded_read(path: &Path, limit: usize) -> Result<Vec<u8>, Failure> {
    let mut bytes = Vec::new();
    File::open(path)?
        .take((limit + 1) as u64)
        .read_to_end(&mut bytes)?;
    if bytes.len() > limit {
        return Err("Operator configuration exceeds the size limit".into());
    }
    Ok(bytes)
}

fn trusted_path(name: &str, workspace: &Path) -> Result<Option<PathBuf>, Failure> {
    let Some(path) = std::env::var_os(name).map(PathBuf::from) else {
        return Ok(None);
    };
    if !path.is_absolute() {
        return Err(format!("{name} must be an absolute path").into());
    }
    let path = path.canonicalize()?;
    if path.starts_with(workspace) {
        return Err(format!("Keep {name} outside the workspace").into());
    }
    Ok(Some(path))
}

pub(super) fn digest(bytes: &[u8]) -> String {
    format!("{:x}", Sha256::digest(bytes))
}
