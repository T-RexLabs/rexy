//! Durable file checks run apart from conversational model work.

use crate::{
    app::{rpc_error, store_error, ACTOR},
    now_ms,
    workspace::Workspace,
    Failure,
};
use harness_runtime::{verification::ContractFinalizer, worker::Finalizer};
use harness_store::{
    verification::{Collector, CollectorId, Observation, Registry, Subject},
    RunOutcome, Store, Submission,
};
use rexy_protocol::{FileExpectation, FileGoal, GoalCall, GoalReply, RemoteError};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::{
    path::Path,
    sync::{
        atomic::{AtomicBool, Ordering},
        Arc,
    },
    thread::{self, JoinHandle},
    time::Duration,
};

const CONTRACT: &str = "workspace.file";
const COLLECTOR: &str = "workspace-file";
const SCHEMA: &str = "workspace-file-v1";
const CHECKER_TIME: Duration = Duration::from_secs(3);

#[derive(Serialize, Deserialize)]
struct Target {
    path: String,
    expected: String,
}

struct FileCollector(Arc<Workspace>);

impl FileCollector {
    fn observe_target(&self, subject: &Subject<'_>) -> Result<(Target, String), &'static str> {
        let target: Target =
            serde_json::from_slice(subject.request_payload).map_err(|_| "invalid_file_goal")?;
        let digest = self
            .0
            .file_digest(&target.path)
            .map_err(crate::workspace::Error::code)?;
        Ok((target, digest))
    }
}

impl Collector for FileCollector {
    fn identity(&self) -> CollectorId {
        CollectorId {
            id: COLLECTOR.into(),
            version: "1".into(),
        }
    }

    fn observe(&mut self, subject: &Subject<'_>) -> Result<Observation, &'static str> {
        let (target, observed) = self.observe_target(subject)?;
        Ok(Observation {
            evidence_schema: SCHEMA.into(),
            source_revision: observed.clone(),
            observations: serde_json::Map::from_iter([
                ("expected".into(), target.expected.into()),
                ("observed".into(), observed.into()),
            ]),
        })
    }

    fn current_revision(&mut self, subject: &Subject<'_>) -> Result<String, &'static str> {
        self.observe_target(subject).map(|(_, digest)| digest)
    }
}

pub(crate) struct Goals {
    store: Store,
    registry: Arc<Registry>,
    stop: Arc<AtomicBool>,
    worker: Option<JoinHandle<()>>,
}

impl Goals {
    pub(crate) fn start(
        registry_path: &Path,
        database: &Path,
        workspace: Arc<Workspace>,
    ) -> Result<Self, Failure> {
        if !cfg!(any(target_os = "linux", target_os = "macos")) {
            return Err("The Bend checker is unavailable on this platform".into());
        }
        let registry = Arc::new(Registry::open(registry_path)?);
        let database = database.with_extension("goals.sqlite3");
        let store = Store::open(&database)?;
        let mut runner = Store::open(database)?;
        let stop = Arc::new(AtomicBool::new(false));
        let stopping = stop.clone();
        let approved = registry.clone();
        let worker = thread::Builder::new()
            .name("rexy-file-goals".into())
            .spawn(move || {
                let mut finalizer = ContractFinalizer::new(&approved, CHECKER_TIME);
                if let Err(error) = finalizer.register(FileCollector(workspace)) {
                    eprintln!("File checks could not start: {error}");
                    return;
                }
                while !stopping.load(Ordering::Relaxed) {
                    match run_check(&mut runner, &mut finalizer) {
                        Ok(true) => {}
                        Ok(false) => thread::park_timeout(Duration::from_millis(125)),
                        Err(error) => {
                            eprintln!("File check stopped: {error}");
                            thread::park_timeout(Duration::from_secs(1));
                        }
                    }
                }
            })?;
        Ok(Self {
            registry,
            store,
            stop,
            worker: Some(worker),
        })
    }

    pub(crate) fn call(&mut self, session: &str, call: GoalCall) -> Result<GoalReply, RemoteError> {
        match call {
            GoalCall::Capabilities => Ok(GoalReply::Capabilities {
                unavailable: approved_file_contract(&self.registry)
                    .err()
                    .map(str::to_owned),
            }),
            GoalCall::List => {
                let mut goals = Vec::new();
                for id in self
                    .store
                    .session_goals(session)
                    .map_err(|error| store_error(&error))?
                    .into_iter()
                    .rev()
                    .take(32)
                {
                    goals.push(self.summary(session, id)?);
                }
                Ok(GoalReply::List { goals })
            }
            GoalCall::Status { id } => Ok(GoalReply::Status {
                goal: self.summary(session, id)?,
            }),
            GoalCall::Check { key, file } => self.submit(session, &key, file),
        }
    }

    fn submit(
        &mut self,
        session: &str,
        key: &str,
        file: FileExpectation,
    ) -> Result<GoalReply, RemoteError> {
        if key.len() > 128
            || !crate::workspace::valid_path(&file.path)
            || file.expected.len() > 65536
        {
            return Err(rpc_error(
                -32602,
                "Choose a workspace file and provide up to 64 KiB of expected text",
            ));
        }
        let (pin, contract) =
            approved_file_contract(&self.registry).map_err(|reason| rpc_error(-32002, reason))?;
        let payload = serde_json::to_vec(&Target {
            path: file.path,
            expected: format!("{:x}", Sha256::digest(file.expected.as_bytes())),
        })
        .map_err(|_| rpc_error(-32603, "Could not encode file check"))?;
        let request = Submission {
            actor: ACTOR,
            session,
            source: "rexy",
            idempotency_key: key,
            kind: contract.goal_kind.clone(),
            contract: pin,
            payload: &payload,
        };
        let now = now_ms();
        let admitted = self
            .store
            .submit(&request, now)
            .map_err(|error| store_error(&error))?;
        self.store
            .activate(session, now)
            .map_err(|error| store_error(&error))?;
        if let Some(worker) = &self.worker {
            worker.thread().unpark();
        }
        Ok(GoalReply::Status {
            goal: self.summary(session, admitted.goal_id)?,
        })
    }

    fn summary(&self, session: &str, id: i64) -> Result<FileGoal, RemoteError> {
        let goal = self
            .store
            .goal(id)
            .map_err(|error| store_error(&error))?
            .filter(|goal| goal.session == session && goal.owner == ACTOR)
            .ok_or_else(|| rpc_error(-32002, "File check is unavailable"))?;
        let request = self
            .store
            .goal_request(id)
            .map_err(|error| store_error(&error))?;
        let target: Target = serde_json::from_slice(&request)
            .map_err(|_| rpc_error(-32603, "Invalid saved file check"))?;
        let certificate = self
            .store
            .verification(id)
            .map_err(|_| rpc_error(-32603, "Could not read the file check certificate"))?;
        let contract = self.registry.contract_for_pin(harness_store::ContractPin {
            id: CONTRACT,
            digest: &goal.contract_digest,
        });
        Ok(FileGoal {
            id,
            path: target.path,
            status: serde_json::to_value(goal.status)
                .ok()
                .and_then(|value| value.as_str().map(str::to_owned))
                .unwrap_or_default(),
            revision: contract.map(|contract| contract.revision.clone()),
            contract_digest: goal.contract_digest,
            verifier_digest: certificate
                .as_ref()
                .and_then(|cert| cert.verifier_digest.clone()),
            observation_digest: certificate
                .as_ref()
                .map(|cert| cert.evidence_digest.clone()),
            verdict: certificate.as_ref().map(|cert| {
                match cert.verdict {
                    harness_store::Verdict::Pass => "pass",
                    harness_store::Verdict::Fail => "fail",
                    harness_store::Verdict::NeedsReview => "needs_review",
                }
                .to_owned()
            }),
            diagnostic: certificate.and_then(|cert| cert.diagnostic),
        })
    }
}

impl Drop for Goals {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Relaxed);
        if let Some(worker) = self.worker.take() {
            worker.thread().unpark();
            let _ = worker.join();
        }
    }
}

fn approved_file_contract(
    registry: &Registry,
) -> Result<
    (
        harness_store::ContractPin<'_>,
        &harness_store::verification::Contract,
    ),
    &'static str,
> {
    let (pin, contract) = registry.checked_contract(CONTRACT, None)?;
    if contract.goal_kind.as_str() != CONTRACT
        || contract.collector.id != COLLECTOR
        || contract.collector.version != "1"
        || contract.evidence_schema != SCHEMA
    {
        return Err("Invalid workspace file contract");
    }
    Ok((pin, contract))
}

fn run_check(store: &mut Store, finalizer: &mut ContractFinalizer<'_>) -> Result<bool, Failure> {
    let now = now_ms();
    store.reconcile(now)?;
    let Some(lease) = store.claim_next(now, 15_000)? else {
        return Ok(false);
    };
    store.import_inbox(&lease, now)?;
    if finalizer.finish(store, &lease, &now_ms, now + 10_000)? {
        store.finish_run(&lease, RunOutcome::Succeeded, now_ms())?;
    } else {
        store.defer_worker(&lease, "verification_time_limit", now_ms())?;
    }
    Ok(true)
}

pub(crate) fn open(
    workspace_root: &Path,
    database: &Path,
    workspace: &Arc<Workspace>,
) -> Result<Goals, String> {
    let path = std::env::var_os("REXY_GOAL_REGISTRY")
        .ok_or_else(|| "Set REXY_GOAL_REGISTRY to enable workspace file checks".to_owned())?;
    let path = Path::new(&path);
    if !path.is_absolute() {
        return Err("REXY_GOAL_REGISTRY must be an absolute path".into());
    }
    let path = path
        .canonicalize()
        .map_err(|error| format!("Could not open goal registry: {error}"))?;
    if path.starts_with(workspace_root) {
        return Err("Keep the goal registry outside the workspace".into());
    }
    Goals::start(&path, database, workspace.clone()).map_err(|error| error.to_string())
}

pub(crate) fn contract_digest(path: &Path) -> Result<String, Failure> {
    let registry = Registry::open(path)?;
    let (pin, _) = approved_file_contract(&registry)?;
    Ok(pin.digest.to_owned())
}

pub(crate) struct FixtureChecks {
    store: Store,
    registry: Registry,
    workspace: Arc<Workspace>,
}

impl FixtureChecks {
    pub(crate) fn open(
        registry: &Path,
        database: &Path,
        workspace: Arc<Workspace>,
        contract: &str,
    ) -> Result<Self, Failure> {
        let registry = Registry::open(registry)?;
        if approved_file_contract(&registry)?.0.digest != contract {
            return Err("The file contract changed during the trial".into());
        }
        Ok(Self {
            store: Store::open(database.with_extension("checks.sqlite"))?,
            registry,
            workspace,
        })
    }

    pub(crate) fn verify(
        &mut self,
        path: &str,
        expected: &str,
    ) -> Result<harness_store::Verdict, Failure> {
        let (pin, contract) = approved_file_contract(&self.registry)?;
        let payload = serde_json::to_vec(&Target {
            path: path.to_owned(),
            expected: format!("{:x}", Sha256::digest(expected.as_bytes())),
        })?;
        let request = Submission {
            actor: ACTOR,
            session: "fixture-checks",
            source: "rexy-trial",
            idempotency_key: path,
            kind: contract.goal_kind.clone(),
            contract: pin,
            payload: &payload,
        };
        let now = now_ms();
        let admitted = self.store.submit(&request, now)?;
        self.store.activate(request.session, now)?;
        let mut finalizer = ContractFinalizer::new(&self.registry, CHECKER_TIME);
        finalizer.register(FileCollector(self.workspace.clone()))?;
        run_check(&mut self.store, &mut finalizer)?;
        Ok(self
            .store
            .verification(admitted.goal_id)?
            .ok_or("Missing trial file check result")?
            .verdict)
    }
}
