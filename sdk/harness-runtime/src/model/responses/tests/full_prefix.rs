//! Exact Responses input continuation through the durable worker and real HTTP wire.

use super::*;
use crate::{
    gateway::{Capability, Gateway, Outcome as ToolOutcome, TurnContext, TurnTool},
    worker::{Limits, Outcome, Worker},
};
use harness_store::{Message as Delivery, Store};
use std::{cell::Cell, rc::Rc};

const SESSION: &str = "full-prefix";
const OWNER: &str = "owner";

struct ReadCounter(Rc<Cell<usize>>);

impl TurnTool for ReadCounter {
    fn capability(&self) -> Capability<'_> {
        Capability {
            name: "workspace.read",
            version: "1",
        }
    }

    fn description(&self) -> &'static str {
        "Read a fixture result"
    }

    fn argument_schema(&self) -> Value {
        json!({"type":"object", "properties":{"path":{"type":"string"}}})
    }

    fn validate(&self, _: &Value) -> Result<(), &'static str> {
        Ok(())
    }

    fn execute(&mut self, _: &TurnContext<'_>, args: &Value) -> ToolOutcome {
        self.0.set(self.0.get() + 1);
        ToolOutcome::Succeeded(json!({"path": args["path"], "count": self.0.get()}))
    }
}

struct WireTurn {
    body: Value,
    output: Value,
}

fn fixture_output(step: usize, body: &Value) -> std::io::Result<Value> {
    let name = body["tools"]
        .as_array()
        .and_then(|tools| {
            tools
                .iter()
                .find(|tool| tool["description"] == "Read a fixture result")
        })
        .and_then(|tool| tool["name"].as_str())
        .ok_or_else(|| std::io::Error::other("missing fixture tool"))?;
    let mut output = vec![json!({
        "type":"reasoning", "id":format!("rs_{step}"), "summary":[],
        "encrypted_content":format!("opaque-{step}")
    })];
    if step == 0 {
        let plan = json!({"objective":"Inspect the project", "findings":[], "next_step":"Read the project files"});
        output.push(json!({
            "type":"function_call", "id":"fc_plan", "call_id":"call_plan", "name":"update_plan",
            "arguments":plan.to_string(), "status":"completed"
        }));
    } else if step <= 2 {
        for index in 0..(3 - step) {
            output.push(json!({
                "type":"function_call", "id":format!("fc_{step}_{index}"),
                "call_id":format!("call_{step}_{index}"), "name":name,
                "arguments":json!({"path":format!("file-{step}-{index}")}).to_string(),
                "status":"completed"
            }));
        }
    } else {
        output.push(json!({
            "type":"message", "id":format!("msg_{step}"), "role":"assistant",
            "status":"completed", "content":[{"type":"output_text","text":"done","annotations":[]}]
        }));
    }
    Ok(json!(output))
}

fn serve(listener: &TcpListener) -> std::io::Result<Vec<WireTurn>> {
    listener.set_nonblocking(true)?;
    let mut turns = Vec::new();
    for step in 0..5 {
        let deadline = Instant::now() + Duration::from_secs(10);
        let mut connection = loop {
            match listener.accept() {
                Ok((connection, _)) => break connection,
                Err(error)
                    if error.kind() == std::io::ErrorKind::WouldBlock
                        && Instant::now() < deadline =>
                {
                    thread::sleep(Duration::from_millis(5));
                }
                Err(error) => return Err(error),
            }
        };
        // Accepted sockets can inherit non-blocking mode on macOS.
        connection.set_nonblocking(false)?;
        let (_, body) = read_responses_request(&connection)?;
        let output = fixture_output(step, &body)?;
        let mut event = completed(&output, &usage());
        event["response"]["id"] = json!(format!("resp_{step}"));
        let stream = format!("data: {event}\n\n");
        write!(
            connection,
            "HTTP/1.1 200 OK\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{stream}",
            stream.len()
        )?;
        turns.push(WireTurn { body, output });
    }
    Ok(turns)
}

const IMAGE: &str = "data:image/png;base64,iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAQAAAC1HAwCAAAAC0lEQVR42mNk+A8AAQUBAScY42YAAAAASUVORK5CYII=";

fn enqueue(store: &mut Store, id: &str) -> TestResult {
    let delivery = Delivery {
        session: SESSION,
        actor: OWNER,
        id,
        payload: b"Read the project files",
    };
    if id == "first" {
        store.enqueue_owned_with_images(&delivery, 1, false, &[IMAGE.into()])?;
    } else {
        store.enqueue_owned(&delivery, 1)?;
    }
    store.activate(SESSION, 1)?;
    Ok(())
}

fn provider(endpoint: &str, api_key: bool) -> TestResult<Responses> {
    let mut provider = if api_key {
        Responses::with_api_key("gpt-6.2-astra", "synthetic-access", "")?
    } else {
        Responses::configured("gpt-6.2-astra".into(), "fixture-registration", "", |_| {
            Ok("synthetic-access".into())
        })?
    };
    provider.endpoint = endpoint.to_owned();
    Ok(provider)
}

fn assert_continuation(previous: &WireTurn, next: &WireTurn) -> TestResult {
    for key in ["instructions", "tools", "prompt_cache_key", "include"] {
        assert_eq!(previous.body[key], next.body[key], "{key} changed");
    }
    let mut prefix = previous.body["input"]
        .as_array()
        .ok_or("missing previous input")?
        .clone();
    prefix.extend(
        previous
            .output
            .as_array()
            .ok_or("missing output")?
            .iter()
            .cloned(),
    );
    let input = next.body["input"].as_array().ok_or("missing next input")?;
    assert!(
        input.starts_with(&prefix),
        "the complete provider input + output did not remain an exact prefix: expected {prefix:?}, actual {input:?}"
    );
    let calls = previous
        .output
        .as_array()
        .ok_or("missing calls")?
        .iter()
        .filter(|item| item["type"] == "function_call");
    for (index, call) in calls.enumerate() {
        let result = &input[prefix.len() + index];
        assert_eq!(result["type"], "function_call_output");
        assert_eq!(result["call_id"], call["call_id"]);
    }
    Ok(())
}

#[test]
fn complete_wire_prefix_survives_batches_changed_state_and_restart() -> TestResult {
    compare(false)
}

#[test]
fn explicit_api_prefix_survives_batches_changed_state_and_restart() -> TestResult {
    compare(true)
}

fn compare(api_key: bool) -> TestResult {
    let listener = TcpListener::bind(("127.0.0.1", 0))?;
    let endpoint = format!("http://{}/v1/responses", listener.local_addr()?);
    let fixture = thread::spawn(move || serve(&listener));
    let dir = tempfile::tempdir()?;
    let path = dir.path().join("fixture.sqlite");
    let mut store = Store::open(&path)?;
    let count = Rc::new(Cell::new(0));
    let mut gateway = Gateway::new();
    gateway.register_turn_tool(ReadCounter(count.clone()))?;
    let observed = count.clone();
    gateway
        .set_host_status_source(move || json!({"workspace_mode":"work", "reads":observed.get()}));
    store.open_session(SESSION, OWNER)?;
    store.pin_session_tools(
        SESSION,
        OWNER,
        &[Capability {
            name: "workspace.read",
            version: "1",
        }],
    )?;
    enqueue(&mut store, "first")?;
    let worker = Worker::new(Limits {
        context_bytes_per_record: 32 * 1024,
        ..Limits::default()
    })?
    .with_continuous_context();
    assert_eq!(
        worker.run_next(
            &mut store,
            &mut provider(&endpoint, api_key)?,
            &mut gateway,
            &|| 2
        )?,
        Outcome::Finished
    );
    assert_eq!(count.get(), 3);
    drop(store);
    let mut store = Store::open(path)?;
    enqueue(&mut store, "after-restart")?;
    assert_eq!(
        worker.run_next(
            &mut store,
            &mut provider(&endpoint, api_key)?,
            &mut gateway,
            &|| 3
        )?,
        Outcome::Finished
    );
    assert_eq!(count.get(), 3);
    let turns = fixture.join().map_err(|_| "wire fixture panicked")??;
    for turn in &turns {
        let images = turn.body["input"]
            .as_array()
            .ok_or("missing input")?
            .iter()
            .flat_map(|item| item["content"].as_array().into_iter().flatten())
            .filter(|part| part["type"] == "input_image")
            .collect::<Vec<_>>();
        assert_eq!(images.len(), 1);
        assert_eq!(images[0]["image_url"], IMAGE);
        assert_eq!(turn.body["include"], json!(["reasoning.encrypted_content"]));
        if api_key {
            assert!(turn.body["max_output_tokens"].is_number());
            assert_eq!(turn.body["prompt_cache_options"]["mode"], "explicit");
        } else {
            assert!(turn.body.get("max_output_tokens").is_none());
            assert!(turn.body.get("prompt_cache_options").is_none());
        }
    }
    for pairs in turns.windows(2) {
        assert_continuation(&pairs[0], &pairs[1])?;
    }
    Ok(())
}
