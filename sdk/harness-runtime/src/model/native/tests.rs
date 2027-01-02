use super::{conversation, prompt, Catalog, Conversation, NativeCall, NativeMessage, NativeReply};
use crate::model::{
    task_profile::TaskProfile, Content, Message, Proposal, Request, Selection, ToolDefinition,
    TurnProposal, TurnToolDefinition, SCHEMA,
};
use serde_json::{json, Value};

const MCP_TOOL: &str = "mcp.github.search_issues.0123456789ab";

fn message(sequence: i64, kind: &str, text: &str) -> Message {
    Message {
        sequence,
        kind: kind.to_owned(),
        goal_id: None,
        text: text.to_owned(),
        truncated: false,
        action_id: None,
        action_state: None,
    }
}

fn intent(sequence: i64, action: &str, tool: &str, arguments: &str) -> Message {
    Message {
        action_id: Some(action.to_owned()),
        ..message(
            sequence,
            "tool_intent",
            &json!({"name": tool, "arguments": arguments}).to_string(),
        )
    }
}

fn intent_in_turn(sequence: i64, action: &str, tool: &str, arguments: &str, turn: i64) -> Message {
    Message {
        action_id: Some(action.to_owned()),
        ..message(
            sequence,
            "tool_intent",
            &json!({"name": tool, "arguments": arguments, "turn_input_sequence": turn}).to_string(),
        )
    }
}

fn result(sequence: i64, action: &str, text: &str) -> Message {
    Message {
        action_id: Some(action.to_owned()),
        action_state: Some("succeeded".to_owned()),
        ..message(sequence, "tool_result", text)
    }
}

fn turn_tool(name: &str) -> TurnToolDefinition {
    TurnToolDefinition {
        name: name.to_owned(),
        version: "1".to_owned(),
        description: format!("Runs {name}."),
        arguments: json!({"type": "object", "properties": {"path": {"type": "string"}}}),
        deferred: false,
        program_deferred: false,
    }
}

fn request(messages: Vec<Message>) -> Request {
    Request {
        schema: SCHEMA,
        session: "session-1".to_owned(),
        selection: Selection {
            provider: "p".to_owned(),
            model: "m".to_owned(),
            reasoning_effort: None,
        },
        messages,
        tools: Vec::new(),
        turn_tools: vec![turn_tool("workspace.read"), turn_tool(MCP_TOOL)],
        memory: Vec::new(),
        max_output_tokens: 1,
        images: std::collections::BTreeMap::new(),
        response_cache: None,
    }
}

fn state(text: &Value) -> Message {
    message(0, "work_state", &text.to_string())
}

fn call(id: &str, name: &str, arguments: &Value) -> NativeCall {
    NativeCall {
        id: id.to_owned(),
        name: name.to_owned(),
        arguments: arguments.to_string(),
    }
}

fn reply(calls: Vec<NativeCall>) -> NativeReply {
    NativeReply {
        text: String::new(),
        calls,
    }
}

fn tool_names(catalog: &Catalog) -> Vec<&str> {
    catalog
        .definitions()
        .iter()
        .map(|tool| tool.name.as_str())
        .collect()
}

#[test]
fn turn_tools_render_in_request_order_after_the_offered_controls() {
    let plain = Catalog::of(&request(Vec::new()));
    assert_eq!(
        tool_names(&plain),
        ["workspace_read", "mcp_github_search_issues_0123456789ab"]
    );
    let work = request(vec![state(&json!({
        "goal_proposals_available": true,
        "task_rules_available": true,
        "host_owned_verification": false,
        "task_profile_source": 3,
    }))]);
    assert_eq!(
        tool_names(&Catalog::of(&work)),
        [
            "propose_goal",
            "propose_task",
            "request_user_input",
            "select_task_profile",
            "update_plan",
            "workspace_read",
            "mcp_github_search_issues_0123456789ab",
        ]
    );
    let host_owned = request(vec![state(&json!({
        "goal_proposals_available": false,
        "task_rules_available": false,
        "host_owned_verification": true,
        "task_profile": {"profile": "feature"},
        "task_profile_source": 3,
    }))]);
    let names = tool_names(&Catalog::of(&host_owned)).join(" ");
    assert!(names.contains("update_plan") && names.contains("request_user_input"));
    assert!(!names.contains("propose") && !names.contains("select_task_profile"));
    let verification_off = request(vec![state(&json!({"goal_proposals_available": false}))]);
    let names = tool_names(&Catalog::of(&verification_off)).join(" ");
    assert!(!names.contains("propose_task") && !names.contains("select_task_profile"));
}

#[test]
fn a_deferred_tool_is_not_listed_but_its_call_still_reaches_the_worker() {
    let mut asked = request(Vec::new());
    asked.turn_tools[1].deferred = true;
    let catalog = Catalog::of(&asked);
    assert_eq!(tool_names(&catalog), ["workspace_read"]);
    let parsed = catalog.parse(reply(vec![call(
        "c1",
        "mcp_github_search_issues_0123456789ab",
        &json!({}),
    )]));
    assert_eq!(
        parsed.map_err(|error| error.code),
        Ok(Content::TurnTools {
            calls: vec![TurnProposal {
                name: MCP_TOOL.to_owned(),
                arguments: json!({}),
            }]
        })
    );
}

#[test]
fn loading_a_deferred_tool_appends_it_without_moving_the_earlier_tools() {
    let mut before = request(Vec::new());
    before.turn_tools = vec![turn_tool("workspace.read"), turn_tool("workspace.list")];
    before.turn_tools.push(TurnToolDefinition {
        deferred: true,
        ..turn_tool(MCP_TOOL)
    });
    let mut after = before.clone();
    after.turn_tools[2].deferred = false;
    let first = Catalog::of(&before);
    let second = Catalog::of(&after);
    assert_eq!(
        tool_names(&second),
        [
            "workspace_read",
            "workspace_list",
            "mcp_github_search_issues_0123456789ab"
        ]
    );
    assert_eq!(first.definitions(), &second.definitions()[..2]);
}

#[test]
fn names_round_trip_and_unknown_names_are_rejected() {
    let catalog = Catalog::of(&request(Vec::new()));
    let native = catalog.native_name(None, MCP_TOOL);
    assert_eq!(native, "mcp_github_search_issues_0123456789ab");
    let content = catalog.parse(reply(vec![call("c1", &native, &json!({"path": "x"}))]));
    assert_eq!(
        content.map_err(|error| error.code),
        Ok(Content::TurnTools {
            calls: vec![TurnProposal {
                name: MCP_TOOL.to_owned(),
                arguments: json!({"path": "x"}),
            }]
        })
    );
    for forged in ["workspace.read", "shell", "update_plan"] {
        let parsed = catalog.parse(reply(vec![call("c1", forged, &json!({}))]));
        assert_eq!(
            parsed.map_err(|error| error.code),
            Err("provider_output_shape"),
            "{forged}"
        );
    }
}

#[test]
fn colliding_and_overlong_names_stay_distinct_and_valid() {
    let long = format!("workspace.{}", "x".repeat(80));
    let mut asked = request(Vec::new());
    asked.turn_tools = vec![
        turn_tool("a.b"),
        turn_tool("a_b"),
        turn_tool(&long),
        turn_tool("update_plan"),
    ];
    let catalog = Catalog::of(&asked);
    let names = tool_names(&catalog);
    let mut unique = names.clone();
    unique.sort_unstable();
    unique.dedup();
    assert_eq!(unique.len(), 4);
    assert!(names.iter().all(|name| {
        (1..=64).contains(&name.len())
            && name
                .bytes()
                .all(|byte| byte.is_ascii_alphanumeric() || byte == b'_' || byte == b'-')
    }));
    for original in ["a.b", "a_b", long.as_str(), "update_plan"] {
        let native = catalog.native_name(None, original);
        let parsed = catalog.parse(reply(vec![call("c", &native, &json!({}))]));
        assert_eq!(
            parsed.map_err(|error| error.code),
            Ok(Content::TurnTools {
                calls: vec![TurnProposal {
                    name: original.to_owned(),
                    arguments: json!({}),
                }]
            })
        );
    }
}

#[test]
fn goal_tools_carry_their_goal_in_the_native_name() {
    let mut asked = request(Vec::new());
    asked.turn_tools.clear();
    asked.tools = vec![ToolDefinition {
        goal_id: 12,
        name: "workspace.read".to_owned(),
        version: "1".to_owned(),
        description: "Read.".to_owned(),
        arguments: json!({"type": "object"}),
    }];
    let catalog = Catalog::of(&asked);
    assert_eq!(tool_names(&catalog), ["g12__workspace_read"]);
    let content = catalog.parse(reply(vec![call("c", "g12__workspace_read", &json!({}))]));
    assert_eq!(
        content.map_err(|error| error.code),
        Ok(Content::Tools {
            calls: vec![Proposal {
                goal_id: 12,
                name: "workspace.read".to_owned(),
                arguments: json!({}),
            }]
        })
    );
}

fn paired_history() -> Vec<Message> {
    vec![
        message(1, "message", "Read the README"),
        intent_in_turn(3, "act-1", "workspace.read", r#"{"path":"README.md"}"#, 2),
        result(4, "act-1", "# Rexy"),
        intent_in_turn(5, "act/2", MCP_TOOL, r#"{"path":"x"}"#, 2),
        result(6, "act/2", "issues"),
        message(7, "message", "Thanks"),
    ]
}

#[test]
fn intent_and_result_pairs_render_as_native_calls_and_results() -> Result<(), String> {
    let asked = request(paired_history());
    let Conversation { stable, tail } = conversation(&asked, &Catalog::of(&asked));
    assert!(tail.is_empty());
    let [NativeMessage::User(first), NativeMessage::Assistant {
        text: None, calls, ..
    }, NativeMessage::ToolResult {
        call_id: first_id,
        text: first_text,
    }, NativeMessage::ToolResult {
        call_id: second_id,
        text: second_text,
    }, NativeMessage::User(last)] = stable.as_slice()
    else {
        return Err(format!("unexpected rendering: {stable:?}"));
    };
    assert!(first.starts_with("[#1 message]"));
    assert!(last.starts_with("[#7 message]"));
    assert_eq!(calls.len(), 2);
    assert_eq!(calls[0].name, "workspace_read");
    assert_eq!(calls[0].arguments, r#"{"path":"README.md"}"#);
    assert_eq!(calls[1].name, "mcp_github_search_issues_0123456789ab");
    assert_eq!(&calls[0].id, first_id);
    assert_eq!(&calls[1].id, second_id);
    assert_eq!(
        (first_text.as_str(), second_text.as_str()),
        ("[#4 tool_result]\n# Rexy", "[#6 tool_result]\nissues")
    );
    assert!(calls[1]
        .id
        .bytes()
        .all(|byte| byte.is_ascii_alphanumeric() || byte == b'_' || byte == b'-'));
    assert!(calls[1].id.len() <= 40);
    Ok(())
}

#[test]
fn operator_commands_render_as_context_instead_of_assistant_calls() -> Result<(), String> {
    let mut command = intent(1, "operator:1", "workspace.command", "{}");
    command.text =
        serde_json::json!({"origin":"operator","name":"workspace.command","arguments":"{}"})
            .to_string();
    let asked = request(vec![
        command,
        result(2, "operator:1", "manual output"),
        message(3, "message", "Explain it"),
    ]);
    let Conversation { stable, .. } = conversation(&asked, &Catalog::of(&asked));
    let mut context = String::new();
    for entry in stable {
        let NativeMessage::User(text) = entry else {
            return Err(format!("unexpected role for operator history: {entry:?}"));
        };
        context.push_str(&text);
    }
    assert!(context.contains("operator"));
    assert!(context.contains("manual output"));
    assert!(context.contains("Explain it"));
    Ok(())
}

#[test]
fn a_broken_pair_renders_as_tagged_text_not_as_a_native_call() {
    let mut truncated = intent(9, "act-4", "workspace.read", r#"{"path":"a"#);
    truncated.truncated = true;
    let asked = request(vec![
        message(1, "message", "go"),
        intent(3, "act-1", "workspace.read", "{}"),
        result(4, "act-2", "orphan result"),
        result(5, "act-4", "result for a clipped intent"),
        truncated,
        intent(6, "act-3", "workspace.read", "{}"),
        result(7, "act-3", "complete"),
    ]);
    let Conversation { stable, .. } = conversation(&asked, &Catalog::of(&asked));
    let calls: Vec<_> = stable
        .iter()
        .flat_map(|message| match message {
            NativeMessage::Assistant { calls, .. } => calls.iter().collect(),
            _ => Vec::new(),
        })
        .collect();
    assert_eq!(calls.len(), 1, "{stable:?}");
    assert_eq!(calls[0].arguments, "{}");
    let results = stable
        .iter()
        .filter(|message| matches!(message, NativeMessage::ToolResult { .. }))
        .count();
    assert_eq!(results, 1);
    let text: String = stable
        .iter()
        .filter_map(|message| match message {
            NativeMessage::User(text) => Some(text.as_str()),
            _ => None,
        })
        .collect();
    assert!(text.contains("<rexy:tool_intent sequence=\"3\""));
    assert!(text.contains("orphan result"));
    assert!(text.contains("result for a clipped intent"));
    assert!(!text.contains("complete"));
}

#[test]
fn every_native_call_is_followed_by_its_result() {
    let asked = request(paired_history());
    let Conversation { stable, .. } = conversation(&asked, &Catalog::of(&asked));
    let mut pending: Vec<String> = Vec::new();
    for message in &stable {
        match message {
            NativeMessage::Assistant { calls, .. } => {
                assert!(pending.is_empty());
                pending.extend(calls.iter().map(|call| call.id.clone()));
            }
            NativeMessage::ToolResult { call_id, .. } => {
                assert_eq!(pending.first(), Some(call_id));
                pending.remove(0);
            }
            NativeMessage::User(_) | NativeMessage::Illustrated { .. } => {
                assert!(pending.is_empty());
            }
        }
    }
    assert!(pending.is_empty());
}

#[test]
fn work_state_and_notes_follow_the_stable_conversation() {
    let reply_record = json!({"content": {"finish": "reply", "text": "hi"}}).to_string();
    let asked = request(vec![
        state(&json!({"goal_proposals_available": false})),
        message(1, "message", "hello"),
        message(2, "model_output", &reply_record),
        message(3, "tool_history", "history"),
        message(4, "message", "again"),
    ]);
    let Conversation { stable, tail } = conversation(&asked, &Catalog::of(&asked));
    assert_eq!(stable.len(), 3);
    assert!(
        matches!(&stable[1], NativeMessage::Assistant { text: Some(text), .. } if text == "hi")
    );
    assert_eq!(tail.len(), 2);
    assert!(tail[0].starts_with("<rexy:tool_history"));
    assert!(tail[1].starts_with("<rexy:work_state"));
}

#[test]
fn the_cached_prefix_is_identical_across_consecutive_turns() {
    let first_turn = request(vec![
        state(&json!({"goal_proposals_available": false, "progress": {"objective": "a"}})),
        message(1, "message", "Read the README"),
    ]);
    let second_turn = request(vec![
        state(&json!({"goal_proposals_available": false, "progress": {"objective": "b"}})),
        message(1, "message", "Read the README"),
        intent(3, "act-1", "workspace.read", r#"{"path":"README.md"}"#),
        result(4, "act-1", "# Rexy"),
    ]);
    let (first_catalog, second_catalog) = (Catalog::of(&first_turn), Catalog::of(&second_turn));
    assert_eq!(first_catalog.definitions(), second_catalog.definitions());
    assert_eq!(
        prompt::system(prompt::BASE, &first_turn),
        prompt::system(prompt::BASE, &second_turn)
    );
    let first = conversation(&first_turn, &first_catalog);
    let second = conversation(&second_turn, &second_catalog);
    assert_ne!(first.tail, second.tail);
    assert_eq!(second.stable[..first.stable.len()], first.stable[..]);
}

#[test]
fn appending_another_tool_turn_does_not_reopen_the_completed_batch() {
    let first = request(vec![
        message(1, "message", "Read the README"),
        intent(3, "act-1", "workspace.read", r#"{"path":"README.md"}"#),
        result(4, "act-1", "# Rexy"),
    ]);
    let mut second = first.clone();
    second.messages.extend([
        intent(7, "act-2", "workspace.read", r#"{"path":"Cargo.toml"}"#),
        result(8, "act-2", "[workspace]"),
    ]);

    let before = conversation(&first, &Catalog::of(&first));
    let after = conversation(&second, &Catalog::of(&second));
    assert!(
        after.stable.starts_with(&before.stable),
        "{:?}",
        after.stable
    );
    assert_eq!(after.stable.len(), before.stable.len() + 2);
}

#[test]
fn a_new_turn_keeps_parallel_and_sequential_calls_in_their_original_batches() {
    let first = request(vec![
        message(1, "message", "Work"),
        intent_in_turn(3, "act-1", "workspace.read", "{}", 2),
        result(4, "act-1", "first"),
        intent_in_turn(5, "act-2", "workspace.read", "{}", 2),
        result(6, "act-2", "second"),
    ]);
    let mut second = first.clone();
    second.messages.extend([
        intent_in_turn(9, "act-3", "workspace.read", "{}", 7),
        intent_in_turn(10, "act-4", "workspace.read", "{}", 7),
        result(11, "act-3", "third"),
        result(12, "act-4", "fourth"),
    ]);
    let before = conversation(&first, &Catalog::of(&first));
    let after = conversation(&second, &Catalog::of(&second));
    assert!(after.stable.starts_with(&before.stable));
    assert_eq!(before.stable.len(), 4);
    assert_eq!(after.stable.len(), 7);
    for index in [1, 4] {
        assert!(
            matches!(&after.stable[index], NativeMessage::Assistant { calls, .. } if calls.len() == 2)
        );
    }
}

#[test]
fn an_old_checkpoint_keeps_parallel_calls_together_and_new_turns_separate() {
    let first = request(vec![
        message(1, "message", "Work"),
        intent(3, "act-1", "workspace.read", "{}"),
        intent(4, "act-2", "workspace.read", "{}"),
        result(5, "act-1", "first"),
        result(6, "act-2", "second"),
    ]);
    let mut second = first.clone();
    second.messages.extend([
        intent_in_turn(9, "act-3", "workspace.read", "{}", 7),
        result(10, "act-3", "third"),
    ]);
    let before = conversation(&first, &Catalog::of(&first));
    let after = conversation(&second, &Catalog::of(&second));
    assert!(after.stable.starts_with(&before.stable));
    assert_eq!(before.stable.len(), 4);
    assert_eq!(after.stable.len(), 6);
}
#[test]
fn control_tools_map_to_their_finishes() {
    let asked = request(vec![state(&json!({
        "goal_proposals_available": true,
        "task_rules_available": true,
        "host_owned_verification": false,
        "task_profile_source": 5,
    }))]);
    let catalog = Catalog::of(&asked);
    let single = |name: &str, arguments: Value| {
        catalog
            .parse(reply(vec![call("c", name, &arguments)]))
            .map_err(|error| error.code)
    };
    assert_eq!(
        single(
            "request_user_input",
            json!({"text": "Need a path", "prerequisite": "path", "missing_tool": "workspace.command"})
        ),
        Ok(Content::Waiting {
            text: "Need a path".to_owned(),
            prerequisite: "path".to_owned(),
            missing_tool: Some("workspace.command".to_owned()),
        })
    );
    assert_eq!(
        single("propose_goal", json!({"source_sequence": 5})),
        Ok(Content::GoalRequest { source_sequence: 5 })
    );
    assert_eq!(
        single(
            "select_task_profile",
            json!({"source_sequence": 5, "profile": "bug_fix"})
        ),
        Ok(Content::TaskProfile {
            source_sequence: 5,
            profile: TaskProfile::BugFix,
        })
    );
    assert_eq!(
        single(
            "propose_task",
            json!({"source_sequence": 5, "rules": [{"condition": "c"}]})
        ),
        Ok(Content::TaskRequest {
            source_sequence: 5,
            rules: json!([{"condition": "c"}]),
            coverage: Vec::new(),
        })
    );
    assert_eq!(
        single("propose_goal", json!({"source_sequence": 5, "extra": 1})),
        Err("provider_output_shape")
    );
}

#[test]
fn a_turn_ending_control_call_wins_over_ordinary_calls() {
    let asked = request(vec![state(&json!({"goal_proposals_available": true}))]);
    let catalog = Catalog::of(&asked);
    let content = catalog.parse(reply(vec![
        call("a", "workspace_read", &json!({})),
        call("b", "propose_goal", &json!({"source_sequence": 2})),
    ]));
    assert_eq!(
        content.map_err(|error| error.code),
        Ok(Content::GoalRequest { source_sequence: 2 })
    );
}

#[test]
fn update_plan_combines_with_calls_and_degrades_to_a_reply_without_them() -> Result<(), String> {
    let asked = request(vec![state(&json!({"goal_proposals_available": false}))]);
    let catalog = Catalog::of(&asked);
    let plan =
        json!({"objective": "o", "findings": [{"sequence": 4, "note": "n"}], "next_step": "s"});
    let with_call = catalog.parse(reply(vec![
        call("a", "update_plan", &plan),
        call("b", "workspace_read", &json!({"path": "x"})),
    ]));
    let Ok(Content::Work { progress, calls }) = with_call else {
        return Err("expected work".to_owned());
    };
    assert_eq!(progress.findings[0].sequence, 4);
    assert_eq!(calls.len(), 1);
    let mut proposed = plan.clone();
    proposed["goal_change"] = json!({"proposed":true});
    proposed["intent"] =
        json!({"profile":"feature", "steps":["Build","Check"],"acceptance":["Works","Tests pass"]});
    let proposal = catalog.parse(NativeReply {
        text: "Here is the proposed plan".to_owned(),
        calls: vec![call("p", "update_plan", &proposed)],
    });
    assert!(
        matches!(proposal, Ok(Content::Work {progress,..}) if progress.goal_change.as_deref().is_some_and(|c|c.proposed))
    );
    let alone = catalog.parse(NativeReply {
        text: "Here is the answer".to_owned(),
        calls: vec![call("a", "update_plan", &plan)],
    });
    assert_eq!(
        alone.map_err(|error| error.code),
        Ok(Content::Reply {
            text: "Here is the answer".to_owned()
        })
    );
    Ok(())
}

#[test]
fn text_without_calls_is_a_reply_and_commentary_with_calls_is_separate() {
    let catalog = Catalog::of(&request(Vec::new()));
    let text = catalog.parse(NativeReply {
        text: "Done.".to_owned(),
        calls: Vec::new(),
    });
    assert_eq!(
        text.map_err(|error| error.code),
        Ok(Content::Reply {
            text: "Done.".to_owned()
        })
    );
    let mut update = crate::model::ModelUpdate::default();
    let commentary = catalog.parse_with_update(
        NativeReply {
            text: "Let me look.".to_owned(),
            calls: vec![call("a", "workspace_read", &json!({}))],
        },
        &mut update,
    );
    assert_eq!(update.commentary, "Let me look.");
    assert!(matches!(commentary, Ok(Content::TurnTools { .. })));
    assert_eq!(
        catalog
            .parse(NativeReply::default())
            .map_err(|error| error.code),
        Err("provider_output_shape")
    );
}

#[test]
fn the_system_prompt_has_no_envelope_and_follows_the_verification_state() {
    let mut off = request(vec![state(
        &json!({"goal_proposals_available": false, "host": {"workspace_mode": "work"}}),
    )]);
    off.turn_tools.push(turn_tool("workspace.edit"));
    let off_text = prompt::system(prompt::BASE, &off);
    assert!(off_text.contains("give a short public update alongside the first tool call"));
    assert!(!off_text.contains("\"finish\""));
    assert!(!off_text.contains("task_request") && !off_text.contains("propose_task"));
    assert!(off_text.contains("Before replying after making a development change"));
    let mut proposing = request(vec![state(&json!({
        "goal_proposals_available": true, "task_rules_available": true,
        "host_owned_verification": false,
    }))]);
    proposing.turn_tools.push(turn_tool("workspace.edit"));
    assert!(prompt::system(prompt::BASE, &proposing).contains("propose_task"));
    let mut host_owned = request(vec![state(&json!({
        "goal_proposals_available": true, "task_rules_available": false,
        "host_owned_verification": true,
    }))]);
    host_owned.turn_tools.push(turn_tool("workspace.edit"));
    let host_text = prompt::system(prompt::BASE, &host_owned);
    assert!(host_text.contains("update_plan") && !host_text.contains("select_task_profile"));
    let planning = request(vec![state(&json!({"host": {"workspace_mode": "plan"}}))]);
    let planning_text = prompt::system(prompt::BASE, &planning);
    assert!(planning_text.contains("Plan mode:"));
    assert!(!planning_text.contains("Before replying after making a development change"));
}

#[test]
fn an_empty_request_still_has_a_message_to_send() {
    let mut empty = request(Vec::new());
    empty.turn_tools.clear();
    let rendered = conversation(&empty, &Catalog::of(&empty));
    assert_eq!(rendered.stable.len(), 1);
}

#[test]
fn plain_work_supplies_code_intent_without_independent_verification() {
    let mut asked = request(vec![state(&json!({"host":{"workspace_mode":"work"}}))]);
    asked.turn_tools.push(turn_tool("workspace.edit"));
    let plain = prompt::system(prompt::BASE, &asked);
    assert!(plain.contains("Code with Intent (v4)"));
    assert!(plain.contains("Use the project's established quality checks"));
    assert!(plain.contains("Apply these requirements while writing each change"));
    assert!(!plain.contains("read all changed handwritten source"));
    assert!(!plain.contains("review.source_reads"));
    assert!(!plain.contains("review.quality"));
    for language_specific in ["Go:", "Rust:", "gofmt", "Clippy", "40 statements"] {
        assert!(!plain.contains(language_specific), "{language_specific}");
    }
    assert!(!plain.contains("propose_task"));
    asked.messages = vec![state(&json!({"host":{"workspace_mode":"read_only"}}))];
    let read_only = prompt::system(prompt::BASE, &asked);
    assert!(!read_only.contains("Code with Intent (v4)"));
}

#[test]
fn discovering_an_edit_tool_adds_development_guidance_and_preserves_reply_style() {
    let reply_style =
        "For a simple question or narrow follow-up, one to three sentences is usually enough.";
    let mut asked = request(vec![state(&json!({"host":{"workspace_mode":"work"}}))]);
    let mut edit = turn_tool("workspace.edit");
    edit.deferred = true;
    asked.turn_tools.push(edit);
    let inspection = prompt::system(prompt::BASE, &asked);
    assert!(!inspection.contains("Code with Intent"));
    assert!(!inspection.contains("Before replying after making a development change"));
    assert!(inspection.contains("Match investigation depth"));
    assert!(inspection.contains(reply_style));

    if let Some(tool) = asked.turn_tools.last_mut() {
        tool.deferred = false;
    }
    let development = prompt::system(prompt::BASE, &asked);
    assert!(development.contains("Code with Intent"));
    assert!(development.contains(reply_style));
    assert!(development.contains("failed edits"));
    assert!(development.contains("fixture"));
    assert!(development.contains("change of approach"));
    assert!(!inspection.contains("failed edits"));
}

#[test]
fn commit_and_pull_request_drafts_use_the_same_defaults_in_each_workspace_mode() {
    for mode in ["read_only", "plan", "work"] {
        let mut asked = request(vec![
            state(&json!({"host":{"workspace_mode":mode}})),
            message(1, "message", "Draft a commit message and a pull request."),
        ]);
        if mode == "work" {
            asked.turn_tools.push(turn_tool("workspace.command"));
        }
        let instructions = prompt::system(prompt::BASE, &asked);
        for rule in [
            "Conventional Commits 1.0.0",
            "Add a commit body only",
            "Follow the naming conventions and structure of existing pull requests",
            "Otherwise, use the Conventional Commits structure",
            "Focus the pull request description on why the change was made",
            "what should be possible as a result",
            "Include technical details only when they help explain that intent",
            "Do not invent motivations, constraints or causes",
            "Do not add a heading for the description",
            "Do not list changed files or validation results",
        ] {
            assert!(instructions.contains(rule), "{mode} is missing {rule}");
        }
    }
}

#[test]
fn summarization_has_its_own_role_and_no_callable_tools() {
    let asked = request(vec![
        state(&json!({"host":{"workspace_mode":"work"}})),
        message(1, "context_summary_request", "Summarize the history"),
    ]);
    assert!(Catalog::of(&asked).definitions().is_empty());
    let instructions = prompt::system(prompt::BASE, &asked);
    assert!(instructions.contains("Return summary text only"));
    assert!(!instructions.contains("Conventional Commits"));
    assert!(!instructions.contains("workspace.apply_patch"));
}

#[test]
fn prompt_digest_tracks_composed_policy_and_not_progress() {
    use crate::model::wire;
    let mut asked = request(vec![state(&json!({"host":{"workspace_mode":"work"}}))]);
    let inspection = wire::prompt_revision(prompt::BASE, &asked);
    asked.messages = vec![state(
        &json!({"host":{"workspace_mode":"work"},"progress":{"objective":"next"}}),
    )];
    assert_eq!(inspection, wire::prompt_revision(prompt::BASE, &asked));
    asked.turn_tools.push(turn_tool("workspace.edit"));
    let development = wire::prompt_revision(prompt::BASE, &asked);
    assert_ne!(inspection, development);
    assert_eq!(development.len(), 64);
    assert_ne!(
        development,
        wire::prompt_revision("Different host instructions", &asked)
    );
}

#[test]
fn program_guidance_requires_an_offered_tool_and_keeps_the_mode() {
    for mode in ["read_only", "plan", "work"] {
        let mut asked = request(vec![state(&json!({"host":{"workspace_mode":mode}}))]);
        let mut tool = turn_tool("tools.execute");
        tool.deferred = true;
        asked.turn_tools.push(tool);
        let before = prompt::system(prompt::BASE, &asked);
        assert!(!before.contains("tools_execute"));
        if let Some(program) = asked.turn_tools.last_mut() {
            program.deferred = false;
        }
        let after = prompt::system(prompt::BASE, &asked);
        assert!(after.contains("Choose tools_execute"));
        assert!(after.contains("Split large scans"));
        assert!(!after.contains("Do the full scan inside one Lua call"));
        assert!(after.contains("Use direct tools for simple lookups"));
        assert_eq!(
            before.split("## Mode").nth(1),
            after.split("## Mode").nth(1)
        );
    }
}

#[test]
fn a_saved_decision_preserves_the_authorized_tool_catalog() {
    let host = json!({"workspace_mode":"work"});
    let mut request = request(vec![state(&json!({"host":host}))]);
    request.turn_tools.extend([
        turn_tool("workspace.apply_patch"),
        turn_tool("workspace.search"),
        turn_tool("workspace.list"),
        turn_tool("tools.execute"),
    ]);
    let initial = Catalog::of(&request);
    for phase in ["implement", "investigate", "review"] {
        request.messages.push(state(&json!({
            "host":host,
            "continuation":{"memory":{"phase":phase,"decision":"Follow the link","question":""}}
        })));
        let catalog = Catalog::of(&request);
        assert_eq!(catalog.definitions(), initial.definitions());
        assert!(catalog
            .definitions()
            .iter()
            .any(|tool| { tool.name == catalog.native_name(None, "workspace.read") }));
    }
}

#[test]
fn a_validation_blocker_cannot_close_outstanding_implementation() -> Result<(), String> {
    let asked = request(vec![state(&json!({"roadmap":{"source":1}}))]);
    let catalog = Catalog::of(&asked);
    for (remaining, expected) in [
        (None, "in_progress"),
        (Some("Implement isolation"), "in_progress"),
        (Some(""), "blocked"),
    ] {
        let mut item = json!({"id":3,"status":"blocked","note":"GPU unavailable","evidence":[19]});
        if let Some(text) = remaining {
            item["remaining_work"] = json!(text);
        }
        let result = catalog.parse(reply(vec![call(
            "p",
            "update_plan",
            &json!({"updates":[item]}),
        )]));
        let Ok(Content::Work { progress, .. }) = result else {
            return Err("lost blocked task".into());
        };
        let change = &json!(progress)["updates"][0];
        assert_eq!(change["status"], expected);
        assert_eq!(change["id"], 3);
        assert_eq!(change["evidence"], json!([19]));
        let note = change["note"].as_str().ok_or("note")?;
        assert!(note.contains("GPU unavailable"));
        assert!(note.contains(remaining.unwrap_or("remaining_work")));
    }
    Ok(())
}

#[test]
fn task_updates_need_no_plan_copy_and_survive_accompanying_text() -> Result<(), String> {
    let asked = request(vec![state(&json!({"roadmap":{"source":1}}))]);
    let catalog = Catalog::of(&asked);
    let mut change = json!({"updates":[{"id":2,"status":"done","note":"Restart passed","evidence":[19],"remaining_work":""}]});
    let result = catalog.parse(NativeReply {
        text: "The restart passed.".into(),
        calls: vec![call("p", "update_plan", &change)],
    });
    let Ok(Content::Work { progress, .. }) = result else {
        return Err("discarded task change".into());
    };
    change["updates"][0]
        .as_object_mut()
        .ok_or("missing change")?
        .remove("remaining_work");
    assert_eq!(json!(progress)["updates"], change["updates"]);
    for gap in [None, Some("Run the missing upgrade check")] {
        if let Some(action) = gap {
            change["updates"][0]["remaining_work"] = json!(action);
        }
        let Ok(Content::Work { progress, .. }) =
            catalog.parse(reply(vec![call("p", "update_plan", &change)]))
        else {
            return Err("lost incomplete review".into());
        };
        let saved = json!(progress);
        assert_eq!(saved["updates"][0]["status"], "in_progress");
        assert_eq!(saved["updates"][0]["evidence"], json!([19]));
        assert!(saved["updates"][0]["note"]
            .as_str()
            .is_some_and(|text| text.contains(gap.unwrap_or("remaining_work"))));
    }
    let tool = catalog
        .definitions()
        .iter()
        .find(|t| t.name == "update_plan");
    assert!(tool.is_some_and(|t| {
        let properties = &t.parameters["properties"];
        properties["updates"].is_object()
            && properties["intent"]["properties"].get("review").is_none()
    }));
    Ok(())
}

#[test]
fn focus_can_change_without_repeating_the_objective_or_task_status() -> Result<(), String> {
    let asked = request(vec![state(&json!({"roadmap":{"source":1}}))]);
    let catalog = Catalog::of(&asked);
    let focus = json!({"task":2,"decision":"Use the existing worker"});
    let change = json!({"goal_source":1,"focus":focus,"next_step":"Check the worker"});
    let result = catalog.parse(NativeReply {
        text: "Checking the worker.".into(),
        calls: vec![
            call("p", "update_plan", &change),
            call("r", "workspace_read", &json!({"path":"worker.rs"})),
        ],
    });
    let Ok(Content::Work { progress, calls }) = result else {
        return Err("rejected a focus update".into());
    };
    assert_eq!(progress.focus.as_ref().map(|f| f.task), Some(2));
    assert_eq!(progress.goal_source, Some(1));
    assert_eq!(progress.next_step, "Check the worker");
    assert!(progress.updates.is_empty());
    assert_eq!(calls.len(), 1);
    let local = catalog.parse(NativeReply {
        text: "Checking the worker.".into(),
        calls: vec![call("p", "update_plan", &json!({"focus":focus}))],
    });
    assert!(matches!(local, Ok(Content::Work { .. })));
    for invalid in [json!({}), json!({"focus":{}}), json!({"unknown":1})] {
        assert!(catalog
            .parse(reply(vec![call("p", "update_plan", &invalid)]))
            .is_err());
    }
    Ok(())
}

#[test]
fn desktop_capabilities_follow_the_chat_and_project_permissions() {
    let mut chat = request(vec![state(
        &json!({"host":{"workspace_mode":"plan","desktop":"no_project"}}),
    )]);
    chat.turn_tools.clear();
    assert!(Catalog::of(&chat).definitions().is_empty());
    let instructions = prompt::system(prompt::BASE, &chat);
    assert!(instructions.contains("Avoid emoji") && instructions.contains("Comparison:"));
    assert!(instructions.contains("No project") && instructions.contains("+ → Files"));
    assert!(!instructions.contains("request_user_input") && !instructions.contains("update_plan"));
    assert!(!instructions.contains("Work mode") && !instructions.contains("Plan mode:"));

    for (mode, expected) in [
        ("plan", "Read only"),
        ("review", "Ask before editing"),
        ("edit_files", "Edit files"),
    ] {
        let project = request(vec![state(
            &json!({"host":{"workspace_mode":mode,"desktop":"project"}}),
        )]);
        let text = prompt::system(prompt::BASE, &project);
        assert!(text.contains(expected));
        assert!(text.contains("unchanged_reads"));
        assert!(!text.contains("Code Mode"));
        assert!(!text.contains("skill.load") && !text.contains("tool_search"));
        assert!(text.contains("Avoid emoji") && text.contains("flowchart TD"));
        assert!(!text.contains("Plan mode:") && !text.contains("Work mode"));
        assert!(!text.contains("No project"));
        assert!(tool_names(&Catalog::of(&project)).contains(&"workspace_read"));
    }
}

#[test]
fn desktop_tool_descriptions_keep_the_same_routes_and_argument_contracts() {
    let mut project = request(vec![state(
        &json!({"host":{"workspace_mode":"plan","desktop":"project"}}),
    )]);
    project.turn_tools.push(turn_tool("tools.execute"));
    assert!(prompt::system(prompt::BASE, &project).contains("## Code Mode"));
    let mut terminal = project.clone();
    terminal.messages = vec![state(&json!({"host":{"workspace_mode":"plan"}}))];
    let full = Catalog::of(&terminal);
    let concise = Catalog::of(&project);
    assert_eq!(tool_names(&full), tool_names(&concise));
    for (before, after) in full.definitions().iter().zip(concise.definitions()) {
        assert_eq!(before.parameters, after.parameters);
        if after.name == "update_plan" {
            assert!(after.description.len() < before.description.len() / 2);
        }
    }
    let text = prompt::system(prompt::BASE, &project);
    assert!(text.contains("explicit safe Lua") && text.contains("rexy.rows"));
}
