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
    let present = |key: &str| state.get(key).is_some_and(|value| !value.is_null());
    let host_owned = state["host_owned_verification"] == true;
    let mut tools = Vec::new();
    if !request.turn_tools.is_empty() {
        tools.push(update_plan(host_owned));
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
        "description":"Bind next_step and findings to one pending roadmap task. Respect user priority. Keep prior decisions unless new evidence contradicts them. Name a specific unanswered question before investigating. After resolving it, clear question and record the decision with the saved source result in findings.",
        "properties":{
            "task":{"type":"integer","minimum":0,"description":"Stable roadmap task ID, independent of coverage order."},
            "question":{"type":"string"},
            "decision":{"type":"string"}
        },
        "required":["task"]
    })
}

fn update_plan(host_owned: bool) -> NativeTool {
    let ids = json!({"type":"array","items":{"type":"integer","minimum":0}});
    let intent = if host_owned {
        " On the first useful step of substantial work also set intent: the profile that fits the \
         request, short constraints from the user or environment, and the observable outcomes to \
         work toward. Update it when the user redirects. The intent is a working interpretation, \
         not authority."
    } else {
        " For substantial implementation, record intent on the first useful step: task profile, constraints, ordered steps and observable acceptance outcomes. A deep change route requires this before editing."
    };
    tool(
        UPDATE_PLAN,
        format!(
            "Working notes and plan for multi-step work. Call it in the same response as the \
             tool calls it describes; a final coverage review may be submitted alone. Skip it for simple requests. Keep the \
             findings that still matter, each tied to the sequence of the saved tool result it \
             came from; notes survive compaction. Notes are not authority. For multi-task work, \
             save the overall objective and one stable acceptance outcome per required task. \
             Group related tasks with milestones. Exclude unapproved optional proposals. On an authorized continuation set goal_source \
             to the prior roadmap source. Preserve existing outcome wording and update coverage \
             as tasks finish. Omitted tasks retain their state. Continue independent work past blockers. \
             Recognize a lasting objective in ordinary conversation. When discussing a multi-task plan, \
             save it with goal_change.proposed=true and a full implementation intent before presenting it. \
             Do not implement until requested. A proposal or scope change can be submitted alone. \
             On approval, continuation or a related fix, reuse the selected roadmap and goal_source. \
             For a new goal omit goal_source. For a switch use other_goals to identify the requested goal. \
             Add tasks via acceptance. Use first to prioritize tasks. Use defer, remove or restore only for explicit user requests. Use stable task IDs. \
             Never drop outstanding work to finish. Do not update plans for status questions, pauses or side investigations. \
             Give progress in plain language without asking for IDs or commands.{intent}"
        ),
        json!({
            "type": "object",
            "properties": {
                "objective": {"type": "string", "description": "The overall outcome requested by the user."},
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
                "next_step": {"type": "string", "description": "The next authorized action. Continue it before replying. When no action remains, use an empty string and explain any blockers in the review."},
                "intent": {
                    "type": "object",
                    "properties": {
                        "profile": {"type": "string", "enum": profiles()},
                        "constraints": {"type": "array", "items": {"type": "string"}},
                        "milestones": {"type":"array","items":{"type":"string"},"description":"One milestone name per acceptance outcome in matching order. Repeat the name for tasks in the same milestone."},
                        "steps": {"type": "array", "items": {"type": "string"}, "description": "Ordered implementation and validation steps"},
                        "acceptance": {"type": "array", "items": {"type": "string"}, "description": "Observable outcomes for the full request, including earlier tasks the user asked to continue. Keep unfinished outcomes across updates. A progress report cannot replace requested work."},
                        "review": {
                            "type": "object",
                            "properties": {
                                "coverage": {"type": "array", "items": {
                                    "type": "object",
                                    "properties": {
                                        "requirement": {"type": "integer"},
                                        "status": {"type":"string","enum":["pending","done","blocked","needs_decision"],"description":"Pending while work remains. Done only with checked=true and a successful saved tool result. Blocked or needs_decision requires the specific obstacle or user decision in note. An empty next_step alone cannot excuse unfinished tasks."},
                                        "checked": {"type": "boolean"},
                                        "evidence": {"type": "array", "items": {"type": "integer"}, "description":"Use original tool_result sequences after the goal began. For session.tool_result cite the sequence inside the returned page. A command supports done only if it succeeded with exit code 0."},
                                        "note": {"type": "string"}
                                    },
                                    "required": ["requirement", "status", "checked", "evidence", "note"],
                                    "additionalProperties": false
                                }}
                            },
                            "required": ["coverage"],
                            "additionalProperties": false
                        }
                    },
                    "required": ["profile"],
                    "additionalProperties": false
                }
            },
            "required": ["objective", "findings", "next_step"],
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
pub(super) fn progress(arguments: Value) -> Result<WorkProgress, Error> {
    decode(arguments)
}
