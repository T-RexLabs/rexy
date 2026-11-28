use super::{Bundle, Case, Suite};
use crate::{
    config::ModelProfile,
    extensions::Registry,
    now_ms,
    workspace::{Apply, Image, Patch, Workspace},
    Failure,
};
use harness_runtime::{
    evaluation::{self, Observation as ResultSummary},
    gateway::{Capability, Gateway, Outcome as ToolResult, TurnContext, TurnTool},
    model::{self, Provider},
    worker::{ContextOptions, Limits, Outcome, RunOptions, Worker},
};
use harness_store::{Message, Store, Verdict};
use serde::Serialize;
use serde_json::{json, Value};
const SESSION: &str = "trial";

use std::{
    path::PathBuf,
    sync::{
        atomic::{AtomicBool, Ordering},
        Arc,
    },
    time::{Duration, Instant},
};

#[derive(Clone)]
pub(super) struct Driver {
    pub(super) profile: ModelProfile,
    pub(super) model: String,
    pub(super) registry: PathBuf,
    pub(super) contract: String,
}

#[derive(Serialize)]
pub(super) struct Report {
    pub(super) eligible: bool,
    cases: Vec<CaseResult>,
}

#[derive(Serialize)]
struct CaseResult {
    name: String,
    comparison: evaluation::MatchedTrial,
    baseline_tokens: u64,
    candidate_tokens: u64,
}

impl Driver {
    pub(super) fn compare(
        &self,
        suite: &Suite,
        baseline: &Bundle,
        candidate: &Bundle,
        stop: &AtomicBool,
    ) -> Result<Report, Failure> {
        let mut cases = Vec::new();
        let mut improved = false;
        let mut all_passed = true;
        for case in &suite.cases {
            let mut baseline_tokens = 0;
            let mut candidate_tokens = 0;
            let comparisons = evaluation::compare(
                std::slice::from_ref(case),
                |case| {
                    let (result, tokens) = self.run(case, baseline, suite.limits(), stop)?;
                    baseline_tokens = tokens;
                    Ok::<_, Failure>(result)
                },
                |case| {
                    let (result, tokens) = self.run(case, candidate, suite.limits(), stop)?;
                    candidate_tokens = tokens;
                    Ok::<_, Failure>(result)
                },
            )?;
            let comparison = comparisons
                .into_iter()
                .next()
                .ok_or("missing trial result")?;
            improved |= comparison.baseline.verdict == Verdict::Fail
                && comparison.candidate.verdict == Verdict::Pass;
            all_passed &= comparison.candidate.verdict == Verdict::Pass
                && comparison.baseline.verdict != Verdict::NeedsReview;
            cases.push(CaseResult {
                name: case.name.clone(),
                comparison,
                baseline_tokens,
                candidate_tokens,
            });
        }
        Ok(Report {
            eligible: all_passed && improved,
            cases,
        })
    }

    fn run(
        &self,
        case: &Case,
        bundle: &Bundle,
        limits: Limits,
        stop: &AtomicBool,
    ) -> Result<(ResultSummary, u64), Failure> {
        if stop.load(Ordering::Relaxed) {
            return Err("trial cancelled".into());
        }
        let profile = self
            .profile
            .with_instructions(bundle.guidance.instructions.clone());
        let provider = profile.connect(Some(&self.model))?;
        run_case(case, bundle, limits, provider, self, stop)
    }
}

fn run_case(
    case: &Case,
    bundle: &Bundle,
    limits: Limits,
    provider: Box<dyn Provider + Send>,
    driver: &Driver,
    stop: &AtomicBool,
) -> Result<(ResultSummary, u64), Failure> {
    let started = Instant::now();
    let time_limit = Duration::from_millis(u64::from(limits.duration_ms));
    let directory = tempfile::tempdir()?;
    let work = directory.path().join("workspace");
    std::fs::create_dir(&work)?;
    for (path, text) in &case.files {
        let file = work.join(path);
        std::fs::create_dir_all(file.parent().ok_or("invalid fixture path")?)?;
        std::fs::write(file, text)?;
    }
    let workspace = Arc::new(Workspace::open(&work)?);
    let database = directory.path().join("trial.sqlite");
    let mut store = Store::open(&database)?;
    let mut gateway = Gateway::new();
    let input_tools = Registry::from_sources(&bundle.guidance.skills)?;
    input_tools.register(&mut gateway)?;
    gateway.register_turn_tool(Edit {
        workspace: workspace.clone(),
        paths: case.expected.keys().cloned().collect(),
    })?;
    crate::workspace_tools::register(&mut gateway, &workspace)?;
    let mut pins = input_tools.pins();
    pins.extend(crate::workspace_tools::PINS);
    pins.push(EDIT);
    store.open_session(SESSION, crate::app::ACTOR)?;
    store.pin_session_tools(SESSION, crate::app::ACTOR, &pins)?;
    let now = now_ms();
    store.enqueue_owned(
        &Message {
            session: SESSION,
            actor: crate::app::ACTOR,
            id: "fixture",
            payload: case.prompt.as_bytes(),
        },
        now,
    )?;
    store.activate(SESSION, now)?;
    let mut metered = Metered {
        provider,
        calls: 0,
        tokens: 0,
    };
    let stopping = || stop.load(Ordering::Relaxed);
    let outcome = Worker::new(limits)?.run_next_routed(
        &mut store,
        |_, _| Ok(&mut metered),
        &mut gateway,
        &now_ms,
        RunOptions {
            finalizer: None,
            stopping: &stopping,
            on_draft: None,
        },
        ContextOptions {
            triage: None,
            memory: None,
        },
    )?;
    if stopping()
        || started.elapsed() >= time_limit
        || outcome != Outcome::Finished
        || metered.calls == 0
    {
        return Err(format!("Trial did not finish within its budget: {outcome:?}").into());
    }
    let mut verdict = Verdict::Pass;
    let mut checks = crate::goals::FixtureChecks::open(
        &driver.registry,
        &database,
        workspace,
        &driver.contract,
    )?;
    for (path, expected) in &case.expected {
        if stopping() || started.elapsed() >= time_limit {
            return Err("Trial stopped before grading completed".into());
        }
        let result = checks.verify(path, expected)?;
        verdict = match (verdict, result) {
            (Verdict::NeedsReview, _) | (_, Verdict::NeedsReview) => Verdict::NeedsReview,
            (Verdict::Fail, _) | (_, Verdict::Fail) => Verdict::Fail,
            _ => Verdict::Pass,
        };
    }
    if stopping() || started.elapsed() >= time_limit {
        return Err("Trial stopped before grading completed".into());
    }
    let tool_actions = store
        .events(SESSION, 0)?
        .iter()
        .filter(|event| event.kind == harness_store::EventKind::ToolIntent)
        .count();
    Ok((
        ResultSummary {
            verdict,
            completion_claimed: false,
            model_calls: metered.calls,
            tool_actions,
        },
        metered.tokens,
    ))
}

struct Metered {
    provider: Box<dyn Provider + Send>,
    calls: usize,
    tokens: u64,
}

impl Provider for Metered {
    fn selection(&self) -> model::Selection {
        self.provider.selection()
    }

    fn estimate_input_tokens(&self, request: &model::Request) -> Option<u32> {
        self.provider.estimate_input_tokens(request)
    }

    fn context_window(&self) -> Option<u32> {
        self.provider.context_window()
    }

    fn enforces_output_limit(&self) -> bool {
        self.provider.enforces_output_limit()
    }

    fn complete(
        &mut self,
        request: &model::Request,
        timeout: Duration,
    ) -> Result<model::Response, model::Error> {
        self.calls += 1;
        let result = self.provider.complete(request, timeout)?;
        self.tokens += u64::from(result.usage.input_tokens) + u64::from(result.usage.output_tokens);
        Ok(result)
    }
}

const EDIT: Capability<'static> = Capability {
    name: "workspace.edit",
    version: "1",
};

struct Edit {
    workspace: Arc<Workspace>,
    paths: Vec<String>,
}

impl Edit {
    fn patch(&self, args: &Value) -> Option<(String, String)> {
        let path = args.get("path")?.as_str()?;
        let content = args.get("content")?.as_str()?;
        (self.paths.iter().any(|allowed| allowed == path) && crate::workspace::valid_text(content))
            .then(|| (path.to_owned(), content.to_owned()))
    }
}

impl TurnTool for Edit {
    fn capability(&self) -> Capability<'_> {
        EDIT
    }

    fn description(&self) -> &'static str {
        "Replace a declared file in the isolated test workspace."
    }

    fn argument_schema(&self) -> Value {
        json!({
            "type": "object", "additionalProperties": false,
            "properties": { "path": { "type": "string", "enum": self.paths }, "content": { "type": "string" } },
            "required": ["path", "content"]
        })
    }

    fn validate(&self, args: &Value) -> Result<(), &'static str> {
        self.patch(args).map(|_| ()).ok_or("fixture_edit_denied")
    }

    fn execute(&mut self, context: &TurnContext<'_>, args: &Value) -> ToolResult {
        let Some((path, text)) = self.patch(args) else {
            return ToolResult::Failed("fixture_edit_denied");
        };
        let Ok(before) = self.workspace.image(&path) else {
            return ToolResult::Failed("fixture_preimage_unavailable");
        };
        let change = Patch {
            path,
            before,
            after: Some(Image {
                text,
                executable: false,
            }),
        };
        let ticket = crate::improvements::digest(context.action_id.as_bytes());
        if matches!(self.workspace.apply(&change, &ticket), Ok(Apply::Applied)) {
            ToolResult::Succeeded(json!({"saved": true}))
        } else {
            ToolResult::Failed("fixture_edit_failed")
        }
    }

    fn reconcile(&mut self, _: &TurnContext<'_>) -> Option<ToolResult> {
        None
    }
}
