use super::*;
use harness_runtime::{
    gateway::{Gateway, SavedToolResult, SearchContext},
    model::{self, Provider, Response, Selection, Usage},
    worker::{Limits, Outcome as RunOutcome, Worker},
};
use harness_store::{Message, Store};

use std::io::{BufRead, BufReader, Write};
use std::net::TcpListener;
use std::thread;

type TestResult = Result<(), crate::Failure>;
const PAGE: &str = "http://docs.example.org/guide";

#[test]
#[ignore = "reads a public page without any discovery service"]
fn live_direct_read_with_search_disabled() -> TestResult {
    let tools = Settings {
        search: false,
        ..Settings::default()
    }
    .tools(false);
    assert_eq!(tools.len(), 1);
    let doc = tools[0].lookup(
        &json!({"url":"https://hermes-agent.nousresearch.com/docs/user-guide/tui"}),
        Instant::now() + MAX_WAIT,
        &|| false,
    )?;
    let text = doc["text"].as_str().ok_or("missing page")?;
    assert!(text.contains("Hermes") && text.contains("TUI"));
    Ok(())
}

#[test]
fn web_is_default_online_and_restrictions_survive_project_settings() -> TestResult {
    let tools = Settings::default().tools(false);
    assert_eq!(
        tools
            .iter()
            .map(|t| t.capability().name)
            .collect::<Vec<_>>(),
        ["web.search", "web.fetch"]
    );
    assert!(Settings::default().tools(true).is_empty());
    let mut project = crate::extensions::Settings::default();
    let user = serde_json::from_value(json!({"web":{"search":false}}))?;
    project.restrict_web(&user);
    let read = std::mem::take(&mut project.web).tools(false);
    assert_eq!(read.len(), 1);
    assert_eq!(read[0].capability().name, "web.fetch");
    let user = serde_json::from_value(json!({"web":{"enabled":false}}))?;
    project.restrict_web(&user);
    assert!(project.web.tools(false).is_empty());
    assert!(serde_json::from_value::<Settings>(json!({"endpoint":"https://example.org"})).is_err());
    Ok(())
}

#[test]
fn fetch_accepts_public_pages_not_local_or_credential_urls() {
    assert!(http::public_url("https://docs.example.org/api#reference").is_ok());
    for address in [
        "file:///etc/passwd",
        "http://127.0.0.1",
        "http://localhost.local",
        "https://user:pass@example.org",
        "http://example.org:8080",
        "http://[::1]/",
        "http://host.internal",
        "http://host.LOCALHOST.",
        "http://2130706433",
        "http://metadata.google.internal",
        "http://169.254.169.254/",
    ] {
        assert!(http::public_url(address).is_err(), "{address}");
    }
}

#[test]
fn text_is_bounded_for_utf8_and_json_escaping() -> TestResult {
    for input in ["é".repeat(30_000), "\u{0001}".repeat(30_000)] {
        let value = observation(&input, 24_000, false)?;
        assert_eq!(value["truncated"], true);
        assert!(value.to_string().len() <= MAX_PAYLOAD_BYTES);
        assert!(value["text"].as_str().is_some_and(|text| !text.is_empty()));
    }
    assert_eq!(observation("short", 5, false)?["truncated"], false);
    assert_eq!(observation("ééé", 2, false)?["text"], "éé");
    Ok(())
}

type TestAgent = Arc<OnceLock<WebResult<reqwest::blocking::Client>>>;

fn serve(
    responses: Vec<(&'static str, String)>,
) -> Result<(TestAgent, thread::JoinHandle<std::io::Result<()>>), crate::Failure> {
    let listener = TcpListener::bind("127.0.0.1:0")?;
    let socket = listener.local_addr()?;
    // Only this test agent maps the two fixture domains to the loopback server.
    let client = reqwest::blocking::Client::builder()
        .no_proxy()
        .redirect(reqwest::redirect::Policy::none())
        .resolve("docs.example.org", socket)
        .resolve("search.example.org", socket)
        .build()?;
    let agent = Arc::new(OnceLock::from(Ok(client)));
    let worker = thread::spawn(move || {
        for (request, response) in responses {
            let (mut stream, _) = listener.accept()?;
            stream.set_read_timeout(Some(Duration::from_secs(3)))?;
            let mut reader = BufReader::new(&stream);
            let mut line = String::new();
            reader.read_line(&mut line)?;
            assert_eq!(line.trim_end(), request);
            loop {
                line.clear();
                if reader.read_line(&mut line)? == 0 || line == "\r\n" {
                    break;
                }
                assert!(!line.to_ascii_lowercase().starts_with("authorization:"));
                assert!(!line.to_ascii_lowercase().starts_with("cookie:"));
            }
            write!(stream, "HTTP/1.1 {response}")?;
        }
        Ok(())
    });
    Ok((agent, worker))
}

fn html(body: &str) -> String {
    format!("200 OK\r\nContent-Type: text/html; charset=utf-8\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",body.len())
}

#[test]
fn throttled_discovery_does_not_block_independent_reads() -> TestResult {
    let body = concat!(
        "<title>Guide</title><nav>ignore</nav><main><h2>Read &amp; learn</h2>",
        "<p>Hello <a href='/more'>world</a></p><script>secret</script>",
        "<img alt='Site map' src='https://docs.example.org/map.png'>",
        "<img alt='Private' src='https://docs.example.org/map.png?key=secret'>",
        "<img alt='Private' src='https://localhost/a.png'><img src='https://docs.example.org/logo.png'>",
        "<div hidden>hidden</div></main>"
    );
    let (agent, fixture) = serve(vec![
        (
            "GET /?q=C%2B%2B+%26+Rust HTTP/1.1",
            "429 Too Many Requests\r\nContent-Length: 0\r\n\r\n".into(),
        ),
        (
            "GET /guide HTTP/1.1",
            "302 Found\r\nLocation: /latest\r\nContent-Length: 0\r\n\r\n".into(),
        ),
        ("GET /latest HTTP/1.1", html(body)),
        (
            "GET /guide HTTP/1.1",
            "302 Found\r\nLocation: http://127.0.0.1/\r\nContent-Length: 0\r\n\r\n".into(),
        ),
        (
            "GET /guide HTTP/1.1",
            "200 OK\r\nContent-Type: application/octet-stream\r\nContent-Length: 1\r\n\r\nx".into(),
        ),
    ])?;
    let search = Tool {
        kind: Kind::Search("http://search.example.org/"),
        agent: agent.clone(),
    };
    let fetch = Tool {
        kind: Kind::Fetch,
        agent,
    };
    let deadline = Instant::now() + MAX_WAIT;
    let read = || fetch.lookup(&json!({"url":PAGE}), deadline, &|| false);
    assert_eq!(
        search.lookup(&json!({"query":"C++ & Rust"}), deadline, &|| false),
        Err("web_rate_limited")
    );
    let page = read()?;
    let text = page["text"].as_str().ok_or("no page")?;
    assert!(text.contains("URL: http://docs.example.org/latest"));
    assert!(text.contains("## Read & learn"));
    assert!(text.contains("Image: Site map (https://docs.example.org/map.png)"));
    assert!(!text.contains("Private") && !text.contains("logo.png"));
    assert!(text.contains("Hello world (http://docs.example.org/more)"));
    assert!(!text.contains("secret") && !text.contains("hidden") && !text.contains("ignore"));
    assert_eq!(read(), Err("web_invalid_redirect"));
    assert_eq!(read(), Err("web_unsupported_content"));
    assert_eq!(
        fetch.lookup(&json!({"url":PAGE}), deadline, &|| true),
        Err("web_paused")
    );
    assert_eq!(
        fetch.lookup(&json!({"url":PAGE}), Instant::now(), &|| false),
        Err("web_deadline")
    );
    fixture.join().map_err(|_| "fixture failed")??;
    Ok(())
}

#[derive(Default)]
struct Research {
    requests: Vec<model::Request>,
}

impl Provider for Research {
    fn selection(&self) -> Selection {
        Selection::new("scripted", "fixture")
    }

    fn complete(
        &mut self,
        request: &model::Request,
        _: Duration,
    ) -> Result<Response, model::Error> {
        self.requests.push(request.clone());
        let index = self.requests.len();
        let query = |sequence: i64, query: &str| json!({"name":"session.search_context","arguments":{"sequence":sequence,"query":query}});
        // Each single-tool turn adds four events. The repeated citation adds six.
        let calls = match index {
            1 => json!([{"name":"web.search","arguments":{"query":"Rexy","num_results":2}}]),
            2 => json!([query(6, "boundaryneedle"), query(6, "boundaryneedle")]),
            3 => json!([{"name":"web.fetch","arguments":{"url":PAGE,"max_characters":16000}}]),
            4 => json!([query(16, "frobnicator"), query(16, "frobnicator")]),
            5 => json!([query(16,"frobnicator"),
                {"name":"session.search_context","arguments":{"sequence":16,"query":"frobnicator","include_repeats":true}},
                {"name":"session.tool_result","arguments":{"sequence":16}}]),
            _ => Value::Null,
        };
        let content = if calls.is_null() {
            model::Content::Reply {
                text: "Done".to_owned(),
            }
        } else {
            serde_json::from_value(json!({"finish":"turn_tools","calls":calls}))
                .map_err(|_| model::Error::new("bad_fixture"))?
        };
        Ok(Response::new(
            index.to_string(),
            "fixture",
            content,
            Usage::new(1, 1),
        ))
    }
}

fn research(agent: &TestAgent) -> Result<Vec<model::Request>, crate::Failure> {
    let dir = tempfile::tempdir()?;
    let mut store = Store::open(dir.path().join("research.sqlite3"))?;
    store.open_session("main", "owner")?;
    let mut gateway = Gateway::new();
    let mut pins = vec![SearchContext.capability(), SavedToolResult.capability()];
    gateway.register_turn_tool(SearchContext)?;
    gateway.register_turn_tool(SavedToolResult)?;
    let tools = [Kind::Search("http://search.example.org/"), Kind::Fetch].map(|kind| Tool {
        kind,
        agent: Arc::clone(agent),
    });
    pins.extend(tools.iter().map(TurnTool::capability));
    store.pin_session_tools("main", "owner", &pins)?;
    for tool in tools {
        gateway.register_turn_tool(tool)?;
    }
    store.enqueue_owned(
        &Message {
            session: "main",
            actor: "owner",
            id: "first",
            payload: b"Research the documentation",
        },
        crate::now_ms(),
    )?;
    store.activate("main", crate::now_ms())?;
    let worker = Worker::new(Limits {
        context_bytes_per_record: crate::CONTEXT_BYTES_PER_RECORD,
        ..Limits::default()
    })?
    .with_continuous_context();
    let mut provider = Research::default();
    assert_eq!(
        worker.run_next(&mut store, &mut provider, &mut gateway, &crate::now_ms)?,
        RunOutcome::Finished
    );
    Ok(provider.requests)
}

#[test]
fn native_results_keep_source_cards_citations_and_repeated_excerpts() -> TestResult {
    let search = format!(
        r#"
        <div class="result result--ad"><a class="result__a" href="https://ads.example.org/">Sponsored</a></div>
        <div class="result"><a class="result__a" href="//duckduckgo.com/l/?uddg=http%3A%2F%2Fdocs.example.org%2Fguide">Guide</a></div>
        <div class="result"><a class="result__a" href="{PAGE}">Duplicate</a></div>
        <div class="result"><a class="result__a" href="https://example.com/second">Second</a>
        <span class="result__snippet">{} boundaryneedle late search detail {}</span></div>
        <div class="result"><a class="result__a" href="https://example.com/third">Third</a></div>"#,
        "ordinary ".repeat(330),
        "tail ".repeat(800)
    );
    let page = format!(
        "<title>Guide</title><p>fixture documented capability</p>{}<h2>Advanced controls</h2><p>The frobnicator is enabled.</p>{}",
        "a".repeat(5000), "b".repeat(14000)
    );
    let (agent, fixture) = serve(vec![
        ("GET /?q=Rexy HTTP/1.1", html(&search)),
        ("GET /guide HTTP/1.1", html(&page)),
    ])?;
    let requests = research(&agent)?;
    fixture.join().map_err(|_| "fixture failed")??;
    assert_eq!(requests.len(), 6);
    let read = |turn: usize| -> Result<Vec<(i64, Value)>, crate::Failure> {
        requests[turn]
            .messages
            .iter()
            .filter(|m| m.kind == "tool_result")
            .map(|m| Ok((m.sequence, serde_json::from_str(&m.text)?)))
            .collect()
    };
    let initial = read(1)?;
    let card = &initial[0].1;
    assert_eq!(card["projection"], "saved_context");
    assert_eq!(card["results"][0]["url"], PAGE);
    assert_eq!(card["results"][1]["url"], "https://example.com/second");
    assert!(card["results"][2].is_null());
    assert!(!card.to_string().contains("late search detail"));
    let hits = read(2)?;
    for (_, hit) in &hits[1..] {
        assert_eq!(hit["matches"][0]["title"], "Second");
        assert_eq!(hit["matches"][0]["url"], "https://example.com/second");
        assert_eq!(hit["matches"][0]["sequence"], 6);
    }
    assert!(hits[1].1["matches"][0]["text"]
        .as_str()
        .is_some_and(|s| s.contains("boundaryneedle")));
    assert_eq!(
        hits[2].1["matches"][0]["already_delivered_result"],
        hits[1].0
    );
    assert!(hits[2].1["matches"][0]["text"].is_null());
    let pages = read(3)?;
    let fetched = &pages[3].1;
    assert_eq!(fetched["projection"], "saved_context");
    assert_eq!(fetched["truncated"], true);
    assert!(fetched
        .to_string()
        .contains("fixture documented capability"));
    assert!(!fetched.to_string().contains("frobnicator"));
    let found = read(4)?;
    assert_eq!(&found[3].1, fetched);
    assert_eq!(found[4].1["partial"], true);
    assert_eq!(found[4].1["matches"][0]["sequence"], 16);
    assert!(found[4]
        .1
        .to_string()
        .contains("The frobnicator is enabled."));
    assert_eq!(
        found[5].1["matches"][0]["already_delivered_result"],
        found[4].0
    );
    assert!(found[5].1["matches"][0]["text"].is_null());
    let repeated = read(5)?;
    assert_eq!(
        repeated[6].1["matches"][0]["already_delivered_result"],
        found[4].0
    );
    assert!(repeated[6].1["matches"][0]["text"].is_null());
    assert!(repeated[7].1["matches"][0]["text"]
        .as_str()
        .is_some_and(|s| s.contains("frobnicator")));
    assert!(repeated[8]
        .1
        .to_string()
        .contains("The frobnicator is enabled."));
    Ok(())
}

#[test]
fn six_concurrent_direct_reads_need_no_search_tool() -> TestResult {
    let response =
        "200 OK\r\nContent-Type: text/plain\r\nContent-Length: 5\r\nConnection: close\r\n\r\nhello";
    let (agent, fixture) = serve(vec![("GET /guide HTTP/1.1", response.to_owned()); 6])?;
    let mut tools = Settings {
        search: false,
        ..Settings::default()
    }
    .tools(false);
    assert_eq!(tools.len(), 1);
    let fetch = &mut tools[0];
    fetch.agent = agent;
    thread::scope(|scope| {
        let jobs: Vec<_> = (0..6)
            .map(|_| {
                scope.spawn(|| {
                    fetch.lookup(&json!({"url":PAGE}), Instant::now() + MAX_WAIT, &|| false)
                })
            })
            .collect();
        for job in jobs {
            let result = job.join().map_err(|_| "read failed")??;
            assert_eq!(result["text"], format!("URL: {PAGE}\n\nhello"));
        }
        Ok::<_, crate::Failure>(())
    })?;
    fixture.join().map_err(|_| "fixture failed")??;
    Ok(())
}

#[test]
fn invalid_search_responses_cannot_supply_citations() -> TestResult {
    let mut page = http::Page {
        url: Url::parse(SEARCH)?,
        html: true,
        body: "<p>Verify access</p>".into(),
    };
    assert_eq!(search::results(&page, 3), Err("web_invalid_response"));
    page.body =
        r#"<div class="result"><a class="result__a" href="http://127.0.0.1/">Local</a></div>"#
            .into();
    assert_eq!(search::results(&page, 3), Err("web_invalid_response"));
    page.body = r#"<form id="challenge-form"></form>"#.into();
    assert_eq!(search::results(&page, 3), Err("web_challenge"));
    page.body = r#"<div class="no-results">No matches</div>"#.into();
    assert_eq!(search::results(&page, 3), Err("web_no_results"));
    Ok(())
}

#[test]
fn clipping_before_trailing_whitespace_cannot_hide_omitted_sections() -> TestResult {
    let page = http::Page {
        url: Url::parse(PAGE)?,
        html: true,
        body: format!(
            "<pre>intro{}</pre><p>More details</p>",
            " ".repeat(MAX_TEXT_BYTES)
        ),
    };
    let result = document::extract(&page, 8_000)?;
    assert_eq!(result["truncated"], true);
    assert!(!result["text"]
        .as_str()
        .ok_or("missing text")?
        .contains("More details"));
    Ok(())
}

#[test]
fn desktop_image_refuses_local_insecure_and_credentialed_sources() {
    for url in [
        "https://127.0.0.1/p.png",
        "https://a.local/p.png",
        "http://example.org/p.png",
        "https://user@example.org/p.png",
        "file:///tmp/p.png",
    ] {
        assert_eq!(super::http::image(url), Err("invalid_web_url"));
    }
}
