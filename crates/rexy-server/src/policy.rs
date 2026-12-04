//! Operator hooks from `init.lua` that can refuse tool calls.
//!
//! A hook can only narrow what the gateway already allows. It runs in the
//! restricted Lua runner with no capabilities, and any failure refuses the call.

use harness_runtime::gateway::{Gateway, TurnContext};
use rexy_server::lua_runner::{self, Access, Capabilities, Request, Runner};
use serde_json::{json, Value};
use std::{
    io,
    path::Path,
    time::{Duration, Instant},
};

/// Hook names `init.lua` may define in its `hooks` table.
pub(crate) const HOOKS: [&str; 1] = ["tool_call"];
const COMMAND: &str = "workspace.command";
const MAX_TIME: Duration = Duration::from_secs(2);

/// Configuration files whose `hooks.tool_call` runs before every tool call.
#[derive(Clone, Default)]
pub(crate) struct Hooks {
    scripts: Vec<Script>,
}

#[derive(Clone)]
struct Script {
    name: String,
    source: String,
}

/// What a hook decided about one call.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Decision {
    Allow,
    Deny,
    Review,
}

/// Hooks receive no capabilities, so every call they make is refused.
struct NoCapabilities;

impl Capabilities for NoCapabilities {
    fn call(&mut self, _capability: &str, _argument: &Value) -> Result<Value, &'static str> {
        Err("capability_not_granted")
    }
}

impl Hooks {
    /// Adds the hooks defined by one configuration file.
    pub(crate) fn add(&mut self, path: &Path, source: String) {
        self.scripts.push(Script {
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

    /// Makes the gateway consult the hooks before every turn action.
    ///
    /// # Errors
    ///
    /// Returns an error if the runner path cannot be resolved.
    pub(crate) fn install(self, gateway: &mut Gateway<'_>) -> io::Result<()> {
        if self.scripts.is_empty() {
            return Ok(());
        }
        let runner = Runner::installed()?;
        gateway.set_turn_policy(move |context, tool, arguments| {
            self.refusal(&runner, context, tool, arguments)
        });
        Ok(())
    }

    fn refusal(
        &self,
        runner: &Runner,
        context: &TurnContext<'_>,
        tool: &str,
        arguments: &Value,
    ) -> Option<&'static str> {
        let call = json!({"tool": tool, "arguments": arguments});
        self.scripts
            .iter()
            .find_map(|script| match script.decide(runner, context, &call) {
                Ok(decision) => refusal(decision, tool, arguments),
                Err(code) => Some(code),
            })
    }
}

impl Script {
    fn decide(
        &self,
        runner: &Runner,
        context: &TurnContext<'_>,
        call: &Value,
    ) -> Result<Decision, &'static str> {
        const UNAVAILABLE: &str = "operator_policy_unavailable";
        let remaining = u64::try_from(context.deadline_ms.saturating_sub(crate::now_ms()))
            .map_err(|_| UNAVAILABLE)?;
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
                deadline: Instant::now() + Duration::from_millis(remaining).min(MAX_TIME),
                cancelled: &|| context.pause_requested(),
            },
        );
        match report.outcome.map_err(|_| UNAVAILABLE)? {
            Value::Null => Ok(Decision::Allow),
            Value::String(text) if text == "allow" => Ok(Decision::Allow),
            Value::String(text) if text == "deny" => Ok(Decision::Deny),
            Value::String(text) if text == "review" => Ok(Decision::Review),
            _ => Err(UNAVAILABLE),
        }
    }
}

/// Turns a decision into a refusal code. Review only changes a command that
/// would otherwise run without the user's approval, and refuses any other tool.
fn refusal(decision: Decision, tool: &str, arguments: &Value) -> Option<&'static str> {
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
