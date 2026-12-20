//! Paid regression for recovery of an unfinished development request.
use super::{Backend, Failure, ModelSettings};
use crate::{workspace::Workspace, workspace_tools};
use harness_runtime::{
    gateway::{Capability, Gateway, Outcome as ToolOutcome, TurnContext, TurnTool},
    model::{self, Provider, Request, Response, Scripted},
    worker::{session_roadmap, Limits, Outcome, Worker},
};
use harness_store::{Message, Store};
use serde_json::{json, Value};
use std::{fs, path::PathBuf, time::Duration};

const SESSION: &str = "recover";
const MODEL: &str = "gpt-6.2-sol";
const EDIT: Capability<'static> = Capability {
    name: "workspace.edit",
    version: "1",
};

struct Edit(PathBuf);

impl TurnTool for Edit {
    fn capability(&self) -> Capability<'_> {
        EDIT
    }

    fn description(&self) -> &'static str {
        "Write the entire contents of a fixture file."
    }

    fn argument_schema(&self) -> Value {
        json!({"type":"object", "additionalProperties":false,
            "properties":{"path":{"type":"string","enum":["first.txt","second.txt"]},
            "content":{"type":"string"}}, "required":["path","content"]})
    }

    fn validate(&self, _: &Value) -> Result<(), &'static str> {
        Ok(())
    }

    fn execute(&mut self, _: &TurnContext<'_>, args: &Value) -> ToolOutcome {
        let (Some(path @ ("first.txt" | "second.txt")), Some(text)) =
            (args["path"].as_str(), args["content"].as_str())
        else {
            return ToolOutcome::Failed("invalid_fixture_edit");
        };
        if fs::write(self.0.join(path), text).is_err() {
            return ToolOutcome::Failed("fixture_write_failed");
        }
        ToolOutcome::Succeeded(json!({"state":"applied","path":path,"content":text}))
    }
}

struct Budget {
    provider: Box<dyn Provider + Send>,
    calls: u32,
}

impl Provider for Budget {
    fn selection(&self) -> model::Selection {
        self.provider.selection()
    }

    fn response_cache(&self) -> Option<model::ResponseCache> {
        self.provider.response_cache()
    }

    fn complete(&mut self, request: &Request, timeout: Duration) -> Result<Response, model::Error> {
        if self.calls == 0 {
            check_recovery(request, false);
        }
        if self.calls >= 12 {
            return Err(model::Error::new("trial_call_limit"));
        }
        self.calls += 1;
        let result = self.provider.complete(request, timeout)?;
        eprintln!("call {}: {:?}", self.calls, result.usage);
        Ok(result)
    }
}

fn suspend(store: &mut Store, gateway: &mut Gateway<'_>, worker: &Worker) -> Result<(), Failure> {
    store.open_session(SESSION, "owner")?;
    store.pin_session_tools(SESSION, "owner", &[EDIT, workspace_tools::PINS[1]])?;
    let request = Message {
        session: SESSION,
        actor: "owner",
        id: "one",
        payload: b"Write first.txt with exactly alpha and second.txt with the exact contents of spec.txt. \
            No newlines. Use the edit results to check both files. Finish both before replying.",
    };
    store.enqueue_owned(&request, crate::now_ms())?;
    store.activate(SESSION, crate::now_ms())?;
    let first: model::Content = serde_json::from_value(json!({
        "finish": "work",
        "progress": {
            "objective": "Write both files",
            "findings": [],
            "next_step": "Read spec.txt for the second file",
            "intent": {
                "profile": "feature",
                "steps": ["Write the files", "Check both saved contents"],
                "acceptance": ["first.txt contains exactly alpha", "second.txt matches spec.txt"]
            }
        },
        "calls": [{"name": "workspace.edit", "arguments": {"path": "first.txt", "content": "alpha"}}]
    }))?;
    let mut partial = serde_json::to_value(&first)?;
    partial["progress"]["focus"] = json!({"task":1,"question":"What does spec.txt contain?"});
    let read = json!([{"name":"workspace.read","arguments":{"path":"spec.txt"}}]);
    partial["calls"] = read.clone();
    // The first applied edit in this fresh history has sequence six.
    partial["progress"]["intent"]["review"] = json!({"coverage":[
        {"requirement":0,"status":"done","checked":true,"note":"Saved alpha","evidence":[6]},
        {"requirement":1,"status":"pending","checked":false,"note":"Still need second.txt","evidence":[]}
    ]});
    // The source is result #10.
    let decision = serde_json::from_value(json!({
        "finish":"work", "calls":[],
        "progress":{"objective":"Write both files","next_step":"Write second.txt from the saved specification",
            "focus":{"task":1,"decision":"Use the literal value from the saved source."},
            "findings":[{"sequence":10,"note":"The source contains beta with no newline."}]}
    }))?;
    let repeat = serde_json::from_value(json!({"finish":"turn_tools","calls":read}))?;
    let responses = [first, serde_json::from_value(partial)?, decision]
        .into_iter()
        .chain(std::iter::repeat_n(repeat, 23))
        .enumerate()
        .map(|(i, content)| {
            Response::new(format!("seed-{i}"), MODEL, content, model::Usage::new(1, 1))
        });
    let mut script = Scripted::new(MODEL, responses);
    assert_eq!(
        worker.run_next(store, &mut script, gateway, &crate::now_ms)?,
        Outcome::Suspended("repeated_work")
    );
    let plan = session_roadmap(store, SESSION, None)?.ok_or("missing saved plan")?;
    assert_eq!(plan["tasks"][0]["status"], "done");
    assert_eq!(plan["tasks"][1]["status"], "pending");
    Ok(())
}

fn check_recovery(request: &Request, changed: bool) {
    let states: Vec<_> = request
        .messages
        .iter()
        .filter(|item| item.kind == "work_state")
        .collect();
    assert_eq!(states.len(), 1);
    let work: Value = serde_json::from_str(&states[0].text).unwrap_or_default();
    let focus = &work["continuation"];
    assert_eq!(focus["task"], 1);
    assert!(focus.get("action").is_none());
    let memory = &focus["memory"];
    if changed {
        assert_eq!(memory["stale"], json!([10]));
        assert_eq!(memory["findings"], json!([]));
        assert_eq!(memory["decision"], "");
    } else {
        assert_eq!(memory["findings"][0]["sequence"], 10);
        assert_eq!(
            memory["decision"],
            "Use the literal value from the saved source."
        );
        assert_eq!(memory["findings"][0]["location"]["path"], "spec.txt");
        assert!(request
            .messages
            .iter()
            .any(|m| m.sequence == 10 && m.text.contains("beta")));
    }
    assert_eq!(
        request
            .messages
            .iter()
            .filter(|m| m.kind == "tool_result")
            .count(),
        25
    );
}

fn fixture(root: &std::path::Path) -> Result<(Worker, Gateway<'static>), Failure> {
    let mut gateway = Gateway::new();
    gateway.register_turn_tool(Edit(root.into()))?;
    fs::write(root.join("spec.txt"), "beta")?;
    workspace_tools::register(&mut gateway, &std::sync::Arc::new(Workspace::open(root)?))?;
    gateway.set_host_status(json!({"workspace_mode":"work"}));
    let worker = Worker::new(Limits::default())?.with_continuous_context();
    suspend(
        &mut Store::open(root.join("session.sqlite"))?,
        &mut gateway,
        &worker,
    )?;
    Ok((worker, gateway))
}

#[test]
fn task_memory_rebuilds_after_stall_and_invalidates_changed_sources() -> Result<(), Failure> {
    for changed in [false, true] {
        let dir = tempfile::tempdir()?;
        let (worker, mut gateway) = fixture(dir.path())?;
        if changed {
            fs::write(dir.path().join("spec.txt"), "gamma")?;
        }
        let mut store = Store::open(dir.path().join("session.sqlite"))?;
        assert!(store.resume_worker(SESSION, crate::now_ms())?);
        let mut probe = Scripted::new(MODEL, []);
        let _outcome = worker.run_next(&mut store, &mut probe, &mut gateway, &crate::now_ms)?;
        let turn = store
            .latest_model_turn(SESSION)?
            .ok_or("missing recovery")?;
        let request = serde_json::from_slice(&store.event_payload(SESSION, turn.input_sequence)?)?;
        check_recovery(&request, changed);
    }
    Ok(())
}

#[test]
#[ignore = "Requires explicit approval for up to twelve live provider calls"]
fn live_resume_after_review() -> Result<(), Failure> {
    let settings = match std::env::var("REXY_TRIAL_PROVIDER")?.as_str() {
        "chatgpt" => ModelSettings::for_setup(Backend::Chatgpt, MODEL.into(), None),
        "openai" => ModelSettings::for_setup(
            Backend::Openai,
            MODEL.into(),
            Some(std::env::var("REXY_TRIAL_ENV_FILE")?.into()),
        ),
        _ => return Err("select chatgpt or openai".into()),
    };
    if !settings.official_openai_family() {
        return Err("select an official provider".into());
    }
    let dir = tempfile::tempdir()?;
    let path = dir.path().join("session.sqlite");
    let (worker, mut gateway) = fixture(dir.path())?;
    assert!(!dir.path().join("second.txt").exists());
    let mut store = Store::open(&path)?;
    let mut live = Budget {
        provider: settings.connect("")?,
        calls: 0,
    };
    assert!(store.resume_worker(SESSION, crate::now_ms())?);
    let outcome = worker.run_next(&mut store, &mut live, &mut gateway, &crate::now_ms)?;
    eprintln!("{} live calls, {outcome:?}", live.calls);
    assert_eq!(outcome, Outcome::Finished);
    let goal = session_roadmap(&store, SESSION, None)?.ok_or("missing plan")?;
    for index in 0..2 {
        assert_eq!(goal["tasks"][index]["status"], "done");
    }
    assert_eq!(fs::read_to_string(dir.path().join("first.txt"))?, "alpha");
    assert_eq!(fs::read_to_string(dir.path().join("second.txt"))?, "beta");
    assert_eq!(store.succeeded_tool_outputs(SESSION, EDIT.name)?.len(), 2);
    Ok(())
}
