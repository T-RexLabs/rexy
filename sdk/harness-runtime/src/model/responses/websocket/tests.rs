use super::*;
use crate::model::{Request, ResponseCache, Selection, SCHEMA};
use std::{io, net::TcpListener, thread};

type TestResult<T = ()> = Result<T, Box<dyn std::error::Error>>;

fn body(input: &[Value]) -> Value {
    json!({"model":"gpt-6.2-astra","input":input,"instructions":"fixture","tools":[],
        "prompt_cache_key":"fixture-key","store":false,"stream":true})
}

fn assistant(step: usize) -> Value {
    json!({"type":"message","id":format!("msg_{step}"),"role":"assistant",
        "content":[{"type":"output_text","text":"done"}],"status":"completed"})
}

fn completed(step: usize) -> Value {
    json!({"type":"response.completed","response":{"id":format!("resp_{step}"),
        "model":"gpt-6.2-astra","status":"completed","output":[assistant(step)],
        "usage":{"input_tokens":10,"output_tokens":1}}})
}

fn receive(socket: &mut WebSocket<TcpStream>) -> TestResult<Value> {
    let Message::Text(text) = socket.read()? else {
        return Err("missing response.create".into());
    };
    Ok(serde_json::from_str(text.as_str())?)
}

fn send(socket: &mut WebSocket<TcpStream>, event: &Value) -> TestResult {
    socket.send(Message::Text(event.to_string().into()))?;
    Ok(())
}

fn fixture(listener: &TcpListener) -> TestResult {
    let (stream, _) = listener.accept()?;
    stream.set_read_timeout(Some(Duration::from_secs(8)))?;
    let mut socket = tungstenite::accept(stream)?;
    let first = receive(&mut socket)?;
    assert!(first.get("previous_response_id").is_none());
    assert_eq!(first["store"], false);
    assert_eq!(first["type"], "response.create");
    send(&mut socket, &completed(1))?;
    let delta = receive(&mut socket)?;
    assert_eq!(delta["previous_response_id"], "resp_1");
    assert_eq!(delta["input"], json!(["second"]));
    send(
        &mut socket,
        &json!({"type":"error","code":"previous_response_not_found"}),
    )?;
    let full = receive(&mut socket)?;
    assert!(full.get("previous_response_id").is_none());
    assert_eq!(full["input"], json!(["first", assistant(1), "second"]));
    send(&mut socket, &completed(2))?;
    let next = receive(&mut socket)?;
    assert_eq!(next["previous_response_id"], "resp_2");
    assert_eq!(next["input"], json!(["third"]));
    send(&mut socket, &completed(3))
}

#[test]
fn websocket_delta_and_evicted_response_full_replay() -> TestResult {
    let listener = TcpListener::bind(("127.0.0.1", 0))?;
    let endpoint = format!("http://{}/v1/responses", listener.local_addr()?);
    let server = thread::spawn(move || fixture(&listener).map_err(|error| error.to_string()));
    let deadline = Instant::now() + Duration::from_secs(8);
    let mut connection = Connection::open(&endpoint, "synthetic-token", "fixture-key", deadline)?;
    let catalog = Catalog::of(&Request {
        schema: SCHEMA,
        session: "fixture".into(),
        selection: Selection {
            provider: "fixture".into(),
            model: "gpt-6.2-astra".into(),
            reasoning_effort: None,
        },
        messages: Vec::new(),
        tools: Vec::new(),
        turn_tools: Vec::new(),
        memory: Vec::new(),
        max_output_tokens: 50,
        images: std::collections::BTreeMap::new(),
        response_cache: Some(ResponseCache::AppendOnly),
    });
    let mut budget = StreamDeadline::fixed(remaining(deadline)?);
    let mut input = vec![json!("first")];
    let (_response, first) =
        connection.complete(&body(&input), &catalog, &mut budget, &mut |_| {})?;
    assert!(!first.incremental);
    input.extend([assistant(1), json!("second")]);
    let (_response, recovered) =
        connection.complete(&body(&input), &catalog, &mut budget, &mut |_| {})?;
    assert!(!recovered.incremental);
    input.extend([assistant(2), json!("third")]);
    let (_response, last) =
        connection.complete(&body(&input), &catalog, &mut budget, &mut |_| {})?;
    assert!(last.incremental);
    assert_eq!(last.transport, "websocket");
    server
        .join()
        .map_err(|_| io::Error::other("fixture panicked"))?
        .map_err(io::Error::other)?;
    Ok(())
}
