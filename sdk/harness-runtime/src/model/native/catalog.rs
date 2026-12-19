//! The tools one request offers, under native names, and the reply parser that
//! resolves those names back to harness tools.

use super::{
    controls::{self, Control},
    names, schema, NativeReply, NativeTool,
};
use crate::model::{Content, Error, ModelUpdate, Proposal, Request, TurnProposal};
use serde_json::{json, Value};
use std::collections::{HashMap, HashSet};

/// What a native tool name stands for.
#[derive(Clone, Debug, Eq, PartialEq)]
enum Route {
    Turn(String),
    Goal { goal_id: i64, name: String },
    Control(Control),
}

/// The sorted native tools of one request and the routes that parse calls to them.
#[derive(Debug)]
pub(in crate::model) struct Catalog {
    definitions: Vec<NativeTool>,
    routes: HashMap<String, Route>,
    /// Native name of each harness tool, keyed by goal and harness name.
    natives: HashMap<(Option<i64>, String), String>,
}

/// An ordinary tool before it has a native name.
struct Candidate {
    key: String,
    goal: Option<i64>,
    name: String,
    description: String,
    parameters: Value,
    /// False for a deferred tool: it keeps its native name and route but is not listed.
    offered: bool,
}

impl Catalog {
    /// Builds the catalog for a request: its turn tools, goal tools and the control
    /// tools its work state allows.
    pub(in crate::model) fn of(request: &Request) -> Self {
        let candidates = candidates(request);
        let keys: Vec<String> = candidates
            .iter()
            .map(|candidate| candidate.key.clone())
            .collect();
        let assigned = names::assign(&keys, &controls::NAMES);
        let mut definitions = controls::offered(request);
        definitions.sort_by(|left, right| left.name.cmp(&right.name));
        let mut routes: HashMap<String, Route> = definitions
            .iter()
            .filter_map(|tool| {
                Some((
                    tool.name.clone(),
                    Route::Control(Control::named(&tool.name)?),
                ))
            })
            .collect();
        let implementing = implementation_step(request);
        let mut natives = HashMap::new();
        for candidate in candidates {
            let Some(native) = assigned.get(&candidate.key) else {
                continue;
            };
            let route = match candidate.goal {
                Some(goal_id) => Route::Goal {
                    goal_id,
                    name: candidate.name.clone(),
                },
                None => Route::Turn(candidate.name.clone()),
            };
            let scan = candidate.goal.is_none()
                && matches!(
                    candidate.name.as_str(),
                    "workspace.read" | "workspace.search" | "workspace.list" | "tools.execute"
                );
            natives.insert((candidate.goal, candidate.name), native.clone());
            // Preserve native names for replay. A new task question reopens
            // discovery on the next request without changing any grants.
            if implementing && scan {
                continue;
            }
            routes.insert(native.clone(), route);
            if !candidate.offered {
                continue;
            }
            let (parameters, description) =
                schema::normalize(candidate.parameters, &candidate.description);
            definitions.push(NativeTool {
                name: native.clone(),
                description,
                parameters,
            });
        }
        if super::prompt::is_summary(request) {
            // Keep native names for faithful history rendering, but expose no
            // callable tools to the summarization model.
            definitions.clear();
            routes.clear();
        }
        Self {
            definitions,
            routes,
            natives,
        }
    }

    /// The tools to offer: the controls by name, then the request's tools in their
    /// given order. The worker orders those so that earlier tools never move when a
    /// later tool is loaded, which keeps the provider's cache of the list valid.
    pub(in crate::model) fn definitions(&self) -> &[NativeTool] {
        &self.definitions
    }

    /// The native name under which a harness tool was or would be offered.
    pub(in crate::model) fn native_name(&self, goal: Option<i64>, name: &str) -> String {
        self.natives
            .get(&(goal, name.to_owned()))
            .or_else(|| self.natives.get(&(None, name.to_owned())))
            .cloned()
            .unwrap_or_else(|| names::sanitize(name))
    }

    /// Keep narration only for accepted calls. A reply or refusal owns its text.
    pub(in crate::model) fn parse_with_update(
        &self,
        reply: NativeReply,
        update: &mut ModelUpdate,
    ) -> Result<Content, Error> {
        let mut commentary = String::new();
        if !reply.calls.is_empty() {
            ModelUpdate::append(&mut commentary, &reply.text);
        }
        let content = self.parse(reply)?;
        if matches!(
            content,
            Content::TurnTools { .. } | Content::Tools { .. } | Content::Work { .. }
        ) {
            if update.commentary.is_empty() {
                update.commentary = commentary;
            } else {
                ModelUpdate::append(&mut update.commentary, &commentary);
            }
        }
        Ok(content)
    }

    /// Maps a native reply to the content the worker handles.
    ///
    /// A turn-ending control call wins over every other call, as one finish applied
    /// to one response before. The worker handles tools independently of commentary. A call to a name the request did not offer is an invalid response.
    pub(in crate::model) fn parse(&self, reply: NativeReply) -> Result<Content, Error> {
        let mut resolved = Vec::new();
        for call in reply.calls {
            let route = self.routes.get(&call.name).ok_or_else(shape)?;
            resolved.push((route, arguments(&call.arguments)?));
        }
        if resolved.is_empty() {
            return reply_text(reply.text);
        }
        if let Some((kind, arguments)) =
            resolved.iter().find_map(|(route, arguments)| match route {
                Route::Control(Control::Ending(kind)) => Some((*kind, arguments)),
                _ => None,
            })
        {
            return controls::ending(kind, arguments.clone());
        }
        let mut progress = None;
        let mut turn = Vec::new();
        let mut goal = Vec::new();
        for (route, arguments) in resolved {
            match route {
                Route::Control(_) => {
                    progress.get_or_insert(controls::progress(arguments)?);
                }
                Route::Turn(name) => turn.push(TurnProposal {
                    name: name.clone(),
                    arguments,
                }),
                Route::Goal { goal_id, name } => goal.push(Proposal {
                    goal_id: *goal_id,
                    name: name.clone(),
                    arguments,
                }),
            }
        }
        if !goal.is_empty() {
            return if turn.is_empty() && progress.is_none() {
                Ok(Content::Tools { calls: goal })
            } else {
                Err(shape())
            };
        }
        Ok(match progress {
            // Preserve a text answer sent alongside ordinary working notes.
            Some(ref progress)
                if turn.is_empty()
                    && !reply.text.trim().is_empty()
                    && progress.goal_change.is_none()
                    && progress.goal_source.is_none()
                    && progress
                        .intent
                        .as_ref()
                        .is_none_or(|intent| intent.review.is_none() && !intent.has_plan()) =>
            {
                return reply_text(reply.text);
            }
            Some(progress) => Content::Work {
                progress,
                calls: turn,
            },
            None => Content::TurnTools { calls: turn },
        })
    }
}

fn shape() -> Error {
    Error::new("provider_output_shape")
}

fn reply_text(text: String) -> Result<Content, Error> {
    if text.trim().is_empty() {
        Err(shape())
    } else {
        Ok(Content::Reply { text })
    }
}

/// Parses call arguments, treating an empty text as no arguments.
fn arguments(text: &str) -> Result<Value, Error> {
    if text.trim().is_empty() {
        return Ok(json!({}));
    }
    serde_json::from_str(text).map_err(|_| shape())
}

fn implementation_step(request: &Request) -> bool {
    let can_act = request.turn_tools.iter().any(|tool| {
        !tool.deferred
            && matches!(
                tool.name.as_str(),
                "workspace.edit"
                    | "workspace.apply_patch"
                    | "workspace.replace"
                    | "workspace.command"
            )
    });
    can_act
        && crate::model::wire::work_state(request).is_some_and(|state| {
            let memory = &state["continuation"]["memory"];
            state["host"]["workspace_mode"] == "work"
                && memory["phase"] == "implement"
                && memory["question"] == ""
                && memory["decision"]
                    .as_str()
                    .is_some_and(|text| !text.trim().is_empty())
        })
}

fn candidates(request: &Request) -> Vec<Candidate> {
    let turn = request.turn_tools.iter().map(|tool| Candidate {
        key: tool.name.clone(),
        goal: None,
        name: tool.name.clone(),
        description: tool.description.clone(),
        parameters: tool.arguments.clone(),
        offered: !tool.deferred,
    });
    let goal = request.tools.iter().map(|tool| Candidate {
        key: format!("g{}__{}", tool.goal_id, tool.name),
        goal: Some(tool.goal_id),
        name: tool.name.clone(),
        description: format!("Goal {}: {}", tool.goal_id, tool.description),
        parameters: tool.arguments.clone(),
        offered: true,
    });
    let mut seen = HashSet::new();
    turn.chain(goal)
        .filter(|candidate| seen.insert(candidate.key.clone()))
        .collect()
}
