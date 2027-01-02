//! Tests how the worker handles provider failures against a loopback HTTP fixture.

use harness_runtime::{
    gateway::{Gateway, Operation},
    model::OpenAi,
    worker::{Limits, Outcome, ProviderRetry, Worker, PROVIDER_RETRY_SCHEDULED},
};
use harness_store::{ContractPin, EventKind, GoalKind, Store, Submission, Suspension};
use serde_json::json;
use std::{
    cell::Cell,
    io::{BufRead, BufReader, Read, Write},
    net::{TcpListener, TcpStream},
    thread::{self, JoinHandle},
    time::{Duration, Instant},
};

type TestResult<T = ()> = Result<T, Box<dyn std::error::Error + Send + Sync>>;
const SESSION: &str = "recovery-session";

fn submission() -> Submission<'static> {
    Submission {
        actor: "owner",
        session: SESSION,
        source: "recovery-fixture",
        idempotency_key: "request-1",
        kind: GoalKind::new("fixture"),
        contract: ContractPin {
            id: "fixture-verification",
            digest: "sha256:approved",
        },
        payload: b"start",
    }
}

/// One canned HTTP answer.
struct Answer {
    status: &'static str,
    headers: &'static str,
    body: String,
}

fn failure(status: &'static str, headers: &'static str, message: &str) -> Answer {
    Answer {
        status,
        headers,
        body:
            json!({"error": {"message": message, "type": "fixture_error", "code": "fixture_code"}})
                .to_string(),
    }
}

fn success() -> Answer {
    Answer {
        status: "200 OK",
        headers: "",
        body: json!({
            "id": "chatcmpl-test", "model": "returned-model",
            "choices": [{"finish_reason": "stop", "message": {"content": "ready"}}],
            "usage": {"prompt_tokens": 15, "completion_tokens": 5}
        })
        .to_string(),
    }
}

/// Serves the answers in order, one connection each, and reports when each request arrived.
fn serve(answers: Vec<Answer>) -> TestResult<(String, JoinHandle<TestResult<Vec<Instant>>>)> {
    let listener = TcpListener::bind("127.0.0.1:0")?;
    let endpoint = format!("http://{}/v1/chat/completions", listener.local_addr()?);
    let server = thread::spawn(move || {
        let mut arrivals = Vec::new();
        for answer in answers {
            let mut stream = accept(&listener)?;
            arrivals.push(Instant::now());
            drain_request(&stream)?;
            write!(
                stream,
                "HTTP/1.1 {}\r\nContent-Length: {}\r\n{}Connection: close\r\n\r\n{}",
                answer.status,
                answer.body.len(),
                answer.headers,
                answer.body
            )?;
            stream.flush()?;
        }
        Ok(arrivals)
    });
    Ok((endpoint, server))
}

fn accept(listener: &TcpListener) -> TestResult<TcpStream> {
    listener.set_nonblocking(true)?;
    let deadline = Instant::now() + Duration::from_secs(10);
    loop {
        match listener.accept() {
            Ok((stream, _)) => {
                stream.set_nonblocking(false)?;
                return Ok(stream);
            }
            Err(error)
                if error.kind() == std::io::ErrorKind::WouldBlock && Instant::now() < deadline =>
            {
                thread::sleep(Duration::from_millis(5));
            }
            Err(error) => return Err(error.into()),
        }
    }
}

fn drain_request(stream: &TcpStream) -> TestResult {
    stream.set_read_timeout(Some(Duration::from_secs(5)))?;
    let mut reader = BufReader::new(stream);
    let mut length = 0_usize;
    loop {
        let mut line = String::new();
        if reader.read_line(&mut line)? == 0 || line == "\r\n" {
            break;
        }
        if let Some(value) = line.to_ascii_lowercase().strip_prefix("content-length: ") {
            length = value.trim().parse()?;
        }
    }
    let mut body = vec![0; length];
    reader.read_exact(&mut body)?;
    Ok(())
}

fn fast_retry() -> ProviderRetry {
    ProviderRetry {
        attempts: 3,
        base: Duration::from_millis(10),
        cap: Duration::from_secs(5),
        requeues: 2,
        requeue_delay: Duration::from_secs(30),
    }
}

fn provider(endpoint: &str) -> TestResult<OpenAi> {
    Ok(OpenAi::configured(
        "fixture-model",
        "fixture-key",
        Some(endpoint),
        "",
    )?)
}

/// Returns the reason and detail recorded by every suspension, oldest first.
fn suspensions(store: &Store) -> TestResult<Vec<(String, Option<String>)>> {
    let mut found = Vec::new();
    for event in store.events(SESSION, 0)? {
        if event.kind == EventKind::RunSuspended {
            let payload = store.event_payload(SESSION, event.sequence)?;
            let text = String::from_utf8(payload)?;
            let parsed = Suspension::parse(&text);
            found.push((parsed.reason.to_owned(), parsed.detail.map(str::to_owned)));
        }
    }
    Ok(found)
}

fn retries(store: &Store) -> TestResult<usize> {
    Ok(store
        .events(SESSION, 0)?
        .iter()
        .filter(|event| event.kind == EventKind::ModelRetry)
        .count())
}

#[test]
fn a_server_error_followed_by_success_completes_without_user_input() -> TestResult {
    let dir = tempfile::tempdir()?;
    let mut store = Store::open(dir.path().join("harness.db"))?;
    store.submit(&submission(), 1)?;
    let (endpoint, server) = serve(vec![
        failure("500 Internal Server Error", "", "upstream exploded"),
        success(),
    ])?;
    let mut model = provider(&endpoint)?;

    let worker = Worker::new(Limits::default())?.with_provider_retry(fast_retry());
    let mut gateway = Gateway::new();
    let (sender, samples) = std::sync::mpsc::channel();
    gateway.set_timing_observer(move |_, sample| {
        let _ = sender.send(sample);
    });
    let outcome = worker.run_next(&mut store, &mut model, &mut gateway, &|| 2)?;
    let calls: Vec<_> = samples
        .try_iter()
        .filter(|sample| matches!(sample.operation, Operation::Model | Operation::Retry))
        .collect();
    assert_eq!(calls.len(), 3);
    assert!(calls[0].failed);
    assert_eq!(calls[0].counts["retry_index"], 0);
    assert!(!calls[0].counts.contains_key("input_tokens"));
    assert!(matches!(calls[1].operation, Operation::Retry));
    assert!(calls[1].elapsed > Duration::ZERO);
    assert_eq!(calls[2].counts["retry_index"], 1);
    assert_eq!(calls[2].counts["input_tokens"], 15);
    assert_eq!(calls[2].counts["output_tokens"], 5);
    assert!(!calls[2].failed);
    assert_eq!(outcome, Outcome::Finished);
    assert_eq!(server.join().map_err(|_| "fixture failed")??.len(), 2);
    assert_eq!(retries(&store)?, 1);
    assert!(suspensions(&store)?.is_empty());
    Ok(())
}

#[test]
fn invalid_output_uses_one_recorded_retry_budget_without_scheduled_wakes() -> TestResult {
    let invalid = || {
        let mut answer = success();
        answer.body = answer.body.replace("ready", "");
        answer
    };
    for (continuous, attempts, expected) in [
        (true, 2, Outcome::Finished),
        (true, 1, Outcome::Suspended("provider_output_shape")),
        (false, 2, Outcome::Suspended("provider_output_shape")),
    ] {
        let dir = tempfile::tempdir()?;
        let mut store = Store::open(dir.path().join("harness.db"))?;
        store.submit(&submission(), 1)?;
        let mut answers = vec![invalid()];
        if continuous {
            answers.push(invalid());
        }
        if expected == Outcome::Finished {
            answers.push(success());
        }
        let count = answers.len();
        let (endpoint, server) = serve(answers)?;
        let mut model = provider(&endpoint)?;
        let mut worker = Worker::new(Limits::default())?.with_provider_retry(ProviderRetry {
            attempts,
            ..fast_retry()
        });
        if continuous {
            worker = worker.with_continuous_context();
        }
        let outcome = worker.run_next(&mut store, &mut model, &mut Gateway::new(), &|| 2)?;
        assert_eq!(outcome, expected);
        assert_eq!(server.join().map_err(|_| "fixture failed")??.len(), count);
        assert_eq!(retries(&store)?, count - 1);
        assert_eq!(
            suspensions(&store)?.len(),
            usize::from(expected != Outcome::Finished)
        );
    }
    Ok(())
}

#[test]
fn a_rate_limit_waits_for_the_requested_retry_after() -> TestResult {
    let dir = tempfile::tempdir()?;
    let mut store = Store::open(dir.path().join("harness.db"))?;
    store.submit(&submission(), 1)?;
    let (endpoint, server) = serve(vec![
        failure("429 Too Many Requests", "Retry-After: 1\r\n", "slow down"),
        success(),
    ])?;
    let mut model = provider(&endpoint)?;

    let worker = Worker::new(Limits::default())?.with_provider_retry(fast_retry());
    let outcome = worker.run_next(&mut store, &mut model, &mut Gateway::new(), &|| 2)?;

    assert_eq!(outcome, Outcome::Finished);
    let arrivals = server.join().map_err(|_| "fixture failed")??;
    let waited = arrivals[1].duration_since(arrivals[0]);
    assert!(waited >= Duration::from_millis(900), "waited {waited:?}");
    assert!(waited < Duration::from_secs(4), "waited {waited:?}");
    Ok(())
}

#[test]
fn an_unauthorized_key_stops_at_once_with_the_provider_message() -> TestResult {
    let dir = tempfile::tempdir()?;
    let mut store = Store::open(dir.path().join("harness.db"))?;
    store.submit(&submission(), 1)?;
    let (endpoint, server) = serve(vec![failure(
        "401 Unauthorized",
        "",
        "Incorrect API key provided",
    )])?;
    let mut model = provider(&endpoint)?;

    let started = Instant::now();
    let worker = Worker::new(Limits::default())?.with_provider_retry(fast_retry());
    let outcome = worker.run_next(&mut store, &mut model, &mut Gateway::new(), &|| 2)?;

    assert_eq!(outcome, Outcome::Suspended("provider_unauthorized"));
    assert!(started.elapsed() < Duration::from_secs(2));
    assert_eq!(server.join().map_err(|_| "fixture failed")??.len(), 1);
    let recorded = suspensions(&store)?;
    assert_eq!(recorded.len(), 1);
    assert_eq!(recorded[0].0, "provider_unauthorized");
    let detail = recorded[0].1.as_deref().ok_or("missing detail")?;
    assert!(detail.starts_with("HTTP 401: Incorrect API key provided"));
    assert!(!detail.contains("fixture-key"));
    Ok(())
}

#[test]
fn an_unclassified_rejection_reports_its_status_and_message() -> TestResult {
    let dir = tempfile::tempdir()?;
    let mut store = Store::open(dir.path().join("harness.db"))?;
    store.submit(&submission(), 1)?;
    let (endpoint, server) = serve(vec![failure(
        "400 Bad Request",
        "",
        "Unsupported parameter: max_completion_tokens",
    )])?;
    let mut model = provider(&endpoint)?;

    let worker = Worker::new(Limits::default())?.with_provider_retry(fast_retry());
    let outcome = worker.run_next(&mut store, &mut model, &mut Gateway::new(), &|| 2)?;

    assert_eq!(outcome, Outcome::Suspended("provider_http_status"));
    server.join().map_err(|_| "fixture failed")??;
    let recorded = suspensions(&store)?;
    assert_eq!(
        recorded,
        [(
            "provider_http_status".to_owned(),
            Some(
                "HTTP 400: Unsupported parameter: max_completion_tokens (fixture_error, fixture_code)"
                    .to_owned()
            )
        )]
    );
    Ok(())
}

#[test]
fn exhausted_retries_wake_the_session_later_and_then_finish() -> TestResult {
    let dir = tempfile::tempdir()?;
    let mut store = Store::open(dir.path().join("harness.db"))?;
    store.submit(&submission(), 1)?;
    let outage = || failure("503 Service Unavailable", "", "overloaded");
    let (endpoint, server) = serve(vec![outage(), outage(), outage(), outage(), success()])?;
    let mut model = provider(&endpoint)?;
    let worker = Worker::new(Limits::default())?.with_provider_retry(fast_retry());
    let now = Cell::new(2);

    let first = worker.run_next(&mut store, &mut model, &mut Gateway::new(), &|| now.get())?;
    assert_eq!(first, Outcome::Suspended(PROVIDER_RETRY_SCHEDULED));
    let early = worker.run_next(&mut store, &mut model, &mut Gateway::new(), &|| now.get())?;
    assert_eq!(early, Outcome::Idle);

    now.set(31_000);
    let second = worker.run_next(&mut store, &mut model, &mut Gateway::new(), &|| now.get())?;
    assert_eq!(second, Outcome::Finished);
    server.join().map_err(|_| "fixture failed")??;
    let recorded = suspensions(&store)?;
    assert_eq!(recorded.len(), 1);
    let detail = recorded[0].1.as_deref().ok_or("missing detail")?;
    assert!(detail.contains("HTTP 503: overloaded"));
    assert!(detail.contains("retrying automatically in 30 s (1 of 2)"));
    Ok(())
}

#[test]
fn the_retry_budget_runs_out_with_a_note_to_send_any_message() -> TestResult {
    let dir = tempfile::tempdir()?;
    let mut store = Store::open(dir.path().join("harness.db"))?;
    store.submit(&submission(), 1)?;
    let outage = || failure("503 Service Unavailable", "", "overloaded");
    let retry = ProviderRetry {
        attempts: 1,
        requeues: 1,
        ..fast_retry()
    };
    let (endpoint, server) = serve(vec![outage(), outage(), outage(), outage()])?;
    let mut model = provider(&endpoint)?;
    let worker = Worker::new(Limits::default())?.with_provider_retry(retry);
    let now = Cell::new(2);

    let first = worker.run_next(&mut store, &mut model, &mut Gateway::new(), &|| now.get())?;
    assert_eq!(first, Outcome::Suspended(PROVIDER_RETRY_SCHEDULED));
    now.set(31_000);
    let last = worker.run_next(&mut store, &mut model, &mut Gateway::new(), &|| now.get())?;
    assert_eq!(last, Outcome::Suspended("provider_unavailable"));
    server.join().map_err(|_| "fixture failed")??;
    let recorded = suspensions(&store)?;
    let detail = recorded[1].1.as_deref().ok_or("missing detail")?;
    assert!(detail.ends_with("Send any message to retry."));
    let idle = worker.run_next(&mut store, &mut model, &mut Gateway::new(), &|| now.get())?;
    assert_eq!(idle, Outcome::Idle);
    Ok(())
}

#[test]
fn a_stop_request_ends_a_backoff_wait() -> TestResult {
    let dir = tempfile::tempdir()?;
    let mut store = Store::open(dir.path().join("harness.db"))?;
    store.submit(&submission(), 1)?;
    let (endpoint, server) = serve(vec![failure(
        "429 Too Many Requests",
        "Retry-After: 30\r\n",
        "slow down",
    )])?;
    let mut model = provider(&endpoint)?;
    let started = Instant::now();
    let stopping = || started.elapsed() > Duration::from_millis(600);

    let worker = Worker::new(Limits::default())?.with_provider_retry(fast_retry());
    let outcome = worker.run_next_until(
        &mut store,
        &mut model,
        &mut Gateway::new(),
        &|| 2,
        None,
        &stopping,
    )?;

    assert_eq!(
        outcome,
        Outcome::Suspended(harness_runtime::worker::SHUTDOWN_REQUESTED)
    );
    assert!(started.elapsed() < Duration::from_secs(5));
    server.join().map_err(|_| "fixture failed")??;
    Ok(())
}
