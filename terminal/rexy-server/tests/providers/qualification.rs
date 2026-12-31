//! Hold the private reviewer open while the worker edits and waits for a decision.
use super::*;

struct Fixture {
    listener: TcpListener,
    call: Call,
    _server: Server,
    _root: tempfile::TempDir,
}

impl Fixture {
    fn start() -> Result<Self, Failure> {
        let root = tempfile::tempdir()?;
        let project = root.path().join("project");
        fs::create_dir(&project)?;
        fs::write(project.join("note.txt"), "Pending\n")?;
        let listener = TcpListener::bind(("127.0.0.1", 0))?;
        listener.set_nonblocking(true)?;
        let config = root.path().join("user.lua");
        fs::write(
            &config,
            settings("openai", "chat/completions", listener.local_addr()?.port()).replace(
                "host = false",
                r#"host = true, network = false, commands = { ask = { "false" } }"#,
            ),
        )?;
        let (server, mut call) =
            connect_configured(root.path(), &project, &config, false, |command| {
                command
                    .env_remove("REXY_TASK_VERIFICATION")
                    .env_remove("REXY_TASK_REGISTRY")
                    .env_remove("REXY_TASK_GATE");
            })?;
        call("initialize", json!({"version":VERSION}))?;
        call("session.open", json!({"session":"shared"}))?;
        call(
            "session.verification",
            json!({"session":"shared","enabled":true}),
        )?;
        Ok(Self {
            listener,
            call,
            _server: server,
            _root: root,
        })
    }

    fn edit(&mut self, approval: bool) -> Result<(), Failure> {
        (self.call)(
            "session.send",
            json!({"session":"shared","message_id":"task","text":TASK_NOTE_REQUEST}),
        )?;
        let (connection, _, _) = read_provider_request(&self.listener)?;
        let mut edit = note_edit();
        edit["finish"] = json!("work");
        edit["progress"] = json!({"objective":TASK_NOTE_REQUEST,"next_step":"Write note.txt",
            "intent":{"profile":"feature","constraints":["Use note.txt"],"acceptance":[TASK_NOTE_REQUEST]}});
        if approval {
            edit["calls"].as_array_mut().ok_or("Missing calls")?.push(
                json!({"name":"workspace.command","arguments":{"argv":["false"],"preview":false}}),
            );
        }
        write_openai_stream(connection, "openai-fixture", &edit.to_string())
    }

    fn next(&self) -> Result<(TcpStream, Value, Value), Failure> {
        let (connection, _, body) = read_provider_request(&self.listener)?;
        let projection = model_projection(&body)?;
        Ok((connection, body, projection))
    }

    fn review_during_edit(&self) -> Result<(TcpStream, Value, Value), Failure> {
        let mut requests = [self.next()?, self.next()?];
        if requests[0].2["session"] == "shared" {
            requests.swap(0, 1);
        }
        let [(review, body, projection), (worker, work, _)] = requests;
        let first = review_request(&projection)?;
        write_fixture_reply(worker, &work, &json!({"finish":"reply","text":"Ready."}))?;
        Ok((review, body, first))
    }

    fn finish(&mut self) -> Result<Value, Failure> {
        let (connection, body, projection) = self.next()?;
        assert_eq!(projection["session"], "shared");
        assert!(!projection.to_string().contains("private-invalid"));
        let state = work_state(&projection)?;
        assert!(state.get("task_qualification").is_none());
        write_fixture_reply(connection, &body, &json!({"finish":"reply","text":"Done."}))?;
        let deadline = Instant::now() + Duration::from_secs(8);
        loop {
            let states = collect_task_updates(&mut self.call)?;
            if let Some(last) = states
                .last()
                .filter(|s| s["state"] == "verified" || s["state"] == "unverified")
            {
                return Ok(last.clone());
            }
            if Instant::now() >= deadline {
                return Err(format!("Task did not settle: {states:?}").into());
            }
            thread::sleep(Duration::from_millis(20));
        }
    }
}

fn review_request(projection: &Value) -> Result<Value, Failure> {
    assert_eq!(projection["session"], "task-rule-review");
    Ok(serde_json::from_str(
        projection["messages"][0]["text"]
            .as_str()
            .ok_or("Missing review")?,
    )?)
}

fn plan(request: &Value) -> Value {
    let source = &request["source_sequence"];
    json!({"accepted":true,
        "rules":[{"source_sequence":source,"predicate":{"kind":"file_text","path":"note.txt","expected":"Approved\n"},"baseline":"fails"}],
        "coverage":[{"requirement_id":"note","requirement":"Note contents","reference_sequence":source,"reference":"User request","rule_indices":[0]}],
        "passing":[{"kind":"file","text":"Approved\n"}],
        "counterexamples":[[{"kind":"file","text":"Pending\n"}]]})
}

fn reply(connection: TcpStream, body: &Value, plan: &Value) -> Result<(), Failure> {
    write_fixture_reply(
        connection,
        body,
        &json!({"finish":"reply","text":plan.to_string()}),
    )
}

#[test]
fn command_decision_keeps_the_original_review_until_work_resumes() -> Result<(), Failure> {
    for decision in ["reject", "approve"] {
        let mut fixture = Fixture::start()?;
        if (fixture.call)("permissions.list", Value::Null)?["host"] != true {
            assert!(std::env::var_os("REXY_TEST_HOST_CONFINEMENT").is_none());
            return Ok(());
        }
        fixture.edit(true)?;
        let (review, body, projection) = fixture.next()?;
        let request = review_request(&projection)?;
        wait_for_first_run_end(&mut fixture.call)?;
        let waiting = (fixture.call)("session.events", json!({"session":"shared","after":0}))?;
        let command = &waiting["commands"][0];
        assert_eq!(command["state"], "pending");
        let states = collect_task_updates(&mut fixture.call)?;
        assert_eq!(states.len(), 1);
        assert_eq!(states[0]["state"], "working");
        (fixture.call)(
            "command.decide",
            json!({"session":"shared","id":command["id"],"snapshot":command["snapshot"],"decision":decision}),
        )?;
        let (connection, worker, resumed) = fixture.next()?;
        assert!(resumed.to_string().contains("command_completion"));
        assert_eq!(
            work_state(&resumed)?["task_qualification"]["baseline_revision"],
            request["baseline_revision"]
        );
        write_fixture_reply(
            connection,
            &worker,
            &json!({"finish":"reply","text":"Ready."}),
        )?;
        reply(review, &body, &plan(&request))?;
        let result = fixture.finish()?;
        assert_eq!(result["state"], "verified", "{result}");
        assert_eq!(result["attempt"], 1);
    }
    Ok(())
}

#[test]
fn a_combined_failure_gets_one_private_retry_on_the_same_snapshot() -> Result<(), Failure> {
    let mut fixture = Fixture::start()?;
    fixture.edit(false)?;
    let (review, body, first) = fixture.review_during_edit()?;
    let mut draft = plan(&first);
    let good = json!({"kind":"file","text":"Approved\n"});
    let bad = json!({"kind":"file","text":"Pending\n"});
    let extra = json!({"source_sequence":first["source_sequence"],"baseline":"fails",
        "predicate":{"kind":"file_contains","path":"note.txt","fragments":["Approved"]}});
    draft["rules"] = json!([draft["rules"][0], extra]);
    draft["coverage"][0]["rule_indices"] = json!([0, 1]);
    draft["passing"] = json!([good, good]);
    draft["counterexamples"] = json!([[bad, bad]]);
    reply(review, &body, &draft)?;

    let (connection, body, projection) = fixture.next()?;
    let retry = review_request(&projection)?;
    assert_eq!(retry["host_retry"]["code"], "task_rule_controls_failed");
    assert_eq!(retry["baseline_revision"], first["baseline_revision"]);
    assert_eq!(retry["coverage"], draft["coverage"]);
    draft["counterexamples"] = json!([[bad, null], [null, bad]]);
    reply(connection, &body, &draft)?;
    assert_eq!(fixture.finish()?["state"], "verified");
    Ok(())
}

#[test]
fn invalid_rule_gets_one_private_repair_with_fixed_coverage() -> Result<(), Failure> {
    for scenario in [
        "repair",
        "invalid_again",
        "changed_coverage",
        "wrong_baseline",
        "large_draft",
    ] {
        let mut fixture = Fixture::start()?;
        fixture.edit(false)?;
        let (review, body, first) = fixture.review_during_edit()?;
        let mut invalid = plan(&first);
        invalid["rules"][0]["predicate"]["path"] = json!("../private-invalid");
        if scenario == "large_draft" {
            invalid["rules"][0]["predicate"]["expected"] = json!("x".repeat(64_000));
        }
        reply(review, &body, &invalid)?;
        let (connection, body, projection) = fixture.next()?;
        let second = review_request(&projection)?;
        assert_eq!(second["baseline_revision"], first["baseline_revision"]);
        assert_eq!(second["baseline_files"], first["baseline_files"]);
        assert_eq!(second["coverage"], invalid["coverage"]);
        assert_eq!(second["host_retry"]["code"], "task_review_invalid_rules");
        assert!(second["host_retry"]["detail"]
            .as_str()
            .is_some_and(|s| s.contains("rules[0].predicate.path")));
        if scenario == "large_draft" {
            assert_eq!(second["host_retry"]["rules_omitted"], true);
            assert!(second["host_retry"].get("rules").is_none());
        }
        let mut repaired = plan(&first);
        if scenario == "invalid_again" {
            repaired = invalid;
        } else if scenario == "wrong_baseline" {
            repaired["rules"][0]["baseline"] = json!("passes");
        } else if scenario == "changed_coverage" {
            repaired["coverage"][0]["requirement_id"] = json!("replacement");
        }
        reply(connection, &body, &repaired)?;
        let result = fixture.finish()?;
        assert_eq!(
            result["state"],
            if matches!(scenario, "repair" | "large_draft") {
                "verified"
            } else {
                "unverified"
            },
            "{result}"
        );
    }
    Ok(())
}

#[test]
fn admitted_work_waits_for_the_command_before_verification() -> Result<(), Failure> {
    let mut fixture = Fixture::start()?;
    if (fixture.call)("permissions.list", Value::Null)?["host"] != true {
        assert!(std::env::var_os("REXY_TEST_HOST_CONFINEMENT").is_none());
        return Ok(());
    }
    fixture.edit(false)?;
    let (review, body, first) = fixture.review_during_edit()?;
    reply(review, &body, &plan(&first))?;
    let (connection, worker, projection) = fixture.next()?;
    assert!(work_state(&projection)?.get("task_qualification").is_none());
    let command =
        json!({"name":"workspace.command","arguments":{"argv":["false"],"preview":false}});
    write_fixture_reply(
        connection,
        &worker,
        &json!({"finish":"turn_tools","calls":[command]}),
    )?;
    wait_for_first_run_end(&mut fixture.call)?;
    let waiting = (fixture.call)("session.events", json!({"session":"shared","after":0}))?;
    let pending = &waiting["commands"][0];
    assert_eq!(pending["state"], "pending");
    let states = collect_task_updates(&mut fixture.call)?;
    let admitted = states.last().ok_or("Missing accepted goal")?;
    assert!(admitted["goal_id"].is_number());
    assert_eq!(admitted["state"], "working");
    (fixture.call)(
        "command.decide",
        json!({"session":"shared","id":pending["id"],"snapshot":pending["snapshot"],"decision":"reject"}),
    )?;
    let verified = fixture.finish()?;
    assert_eq!(verified["goal_id"], admitted["goal_id"]);
    assert_eq!(verified["state"], "verified");
    assert_eq!(verified["attempt"], 1);
    Ok(())
}
