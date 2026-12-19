//! Paid regression for recovery of an unfinished development request.
use super::{Backend, Failure, ModelSettings};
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
        "Write the entire contents of a fixture file. This is the only available workspace tool."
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
    store.pin_session_tools(SESSION, "owner", &[EDIT])?;
    let request = Message {
        session: SESSION,
        actor: "owner",
        id: "one",
        payload: b"Write first.txt with exactly alpha and second.txt with exactly beta. \
            No newlines. Use the edit results to check both files. Finish both before replying.",
    };
    store.enqueue_owned(&request, crate::now_ms())?;
    store.activate(SESSION, crate::now_ms())?;
    let first: model::Content = serde_json::from_value(json!({
        "finish": "work",
        "progress": {
            "objective": "Write both files",
            "findings": [],
            "next_step": "Write second.txt with beta",
            "intent": {
                "profile": "feature",
                "steps": ["Write the files", "Check both saved contents"],
                "acceptance": ["first.txt contains exactly alpha", "second.txt contains exactly beta"]
            }
        },
        "calls": [{"name": "workspace.edit", "arguments": {"path": "first.txt", "content": "alpha"}}]
    }))?;
    let mut partial = serde_json::to_value(&first)?;
    partial["calls"] = json!([]);
    // The first applied edit in this fresh history has sequence six.
    partial["progress"]["intent"]["review"] = json!({"coverage":[
        {"requirement":0,"status":"done","checked":true,"note":"Saved alpha","evidence":[6]},
        {"requirement":1,"status":"pending","checked":false,"note":"Still need second.txt","evidence":[]}
    ]});
    let reply = model::Content::Reply {
        text: "Only wrote first.txt".into(),
    };
    let responses = [
        first,
        serde_json::from_value(partial)?,
        reply.clone(),
        reply,
    ]
    .into_iter()
    .enumerate()
    .map(|(i, content)| {
        Response::new(format!("seed-{i}"), MODEL, content, model::Usage::new(1, 1))
    });
    let mut script = Scripted::new(MODEL, responses);
    assert_eq!(
        worker.run_next(store, &mut script, gateway, &crate::now_ms)?,
        Outcome::Suspended("work_review_required")
    );
    let plan = session_roadmap(store, SESSION, None)?.ok_or("missing saved plan")?;
    assert_eq!(plan["tasks"][0]["status"], "done");
    assert_eq!(plan["tasks"][1]["status"], "pending");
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
    let mut gateway = Gateway::new();
    gateway.register_turn_tool(Edit(dir.path().into()))?;
    gateway.set_host_status(json!({"workspace_mode":"work"}));
    let worker = Worker::new(Limits::default())?.with_continuous_context();
    suspend(&mut Store::open(&path)?, &mut gateway, &worker)?;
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
