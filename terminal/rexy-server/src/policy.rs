//! Operator hooks from `init.lua` that can refuse tool calls.
//!
//! A hook can only narrow what the gateway already allows. It runs in the
//! restricted Lua runner with no capabilities, and any failure refuses the call.

use harness_runtime::gateway::{Gateway, TurnContext};
use rexy_server::lua_runner::{self, Access, NoCapabilities, Request, Runner};
use serde_json::{json, Value};
use std::{
    fmt, io,
    path::{Path, PathBuf},
    time::{Duration, Instant},
};

/// Hook names `init.lua` may define in its `hooks` table.
pub(crate) const HOOKS: [&str; 1] = ["tool_call"];
const COMMAND: &str = "workspace.command";
const MAX_TIME: Duration = Duration::from_secs(2);
/// Refusal code when a hook gives no decision.
pub(crate) const UNAVAILABLE: &str = "operator_policy_unavailable";

/// Configuration files whose `hooks.tool_call` runs before every tool call.
#[derive(Clone, Default)]
pub(crate) struct Hooks {
    scripts: Vec<Script>,
}

#[derive(Clone)]
struct Script {
    path: PathBuf,
    name: String,
    source: String,
}

/// What a hook decided about one call.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Decision {
    Allow,
    Deny,
    Review,
}

/// Why a hook gave no decision. Any of these refuses the call.
#[derive(Debug)]
pub(crate) enum Problem {
    /// The runner reported an error, such as a Lua error or a missed deadline.
    Failed(lua_runner::Failure),
    /// The hook returned something other than nil, "allow", "deny", or "review".
    Unexpected(Value),
}

/// One configuration file's answer about a call.
pub(crate) struct Verdict<'a> {
    pub(crate) file: &'a Path,
    pub(crate) decision: Result<Decision, Problem>,
}

impl fmt::Display for Decision {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str(match self {
            Self::Allow => "allow",
            Self::Deny => "deny",
            Self::Review => "review",
        })
    }
}

impl fmt::Display for Problem {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Failed(lua_runner::Failure::Script(error)) => write!(formatter, "{error}"),
            Self::Failed(failure) => write!(formatter, "{}", failure.code()),
            Self::Unexpected(value) => write!(
                formatter,
                r#"returned {value}; return nil, "allow", "deny", or "review""#
            ),
        }
    }
}

// A provider response can arrive after the operator has corrected the task.
// Check both sides of inbox import before dispatch, including parallel reads.
// A deferred follow-up is excluded until the current request has settled.
fn check_direction(context: &TurnContext<'_>) -> Option<&'static str> {
    let store = context.store();
    let latest = store.latest_user_message(context.session);
    let pending = store.user_message_pending(context.session);
    let (Ok(latest), Ok(pending)) = (latest, pending) else {
        return Some("direction_check_unavailable");
    };
    if pending || latest.is_some_and(|(sequence, _)| sequence > context.input_sequence) {
        return Some("superseded_by_new_instruction");
    }
    None
}

impl Hooks {
    /// Adds the hooks defined by one configuration file.
    pub(crate) fn add(&mut self, path: &Path, source: String) {
        self.scripts.push(Script {
            path: path.to_owned(),
            name: path
                .file_name()
                .map_or_else(|| "init.lua".into(), |name| name.to_string_lossy().into()),
            source,
        });
    }

    /// Adds hooks from a later configuration file. Each file's hooks still run.
    pub(crate) fn extend(&mut self, other: Self) {
        self.scripts.extend(other.scripts);
    }

    pub(crate) fn is_empty(&self) -> bool {
        self.scripts.is_empty()
    }

    /// Makes the gateway consult the hooks before every turn action.
    ///
    /// # Errors
    ///
    /// Returns an error if the runner path cannot be resolved.
    pub(crate) fn install(
        self,
        gateway: &mut Gateway<'_>,
        desktop: bool,
        mut delegation: crate::delegation::Gate,
    ) -> io::Result<()> {
        let runner = (!self.scripts.is_empty())
            .then(Runner::installed)
            .transpose()?;
        gateway.set_turn_policy(move |context, tool, arguments| {
            runner
                .as_ref()
                .and_then(|runner| self.refusal(runner, context, tool, arguments))
                .or_else(|| {
                    if desktop {
                        check_direction(context)
                    } else {
                        None
                    }
                })
                .or_else(|| delegation.refusal(context, tool, arguments))
        });
        Ok(())
    }

    /// Runs every hook on one call and reports each answer, for `rexy hooks check`.
    pub(crate) fn explain(
        &self,
        runner: &Runner,
        tool: &str,
        arguments: &Value,
    ) -> Vec<Verdict<'_>> {
        let call = json!({"tool": tool, "arguments": arguments});
        self.scripts
            .iter()
            .map(|script| Verdict {
                file: &script.path,
                decision: script.evaluate(runner, &call, Instant::now() + MAX_TIME, &|| false),
            })
            .collect()
    }

    fn refusal(
        &self,
        runner: &Runner,
        context: &TurnContext<'_>,
        tool: &str,
        arguments: &Value,
    ) -> Option<&'static str> {
        let call = json!({"tool": tool, "arguments": arguments});
        let remaining = u64::try_from(context.deadline_ms.saturating_sub(crate::now_ms())).ok()?;
        let deadline = Instant::now() + Duration::from_millis(remaining).min(MAX_TIME);
        self.scripts.iter().find_map(|script| {
            match script.evaluate(runner, &call, deadline, &|| context.pause_requested()) {
                Ok(decision) => refusal(decision, tool, arguments),
                Err(problem) => {
                    // Operators debug with `rexy hooks check`; the server log keeps the text.
                    eprintln!("Rexy hook in {}: {problem}", script.path.display());
                    Some(UNAVAILABLE)
                }
            }
        })
    }
}

impl Script {
    fn evaluate(
        &self,
        runner: &Runner,
        call: &Value,
        deadline: Instant,
        cancelled: &dyn Fn() -> bool,
    ) -> Result<Decision, Problem> {
        let report = runner.run(
            &Request {
                schema: lua_runner::SCHEMA,
                name: self.name.clone(),
                source: self.source.clone(),
                function: vec!["hooks".into(), "tool_call".into()],
                argument: call.clone(),
            },
            &mut Access {
                granted: &[],
                capabilities: &mut NoCapabilities,
                deadline,
                cancelled,
            },
        );
        match report.outcome.map_err(Problem::Failed)? {
            Value::Null => Ok(Decision::Allow),
            Value::String(text) if text == "allow" => Ok(Decision::Allow),
            Value::String(text) if text == "deny" => Ok(Decision::Deny),
            Value::String(text) if text == "review" => Ok(Decision::Review),
            other => Err(Problem::Unexpected(other)),
        }
    }
}

/// Turns a decision into a refusal code. Review only changes a command that
/// would otherwise run without the user's approval, and refuses any other tool.
pub(crate) fn refusal(decision: Decision, tool: &str, arguments: &Value) -> Option<&'static str> {
    match decision {
        Decision::Allow => None,
        Decision::Review if tool == COMMAND => (arguments.get("preview")
            == Some(&Value::Bool(false)))
        .then_some("operator_review_required"),
        Decision::Deny | Decision::Review => Some("operator_policy_denied"),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn review_refuses_only_commands_that_skip_approval() {
        let automatic = json!({"argv": ["make"], "preview": false});
        let previewed = json!({"argv": ["make"], "preview": true});
        assert_eq!(
            refusal(Decision::Review, COMMAND, &automatic),
            Some("operator_review_required")
        );
        assert_eq!(refusal(Decision::Review, COMMAND, &previewed), None);
        assert_eq!(
            refusal(Decision::Review, COMMAND, &json!({"argv": ["make"]})),
            None
        );
        assert_eq!(
            refusal(Decision::Review, "workspace.read", &json!({})),
            Some("operator_policy_denied")
        );
        assert_eq!(refusal(Decision::Allow, COMMAND, &automatic), None);
        assert_eq!(
            refusal(Decision::Deny, "workspace.read", &json!({})),
            Some("operator_policy_denied")
        );
    }
}
