//! Control tools: native calls that stand for the harness's special finishes.

use super::NativeTool;
use crate::model::{
    task_profile::{CoverageItem, TaskProfile},
    wire, Content, Error, Request, WorkProgress,
};
use serde::Deserialize;
use serde_json::{json, Value};

pub(super) const UPDATE_PLAN: &str = "update_plan";
pub(super) const REQUEST_USER_INPUT: &str = "request_user_input";
pub(super) const PROPOSE_GOAL: &str = "propose_goal";
pub(super) const SELECT_TASK_PROFILE: &str = "select_task_profile";
pub(super) const PROPOSE_TASK: &str = "propose_task";

/// Every control tool name, which ordinary tools may not take.
pub(super) const NAMES: [&str; 5] = [
    UPDATE_PLAN,
    REQUEST_USER_INPUT,
    PROPOSE_GOAL,
    SELECT_TASK_PROFILE,
    PROPOSE_TASK,
];

/// The control tools a request can use, decided from the host's work state.
pub(super) fn offered(request: &Request) -> Vec<NativeTool> {
    let Some(state) = wire::work_state(request) else {
        return Vec::new();
    };
    // A standalone conversation asks follow-up questions as ordinary replies.
    if state["host"]["desktop"] == "no_project" {
        return Vec::new();
    }
    let present = |key: &str| state.get(key).is_some_and(|value| !value.is_null());
    let host_owned = state["host_owned_verification"] == true;
    let desktop = state["host"]["desktop"] == "project" && !host_owned;
    let mut tools = Vec::new();
    if !request.turn_tools.is_empty() {
        tools.push(update_plan(host_owned, desktop));
    }
    tools.push(request_user_input());
    if state["goal_proposals_available"] == true {
        tools.push(propose_goal());
    }
    if state["task_profile_source"].is_i64() && !present("task_profile") {
        tools.push(select_task_profile());
    }
    if state["task_rules_available"] == true && !host_owned {
        tools.push(propose_task());
    }
    tools
}

fn tool(name: &str, description: String, parameters: Value) -> NativeTool {
    NativeTool {
        name: name.to_owned(),
        description,
        parameters,
    }
}

fn task_focus() -> Value {
    json!({
        "type":"object", "additionalProperties":false,
        "description":"Include the task ID for next_step when several tasks remain. Attach useful findings or decisions to that task. Questions and decisions are optional. Continue with the next useful tool in the same response.",
        "properties":{
            "task":{"type":"integer","minimum":0,"description":"Stable roadmap task ID, for the next action."},
            "question":{"type":"string"},
            "decision":{"type":"string"}
        },
        "required":["task"]
    })
}

fn update_plan(host_owned: bool, desktop: bool) -> NativeTool {
    let ids = json!({"type":"array","items":{"type":"integer","minimum":0}});
    let intent = if host_owned {
        "Include an intent with the first useful step of substantial work."
    } else {
        "For substantial implementation, create an intent once with the profile, steps and observable outcomes."
    };
    // Desktop projects cannot run commands or check out repositories.
    // Keep the same plan schema and evidence requirements on both hosts.
    let description = if desktop {
        "For substantial work create intent with steps and outcomes. Separate implementation from external checks. Update only changed tasks by ID before switching. Use focus for the next task. Continue independent work. Only the user may change scope. For discussion set proposed and wait for approval. Skip status questions.".to_owned()
    } else {
        format!(
            "Create a plan or update only the tasks that changed. {intent} \
             Separate implementation from checks that depend on hardware, credentials or deployment. \
             For done, tie each claim to the original result that demonstrates it. A local build cannot prove a fresh checkout. For that check cite both checkout receipts from a direct local git clone . DEST and a build or test with directory=DEST. Never overwrite an existing destination. \
             Use one acceptance outcome per task. Add outcomes only for new work. \
             For done and blocked tasks always specify remaining_work. Continue independent work. \
             For a continuation set goal_source to the roadmap source. For new work omit it. \
             Before switching tasks, record the previous task's result in updates, using its saved ID. \
             Use focus for the next task and its working notes. Send changes with useful calls or before a final reply. \
             Omitted tasks keep their state. Only the user can change scope. Quote their instruction for first, defer, remove or restore. \
             For discussion set goal_change.proposed and wait for approval. Skip status questions and unrelated requests."
        )
    };
    tool(
        UPDATE_PLAN,
        description,
        json!({
            "type": "object",
            "properties": {
                "objective": {"type": "string", "description": "The overall outcome requested by the user."},
                "updates": {
                    "type":"array", "description":"One entry per changed task. Never repeat the plan to report progress.",
                    "items":{
                        "type":"object","additionalProperties":false,
                        "properties":{
                            "id":{"type":"integer","minimum":0,"description":"Stable roadmap task ID."},
                            "status":{"type":"string","enum":["pending","in_progress","done","blocked","needs_decision"]},
                            "note":{"type":"string","description":"What changed or the specific blocker or decision."},
                            "remaining_work":{"type":"string","description":"Required for done and blocked. Compare each part of the task outcome with the cited results. Give the next action for any gap. Use an empty string only if the results cover the whole outcome or the blocker prevents every remaining action."},
                            "evidence":{"type":"array","items":{"type":"integer"},"description":"For done, cite successful original tool_result sequences. Commands require confirmed exit 0. A lookup or a running command is insufficient."}
                        },
                        "required":["id","status","note"]
                    }
                },
                "focus": task_focus(),
                "goal_source": {"type":"integer","description":"Original work_state.roadmap.source for a continuation the user requested. Omit for new work."},
                "goal_change": {
                    "type":"object","additionalProperties":false,
                    "properties":{
                        "proposed":{"type":"boolean","description":"Plan or revise for discussion only. Include ordered steps and outcomes."},
                        "instruction":{"type":"string","description":"For revisions quote the current user's scope instruction exactly."},
                        "first":ids, "defer":ids, "remove":ids, "restore":ids
                    }
                },
                "findings": {
                    "type": "array",
                    "items": {
                        "type": "object",
                        "properties": {
                            "sequence": {"type": "integer", "description": "Sequence of the saved tool result."},
                            "note": {"type": "string", "description": "Short note about that result."}
                        },
                        "required": ["sequence", "note"],
                        "additionalProperties": false
                    }
                },
                "next_step": {"type": "string", "description": "The next authorized action. Continue it before replying. Omit when no action remains."},
                "intent": {
                    "type": "object",
                    "properties": {
                        "profile": {"type": "string", "enum": profiles()},
                        "constraints": {"type": "array", "items": {"type": "string"}},
                        "milestones": {"type":"array","items":{"type":"string"},"description":"One milestone name per acceptance outcome in matching order. Repeat the name for tasks in the same milestone."},
                        "steps": {"type": "array", "items": {"type": "string"}, "description": "Ordered implementation and validation steps"},
                        "acceptance": {"type": "array", "items": {"type": "string"}, "description": "Observable outcomes to add. The host assigns stable task IDs."}
                    },
                    "required": ["profile"],
                    "additionalProperties": false
                }
            },
            "additionalProperties": false
        }),
    )
}

fn request_user_input() -> NativeTool {
    tool(
        REQUEST_USER_INPUT,
        "End the turn to ask the user for what you need: a decision, permission, input, or a tool \
         that is unavailable. Use it only when a prerequisite blocks all remaining useful work; \
         further inspection cannot replace missing authority, capability or evidence. Write text \
         for the user with the concrete request. Other calls in the same response are ignored."
            .to_owned(),
        json!({
            "type": "object",
            "properties": {
                "text": {"type": "string", "description": "Explanation and request for the user."},
                "prerequisite": {"type": "string", "description": "The outstanding prerequisite."},
                "missing_tool": {"type": "string", "description": "Name of the unavailable tool. Omit when the need is user input or a decision."}
            },
            "required": ["text", "prerequisite"],
            "additionalProperties": false
        }),
    )
}

fn propose_goal() -> NativeTool {
    tool(
        PROPOSE_GOAL,
        "End the turn by asking the host to consider a saved user message as a goal. Only a message \
         that explicitly authorizes the work can be proposed. The host decides whether to admit it. \
         Other calls in the same response are ignored."
            .to_owned(),
        json!({
            "type": "object",
            "properties": {
                "source_sequence": {"type": "integer", "description": "Sequence of the authorizing user message, as shown in its [#n] header."}
            },
            "required": ["source_sequence"],
            "additionalProperties": false
        }),
    )
}

fn select_task_profile() -> NativeTool {
    tool(
        SELECT_TASK_PROFILE,
        "Select the built-in instruction profile for a substantial workspace task, before using \
         other tools. Use research for investigation, bug_fix for correcting a defect, feature for \
         extending existing code, new_application for building a new application, \
         standards_implementation for implementing a referenced specification, refactoring for \
         behavior-preserving structural changes, or review for evaluating existing work. A profile \
         grants no permission. Skip it for a simple answer or a trivial edit. Other calls in the \
         same response are ignored."
            .to_owned(),
        json!({
            "type": "object",
            "properties": {
                "source_sequence": {"type": "integer", "description": "The task_profile_source advertised in work_state."},
                "profile": {"type": "string", "enum": profiles()}
            },
            "required": ["source_sequence", "profile"],
            "additionalProperties": false
        }),
    )
}

fn propose_task() -> NativeTool {
    tool(
        PROPOSE_TASK,
        "End the turn by proposing observable rules that qualify the outcome of the latest user \
         request before you change the workspace. Follow work_state.task_rule_schema for every \
         rule. For new_application and standards_implementation profiles include coverage that \
         maps each material requirement family to the zero-based positions of the rules that \
         exercise it. The host reviews the rules separately. Other calls in the same response are \
         ignored."
            .to_owned(),
        json!({
            "type": "object",
            "properties": {
                "source_sequence": {"type": "integer", "description": "Sequence of the latest user message."},
                "rules": {"type": "array", "items": {"type": "object"}},
                "coverage": {
                    "type": "array",
                    "items": {
                        "type": "object",
                        "properties": {
                            "requirement_id": {"type": "string"},
                            "requirement": {"type": "string"},
                            "reference_sequence": {"type": "integer"},
                            "reference": {"type": "string"},
                            "excerpt": {"type": "string"},
                            "rule_indices": {"type": "array", "items": {"type": "integer"}}
                        },
                        "required": ["requirement", "reference_sequence", "reference", "rule_indices"],
                        "additionalProperties": false
                    }
                }
            },
            "required": ["source_sequence", "rules"],
            "additionalProperties": false
        }),
    )
}

fn profiles() -> Vec<Value> {
    [
        TaskProfile::Research,
        TaskProfile::BugFix,
        TaskProfile::Feature,
        TaskProfile::NewApplication,
        TaskProfile::StandardsImplementation,
        TaskProfile::Refactoring,
        TaskProfile::Review,
    ]
    .into_iter()
    .filter_map(|profile| serde_json::to_value(profile).ok())
    .collect()
}

/// A control tool that ends the turn in place of ordinary calls.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(super) enum Ending {
    Waiting,
    Goal,
    Profile,
    Task,
}

/// Which control tool a native name stands for.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(super) enum Control {
    Plan,
    Ending(Ending),
}

impl Control {
    pub(super) fn named(name: &str) -> Option<Self> {
        Some(match name {
            UPDATE_PLAN => Self::Plan,
            REQUEST_USER_INPUT => Self::Ending(Ending::Waiting),
            PROPOSE_GOAL => Self::Ending(Ending::Goal),
            SELECT_TASK_PROFILE => Self::Ending(Ending::Profile),
            PROPOSE_TASK => Self::Ending(Ending::Task),
            _ => return None,
        })
    }
}

fn shape() -> Error {
    Error::new("provider_output_shape")
}

fn decode<T: for<'de> Deserialize<'de>>(arguments: Value) -> Result<T, Error> {
    serde_json::from_value(arguments).map_err(|_| shape())
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Waiting {
    text: String,
    prerequisite: String,
    #[serde(default)]
    missing_tool: Option<String>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Goal {
    source_sequence: i64,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Profile {
    source_sequence: i64,
    profile: TaskProfile,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Task {
    source_sequence: i64,
    rules: Value,
    #[serde(default)]
    coverage: Vec<CoverageItem>,
}

/// Maps the arguments of a turn-ending control call to its finish.
pub(super) fn ending(kind: Ending, arguments: Value) -> Result<Content, Error> {
    Ok(match kind {
        Ending::Waiting => {
            let waiting: Waiting = decode(arguments)?;
            Content::Waiting {
                text: waiting.text,
                prerequisite: waiting.prerequisite,
                missing_tool: waiting.missing_tool,
            }
        }
        Ending::Goal => Content::GoalRequest {
            source_sequence: decode::<Goal>(arguments)?.source_sequence,
        },
        Ending::Profile => {
            let profile: Profile = decode(arguments)?;
            Content::TaskProfile {
                source_sequence: profile.source_sequence,
                profile: profile.profile,
            }
        }
        Ending::Task => {
            let task: Task = decode(arguments)?;
            Content::TaskRequest {
                source_sequence: task.source_sequence,
                rules: task.rules,
                coverage: task.coverage,
            }
        }
    })
}

/// Reads the arguments of `update_plan` as working notes.
pub(super) fn progress(mut arguments: Value) -> Result<WorkProgress, Error> {
    if arguments.as_object().is_some_and(serde_json::Map::is_empty) {
        return Err(shape());
    }
    if let Some(updates) = arguments.get_mut("updates").and_then(Value::as_array_mut) {
        for update in updates {
            assess_remaining_work(update)?;
        }
    }
    decode(arguments)
}

/// Normalize new native reports before saving them. Previously saved roadmaps
/// keep their original interpretation, including genuine external blockers.
fn assess_remaining_work(update: &mut Value) -> Result<(), Error> {
    let fields = update.as_object_mut().ok_or_else(shape)?;
    let remaining = fields
        .remove("remaining_work")
        .map(decode::<String>)
        .transpose()?;
    let done = matches!(update["status"].as_str(), Some("done" | "completed"));
    if !done && update["status"] != "blocked" {
        return Ok(());
    }
    let next = match remaining.as_deref() {
        Some("") => return Ok(()),
        Some(action) if !action.trim().is_empty() => action.trim(),
        _ if done => "Compare each part of the outcome with the cited results. Set remaining_work to empty only for full coverage.",
        _ => "Review this blocker. Specify remaining_work, empty only if no independent work remains.",
    };
    let note = update["note"]
        .as_str()
        .filter(|s| !s.trim().is_empty())
        .ok_or_else(shape)?;
    let next = next.chars().take(180).collect::<String>();
    update["note"] = json!(format!("{next} | {note}"));
    update["status"] = json!("in_progress");
    Ok(())
}
