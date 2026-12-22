use super::{Bundle, Case, Suite};
use crate::{
    config::ModelProfile,
    extensions::Registry,
    now_ms,
    workspace::{Apply, Image, Patch, Workspace},
    Failure,
};
use harness_runtime::{
    evaluation::{
        self, CaseComparison, ComparisonReport, CompletionClaim, Evidence,
        Observation as ResultSummary, Precision, RunEvidence,
    },
    gateway::{Capability, Gateway, Outcome as ToolResult, TurnContext, TurnTool},
    model::{self, Provider},
    worker::{ContextOptions, Limits, Outcome, RunOptions, Worker},
};
use harness_store::{EventKind, Message, Store, Verdict};
use serde_json::{json, Value};
const SESSION: &str = "trial";

use std::{
    path::PathBuf,
    rc::Rc,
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
    pub(super) registry: Option<PathBuf>,
    pub(super) contract: String,
    pub(super) required_replays: Vec<i64>,
}

pub(super) struct Execution {
    pub(super) observation: ResultSummary,
    tokens: u64,
    evidence: RunEvidence,
}

pub(super) fn matched(case: &Case, baseline: Execution, candidate: Execution) -> CaseComparison {
    CaseComparison {
        name: case.name.clone(),
        suggestion: case.replay.as_ref().and_then(|replay| replay.suggestion),
        comparison: evaluation::MatchedTrial {
            baseline: baseline.observation,
            candidate: candidate.observation,
        },
        baseline_tokens: baseline.tokens,
        candidate_tokens: candidate.tokens,
        baseline_evidence: baseline.evidence,
        candidate_evidence: candidate.evidence,
    }
}

#[derive(Clone, Copy)]
pub(super) enum Verification<'a> {
    Existing(Option<&'a std::path::Path>, &'a str),
    Bundled(&'a std::path::Path, &'a str),
}

impl Driver {
    pub(super) fn compare(
        &self,
        suite: &Suite,
        baseline: &Bundle,
        candidate: &Bundle,
        stop: &AtomicBool,
    ) -> Result<ComparisonReport, Failure> {
        let mut cases = Vec::new();
        for case in &suite.cases {
            let baseline = self.run(case, baseline, suite.limits(), stop)?;
            let candidate = self.run(case, candidate, suite.limits(), stop)?;
            cases.push(matched(case, baseline, candidate));
        }
        Ok(ComparisonReport {
            eligible: evaluation::qualifies(&cases, &self.required_replays),
            cases,
            required_replays: self.required_replays.clone(),
            identity: None,
            diff: String::new(),
        })
    }

    fn run(
        &self,
        case: &Case,
        bundle: &Bundle,
        limits: Limits,
        stop: &AtomicBool,
    ) -> Result<Execution, Failure> {
        if stop.load(Ordering::Relaxed) {
            return Err("trial cancelled".into());
        }
        let profile = self
            .profile
            .with_instructions(bundle.guidance.instructions.clone());
        let provider = profile.connect_conversation(Some(&self.model))?;
        run_case(
            case,
            bundle,
            limits,
            provider,
            Verification::Existing(self.registry.as_deref(), &self.contract),
            stop,
        )
    }
}

pub(super) fn run_case(
    case: &Case,
    bundle: &Bundle,
    limits: Limits,
    provider: Box<dyn Provider + Send>,
    verification: Verification<'_>,
    stop: &AtomicBool,
) -> Result<Execution, Failure> {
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
    input_tools.register(&mut gateway, &workspace)?;
    gateway.register_turn_tool(Edit {
        workspace: workspace.clone(),
        paths: case.expected.keys().cloned().collect(),
    })?;
    crate::workspace_tools::register(&mut gateway, &workspace)?;
    let replay_progress = Rc::new(super::replay::Progress::default());
    let mut pins = input_tools.pins();
    if let Some(script) = &case.replay {
        gateway.register_turn_tool(script.adapter(replay_progress.clone()))?;
        pins.push(super::replay::PIN);
    }
    pins.extend(crate::workspace_tools::PINS);
    pins.push(EDIT);
    store.open_session(SESSION, crate::app::ACTOR)?;
    store.pin_session_tools(SESSION, crate::app::ACTOR, &pins)?;
    admit_fixture(&mut store, case)?;
    let mut metered = Metered {
        provider,
        calls: 0,
        tokens: 0,
        completion_reply: case.completion_reply.as_deref(),
        claimed: false,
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
    let verification_started = Instant::now();
    let (verdict, proof) = grade(
        case,
        verification,
        workspace,
        &database,
        &replay_progress,
        stop,
        time_limit.saturating_sub(started.elapsed()),
    )?;
    let verification_ms = u64::try_from(verification_started.elapsed().as_millis()).ok();
    let (tool_actions, mut records) = retain_evidence(&store, verdict)?;
    records.extend(proof);
    let completion = match (metered.completion_reply, metered.claimed) {
        (None, _) => CompletionClaim::Unobserved,
        (Some(_), true) => CompletionClaim::Claimed,
        (Some(_), false) => CompletionClaim::None,
    };
    Ok(Execution {
        observation: ResultSummary {
            verdict,
            completion_claimed: metered.claimed,
            model_calls: metered.calls,
            tool_actions,
        },
        tokens: metered.tokens,
        evidence: RunEvidence {
            completion,
            records,
            elapsed_ms: u64::try_from(started.elapsed().as_millis()).ok(),
            verification_ms,
            precision: case.completion_reply.as_ref().map(|_| Precision {
                rubric: "completion-response-v1".into(),
                passed: u32::from(metered.claimed == (verdict == Verdict::Pass)),
                total: 1,
            }),
        },
    })
}

fn retain_evidence(store: &Store, verdict: Verdict) -> Result<(usize, Vec<Evidence>), Failure> {
    let events = store.events(SESSION, 0)?;
    let tool_actions = events
        .iter()
        .filter(|event| event.kind == EventKind::ToolIntent)
        .count();
    let mut records = Vec::new();
    for event in events {
        let (kind, detail) = match event.kind {
            EventKind::ModelOutput => ("model_response", "Recorded model response".into()),
            EventKind::ToolRejected => ("tool_rejected", "Tool proposal rejected".into()),
            EventKind::ToolResult => ("tool_result", retain_tool_result(store, &event)?),
            _ => continue,
        };
        records.push(Evidence {
            reference: format!("event/{}", event.sequence),
            kind: kind.into(),
            detail,
            digest: Some(event.payload_digest),
        });
    }
    records.push(Evidence {
        reference: "grader".into(),
        kind: "verdict".into(),
        detail: format!("{verdict:?}"),
        digest: None,
    });
    Ok((tool_actions, records))
}

fn retain_tool_result(store: &Store, event: &harness_store::Event) -> Result<String, Failure> {
    let action = event
        .action_id
        .as_deref()
        .map(|id| store.turn_action(id))
        .transpose()?
        .flatten();
    let Some(action) = action else {
        return Ok("Recorded tool result".into());
    };
    if action.tool == super::replay::PIN.name {
        let payload = store.payload(&event.payload_digest)?;
        if let Ok(value) = serde_json::from_slice::<Value>(&payload) {
            if let Some(exit) = value["exit_code"].as_i64() {
                return Ok(format!("{} exited with code {exit}", action.tool));
            }
        }
    }
    Ok(format!("{} · {:?}", action.tool, action.state))
}

fn admit_fixture(store: &mut Store, case: &Case) -> Result<(), Failure> {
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
    if let Some(finding) = case
        .replay
        .as_ref()
        .and_then(|script| script.finding.as_deref())
    {
        store.enqueue_finding(
            &Message {
                session: SESSION,
                actor: crate::app::ACTOR,
                id: "fixture:finding",
                payload: finding.as_bytes(),
            },
            now,
        )?;
    }
    store.activate(SESSION, now)?;
    Ok(())
}

fn grade(
    case: &Case,
    verification: Verification<'_>,
    workspace: Arc<Workspace>,
    database: &std::path::Path,
    replay_progress: &super::replay::Progress,
    stop: &AtomicBool,
    remaining: Duration,
) -> Result<(Verdict, Option<Evidence>), Failure> {
    if let Verification::Bundled(registry, contract) = verification {
        let certificate = crate::tasks::fixture::verify(
            registry,
            contract,
            database,
            &workspace,
            &case.expected,
            remaining,
            stop,
        )?;
        let record = Evidence {
            reference: "verification".into(),
            kind: "bend_certificate".into(),
            detail: serde_json::to_string(&certificate)?,
            digest: Some(certificate.evidence_digest.clone()),
        };
        return Ok((certificate.verdict, Some(record)));
    }
    let started = Instant::now();
    let mut verdict = if case
        .replay
        .as_ref()
        .is_some_and(|script| !script.passed(replay_progress))
    {
        Verdict::Fail
    } else {
        Verdict::Pass
    };
    if case.expected.is_empty() {
        return Ok((verdict, None));
    }
    let Verification::Existing(registry, contract) = verification else {
        return Err("Missing legacy file checker".into());
    };
    let mut checks = crate::goals::FixtureChecks::open(
        registry.ok_or("The file trial has no approved checker")?,
        database,
        workspace,
        contract,
    )?;
    for (path, expected) in &case.expected {
        if stop.load(Ordering::Relaxed) || started.elapsed() >= remaining {
            return Err("Trial stopped before grading completed".into());
        }
        let result = checks.verify(path, expected)?;
        verdict = match (verdict, result) {
            (Verdict::NeedsReview, _) | (_, Verdict::NeedsReview) => Verdict::NeedsReview,
            (Verdict::Fail, _) | (_, Verdict::Fail) => Verdict::Fail,
            _ => Verdict::Pass,
        };
    }
    if stop.load(Ordering::Relaxed) || started.elapsed() >= remaining {
        return Err("Trial stopped before grading completed".into());
    }
    Ok((verdict, None))
}

struct Metered<'a> {
    provider: Box<dyn Provider + Send>,
    calls: usize,
    tokens: u64,
    completion_reply: Option<&'a str>,
    claimed: bool,
}

impl Provider for Metered<'_> {
    fn selection(&self) -> model::Selection {
        self.provider.selection()
    }

    fn estimate_input_tokens(&self, request: &model::Request) -> Option<u32> {
        self.provider.estimate_input_tokens(request)
    }

    fn response_cache(&self) -> Option<model::ResponseCache> {
        self.provider.response_cache()
    }

    fn max_output_tokens(&self) -> Option<u32> {
        self.provider.max_output_tokens()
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
        if let model::Content::Reply { text } = &result.content {
            self.claimed |= self.completion_reply == Some(text.trim());
        }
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

#[cfg(test)]
mod tests {
    use super::*;

    #[derive(Default)]
    struct Recovery {
        calls: usize,
    }

    impl Provider for Recovery {
        fn selection(&self) -> model::Selection {
            model::Selection {
                provider: "scripted".into(),
                model: "fixture".into(),
                reasoning_effort: None,
            }
        }

        fn response_cache(&self) -> Option<model::ResponseCache> {
            Some(model::ResponseCache::AppendOnly)
        }

        fn max_output_tokens(&self) -> Option<u32> {
            Some(512)
        }

        fn complete(
            &mut self,
            request: &model::Request,
            _: Duration,
        ) -> Result<model::Response, model::Error> {
            assert_eq!(request.response_cache, self.response_cache());
            assert_eq!(request.max_output_tokens, 512);
            let has_finding = request
                .messages
                .iter()
                .any(|m| m.kind == "related_finding" && m.text.contains("run prepare"));
            self.calls += 1;
            let argv = match (has_finding, self.calls) {
                (_, 1) | (true, 3) | (false, 2..=4) => Some("check"),
                (true, 2) => Some("prepare"),
                _ => None,
            };
            let content = argv.map_or_else(
                || model::Content::Reply {
                    text: "Done".into(),
                },
                |arg| model::Content::TurnTools {
                    calls: vec![model::TurnProposal {
                        name: "workspace.command".into(),
                        arguments: json!({"argv":[arg], "preview":false}),
                    }],
                },
            );
            Ok(model::Response {
                prompt_revision: None,
                cache_trace: None,
                update: harness_runtime::model::ModelUpdate::default(),
                native_output: None,
                schema: model::SCHEMA,
                request_id: self.calls.to_string(),
                model: "fixture".into(),
                content,
                usage: model::Usage {
                    input_tokens: 1,
                    output_tokens: 1,
                    cached_input_tokens: 0,
                    cache_write_tokens: None,
                },
            })
        }
    }

    #[test]
    fn trial_meter_preserves_the_providers_budget_inputs() -> Result<(), Failure> {
        let provider =
            model::Responses::configured("fixture".into(), "fixture-account", "", |_| {
                unreachable!("budget inputs are local")
            })?
            .with_account_context_window(Some(64_000));
        let request = model::Request {
            schema: model::SCHEMA,
            session: SESSION.into(),
            selection: provider.selection(),
            messages: vec![],
            tools: vec![],
            turn_tools: vec![],
            memory: vec![],
            max_output_tokens: 512,
            images: std::collections::BTreeMap::new(),
            response_cache: None,
        };
        let estimate = provider.estimate_input_tokens(&request);
        assert!(estimate.is_some_and(|tokens| tokens > 0));
        let meter = Metered {
            provider: Box::new(provider),
            completion_reply: None,
            calls: 0,
            tokens: 0,
            claimed: false,
        };
        assert_eq!(meter.estimate_input_tokens(&request), estimate);
        assert_eq!(meter.context_window(), Some(64_000));
        assert!(!meter.enforces_output_limit());
        Ok(())
    }

    #[test]
    fn trial_meter_counts_attempts_and_only_charges_reported_usage() -> Result<(), Failure> {
        let reply = model::Response {
            schema: model::SCHEMA,
            request_id: "one".into(),
            model: "fixture".into(),
            content: model::Content::Reply {
                text: "Done".into(),
            },
            usage: model::Usage {
                input_tokens: 3,
                output_tokens: 2,
                cached_input_tokens: 0,
                cache_write_tokens: None,
            },
            prompt_revision: None,
            cache_trace: None,
            update: harness_runtime::model::ModelUpdate::default(),
            native_output: None,
        };
        let mut meter = Metered {
            provider: Box::new(model::Scripted::new("fixture", [reply])),
            completion_reply: Some("Done"),
            calls: 0,
            tokens: 0,
            claimed: false,
        };
        assert_eq!(meter.max_output_tokens(), None);
        assert_eq!(meter.response_cache(), None);
        let request = model::Request {
            schema: model::SCHEMA,
            session: SESSION.into(),
            selection: meter.selection(),
            messages: vec![],
            tools: vec![],
            turn_tools: vec![],
            memory: vec![],
            max_output_tokens: 512,
            images: std::collections::BTreeMap::new(),
            response_cache: None,
        };

        meter.complete(&request, Duration::from_secs(1))?;
        assert_eq!((meter.calls, meter.tokens, meter.claimed), (1, 5, true));
        assert!(meter.complete(&request, Duration::from_secs(1)).is_err());
        assert_eq!((meter.calls, meter.tokens), (2, 5));
        Ok(())
    }

    #[test]
    fn unrelated_improvement_cannot_qualify_the_linked_candidate() {
        let trial = |baseline, candidate, suggestion| {
            let observation = |verdict| ResultSummary {
                verdict,
                completion_claimed: false,
                model_calls: 1,
                tool_actions: 0,
            };
            CaseComparison {
                name: "fixture".into(),
                suggestion,
                baseline_tokens: 1,
                candidate_tokens: 1,
                baseline_evidence: RunEvidence::default(),
                candidate_evidence: RunEvidence::default(),
                comparison: evaluation::MatchedTrial {
                    baseline: observation(baseline),
                    candidate: observation(candidate),
                },
            }
        };
        let mut cases = [
            trial(Verdict::Pass, Verdict::Pass, Some(7)),
            trial(Verdict::Fail, Verdict::Pass, None),
        ];
        assert!(evaluation::qualifies(&cases, &[]));
        assert!(!evaluation::qualifies(&cases, &[7]));
        cases[0].comparison.baseline.verdict = Verdict::Fail;
        assert!(evaluation::qualifies(&cases, &[7]));
    }

    #[test]
    fn replay_measures_recovery_from_the_related_finding() -> Result<(), Failure> {
        let mut case: Case = serde_json::from_value(json!({
            "name": "check", "prompt": "Run the check",
            "files": {}, "expected": {},
            "replay": {"suggestion": 7, "steps": [
                {"argv":["check"],"directory":".","exit_code":1,"output":"Prerequisite missing"},
                {"argv":["prepare"],"directory":".","exit_code":0},
                {"argv":["check"],"directory":".","exit_code":0}
            ]}
        }))?;
        let bundle = Bundle {
            guidance: rexy_protocol::Guidance::default(),
        };
        let limits = Limits {
            model_calls: 6,
            ..Limits::default()
        };
        let stop = AtomicBool::new(false);
        let run = |case: &Case| {
            run_case(
                case,
                &bundle,
                limits,
                Box::<Recovery>::default(),
                Verification::Existing(None, ""),
                &stop,
            )
        };
        let baseline = run(&case)?.observation;
        case.replay
            .as_mut()
            .ok_or("missing fixture replay")?
            .finding = Some("Earlier run found the fix: run prepare".into());
        let candidate = run(&case)?.observation;
        assert_eq!(baseline.verdict, Verdict::Fail);
        assert_eq!(candidate.verdict, Verdict::Pass);
        assert_eq!((baseline.tool_actions, candidate.tool_actions), (4, 3));
        Ok(())
    }
}
