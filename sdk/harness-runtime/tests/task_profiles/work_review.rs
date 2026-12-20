use super::{enqueue, response, Fixture, Probe, TestResult, SESSION};
use harness_runtime::{
    gateway::{Capability, Gateway},
    model::{
        self,
        routing::ToolProfile,
        task_profile::TaskProfile,
        work_review::{Disposition, ReviewCheck, WorkReview},
        Content, Request, Response,
    },
    worker::{ContextOptions, Limits, Outcome, ProviderRoute, RunOptions, Worker},
};
use harness_store::{EventKind, Store};
use serde_json::{json, Value};

const EDIT: Capability<'static> = Capability {
    name: "workspace.edit",
    version: "1",
};

fn plan(evidence: Option<i64>) -> Response {
    let review = evidence.map(|sequence| WorkReview {
        coverage: vec![ReviewCheck {
            status: Some(Disposition::Done),
            requirement: 0,
            checked: true,
            evidence: vec![sequence],
            note: "Observed edit".into(),
        }],
        structure: vec![],
        source_reads: vec![],
        quality: None,
    });
    let calls = if review.is_none() {
        vec![model::TurnProposal {
            name: EDIT.name.into(),
            arguments: json!({}),
        }]
    } else {
        vec![]
    };
    response(Content::Work {
        progress: model::WorkProgress {
            updates: Vec::new(),
            focus: None,
            goal_change: None,
            goal_source: None,
            objective: "Make edit".into(),
            findings: vec![],
            next_step: "Check edit".into(),
            intent: Some(model::WorkIntent {
                milestones: vec![],
                profile: TaskProfile::Feature,
                steps: vec!["Edit".into(), "Check".into()],
                acceptance: vec!["Edit saved".into()],
                constraints: vec![],
                review: review.map(Box::new),
            }),
        },
        calls,
    })
}

fn check_repair_instruction(text: &str, source: i64) -> TestResult {
    let diagnostic: Value = serde_json::from_str(text)?;
    let detail = diagnostic["detail"]
        .as_str()
        .ok_or("missing repair detail")?;
    for fragment in [
        "requirement 0",
        "message",
        "tool_result",
        "update_plan",
        &format!("#{source}"),
    ] {
        assert!(detail.contains(fragment), "{detail}");
    }
    assert_eq!(diagnostic["retrying"], true);
    Ok(())
}

fn exercise_repair(correct: bool) -> TestResult {
    let root = tempfile::tempdir()?;
    let mut store = Store::open(root.path().join("session.sqlite"))?;
    store.open_session(SESSION, "owner")?;
    store.pin_session_tools(SESSION, "owner", &[EDIT])?;
    enqueue(&mut store, "edit", b"Make the edit", 1)?;
    let mut gateway = Gateway::new();
    gateway.register_turn_tool(Fixture(EDIT))?;

    let mut turn = 0;
    let mut delivered = None;
    let mut provider = Probe(|request: &Request| {
        turn += 1;
        assert!(turn <= 5, "repair limit exceeded");
        let sequence = |kind| {
            request
                .messages
                .iter()
                .find(|item| item.kind == kind)
                .map(|item| item.sequence)
        };
        match turn {
            1 => plan(None),
            2 => plan(sequence("message")),
            4 => {
                delivered = request
                    .messages
                    .iter()
                    .find(|item| item.kind == "work_review_required")
                    .map(|item| item.text.clone());
                plan(sequence(if correct { "tool_result" } else { "message" }))
            }
            _ => response(Content::Reply {
                text: "Done".into(),
            }),
        }
    });
    let worker = Worker::new(Limits::default())?.with_continuous_context();
    let outcome = worker.run_next_with_provider_route(
        &mut store,
        |store, lease, _| {
            store.import_inbox(lease, 2)?;
            let source = store
                .latest_user_message(SESSION)?
                .map(|(sequence, _)| sequence);
            Ok(ProviderRoute {
                provider: &mut provider,
                source,
                tools: ToolProfile::Change,
                requires_plan: true,
            })
        },
        &mut gateway,
        &|| 2,
        RunOptions {
            finalizer: None,
            stopping: &|| false,
            on_draft: None,
        },
        ContextOptions::default(),
        |_, _| Ok(()),
    )?;
    assert_eq!(turn, 5);
    let (source, _) = store
        .latest_user_message(SESSION)?
        .ok_or("missing user message")?;
    check_repair_instruction(&delivered.ok_or("no diagnostic delivered")?, source)?;
    let diagnostics: Vec<_> = store
        .events(SESSION, 0)?
        .into_iter()
        .filter(|event| event.kind == EventKind::WorkReviewRequired)
        .collect();
    if correct {
        assert_eq!(outcome, Outcome::Finished);
        assert_eq!(diagnostics.len(), 1);
    } else {
        assert_eq!(outcome, Outcome::Suspended("work_review_required"));
        assert_eq!(diagnostics.len(), 2);
        let terminal: Value =
            serde_json::from_slice(&store.payload(&diagnostics[1].payload_digest)?)?;
        assert_eq!(terminal["retrying"], false);
    }
    Ok(())
}

#[test]
fn saved_message_reference_can_be_repaired_with_the_edit_result() -> TestResult {
    exercise_repair(true)
}

#[test]
fn repeated_message_reference_stops_after_one_repair() -> TestResult {
    exercise_repair(false)
}

fn incomplete_review(next: &str, blocked: bool) -> Response {
    let mut result = plan(Some(1));
    if let Content::Work { progress, .. } = &mut result.content {
        progress.next_step = next.into();
        if let Some(review) = progress.intent.as_mut().and_then(|i| i.review.as_mut()) {
            let check = &mut review.coverage[0];
            check.checked = false;
            check.evidence.clear();
            check.status = blocked.then_some(Disposition::Blocked);
            check.note = if blocked {
                "Waiting for repository access"
            } else {
                "More work remains"
            }
            .into();
        }
    }
    result
}

#[test]
fn ordinary_work_continues_an_open_review_but_can_report_a_blocker() -> TestResult {
    for (next, blocked, expected_turns) in [
        ("Implement remaining change", false, 6),
        ("", false, 6),
        ("", true, 3),
    ] {
        let root = tempfile::tempdir()?;
        let mut store = Store::open(root.path().join("session.sqlite"))?;
        store.open_session(SESSION, "owner")?;
        store.pin_session_tools(SESSION, "owner", &[EDIT])?;
        enqueue(
            &mut store,
            "continue",
            b"Continue until all tasks are done",
            1,
        )?;
        let mut gateway = Gateway::new();
        gateway.set_host_status(json!({"workspace_mode":"work"}));
        gateway.register_turn_tool(Fixture(EDIT))?;
        let mut turn = 0;
        let mut provider = Probe(|request: &Request| {
            turn += 1;
            match turn {
                1 => plan(None),
                2 => incomplete_review(next, blocked),
                4 => {
                    assert!(request
                        .messages
                        .iter()
                        .any(|message| message.kind == "work_review_required"
                            && message.text.contains("next_step")));
                    plan(None)
                }
                5 => plan(
                    request
                        .messages
                        .iter()
                        .rev()
                        .find(|message| message.kind == "tool_result")
                        .map(|m| m.sequence),
                ),
                _ => response(Content::Reply {
                    text: "Report".into(),
                }),
            }
        });
        let worker = Worker::new(Limits::default())?.with_continuous_context();
        assert_eq!(
            worker.run_next(&mut store, &mut provider, &mut gateway, &|| 2)?,
            Outcome::Finished
        );
        assert_eq!(turn, expected_turns);
    }
    Ok(())
}
