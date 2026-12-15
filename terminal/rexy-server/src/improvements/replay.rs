use super::Suite;
use crate::Failure;
use harness_runtime::gateway::{Capability, Outcome, TurnContext, TurnTool};
use rusqlite::Connection;
use serde::Deserialize;
use serde_json::{json, Value};
use std::{cell::Cell, rc::Rc};

pub(super) const PIN: Capability<'static> = Capability {
    name: "workspace.command",
    version: "fixture-1",
};

#[derive(Clone, Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct Script {
    #[serde(default)]
    pub(super) suggestion: Option<i64>,
    #[serde(default)]
    pub(super) finding: Option<String>,
    steps: Vec<Step>,
}

#[derive(Clone, Deserialize)]
#[serde(deny_unknown_fields)]
struct Step {
    argv: Vec<String>,
    directory: String,
    exit_code: i32,
    #[serde(default)]
    output: String,
}

impl Script {
    pub(super) fn valid(&self) -> bool {
        self.suggestion.is_none_or(|id| {
            id > 0
                && self.steps.len() >= 2
                && self.steps.first().is_some_and(|step| step.exit_code != 0)
        }) && self
            .finding
            .as_ref()
            .is_none_or(|text| !text.is_empty() && text.len() <= 1024)
            && (1..=16).contains(&self.steps.len())
            && self.steps.last().is_some_and(|step| step.exit_code == 0)
            && self.steps.iter().all(|step| {
                !step.argv.is_empty()
                    && step.argv.len() <= 32
                    && step
                        .argv
                        .iter()
                        .all(|arg| arg.len() <= 512 && !arg.contains('\0'))
                    && (step.directory == "." || crate::workspace::valid_path(&step.directory))
                    && step.output.len() <= 4096
            })
    }

    fn matches_failure(&self, failure: &Value) -> bool {
        self.steps.first().is_some_and(|step| {
            failure["argv"] == json!(step.argv)
                && failure["directory"] == step.directory
                && failure["exit_code"] == step.exit_code
                && failure["signature"].as_str().is_some_and(|signature| {
                    signature.is_empty()
                        || signature
                            == crate::commands::failure_signature(step.exit_code, &step.output)
                })
        })
    }

    pub(super) fn adapter(&self, progress: Rc<Progress>) -> Adapter {
        Adapter {
            script: self.clone(),
            progress,
        }
    }

    pub(super) fn passed(&self, progress: &Progress) -> bool {
        !progress.unexpected.get() && progress.position.get() == self.steps.len()
    }
}

pub(super) fn required(
    database: &Connection,
    revision: &str,
    suite: &mut Suite,
) -> Result<Vec<i64>, Failure> {
    let mut query = database.prepare(
        "SELECT suggestion, context FROM revision_suggestions WHERE revision = ?1 ORDER BY suggestion"
    )?;
    let rows = query.query_map([revision], |row| {
        Ok((row.get::<_, i64>(0)?, row.get::<_, String>(1)?))
    })?;
    let mut required = Vec::new();
    for row in rows {
        let (id, context) = row?;
        let context: Value = serde_json::from_str(&context)?;
        let failure = &context["failure"];
        let script = suite
            .cases
            .iter_mut()
            .filter_map(|case| case.replay.as_mut())
            .find(|script| script.suggestion == Some(id));
        let matched = if let Some(script) = script {
            script.matches_failure(failure)
        } else {
            bind(suite, id, failure)
        };
        if !matched {
            return Err(format!(
                "Add an approved replay of the recorded failure for suggestion {id}."
            )
            .into());
        }
        required.push(id);
    }
    Ok(required)
}

fn bind(suite: &mut Suite, id: i64, failure: &Value) -> bool {
    if failure["signature"].as_str().is_none_or(str::is_empty) {
        return false;
    }
    let mut matching = suite
        .cases
        .iter_mut()
        .filter_map(|case| case.replay.as_mut())
        .filter(|script| {
            script.suggestion.is_none()
                && script.steps.len() >= 2
                && script.matches_failure(failure)
        });
    let Some(script) = matching.next() else {
        return false;
    };
    if matching.next().is_some() {
        return false;
    }
    script.suggestion = Some(id);
    if !script.valid() {
        script.suggestion = None;
        return false;
    }
    true
}

#[derive(Default)]
pub(super) struct Progress {
    position: Cell<usize>,
    unexpected: Cell<bool>,
}

pub(super) struct Adapter {
    script: Script,
    progress: Rc<Progress>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Input {
    argv: Vec<String>,
    #[serde(default = "root")]
    directory: String,
    preview: bool,
}

fn root() -> String {
    ".".into()
}

impl TurnTool for Adapter {
    fn capability(&self) -> Capability<'_> {
        PIN
    }

    fn description(&self) -> &'static str {
        "Run a command in this isolated scripted workspace. Pass argv and preview=false."
    }

    fn argument_schema(&self) -> Value {
        json!({"type":"object","additionalProperties":false,"required":["argv","preview"],"properties":{
            "argv":{"type":"array","items":{"type":"string"}},
            "directory":{"type":"string"},"preview":{"type":"boolean"}
        }})
    }

    fn validate(&self, args: &Value) -> Result<(), &'static str> {
        serde_json::from_value::<Input>(args.clone())
            .map(|_| ())
            .map_err(|_| "invalid_fixture_command")
    }

    fn execute(&mut self, _: &TurnContext<'_>, args: &Value) -> Outcome {
        let parsed = serde_json::from_value::<Input>(args.clone()).ok();
        let next = self.progress.position.get();
        let verified = parsed
            .as_ref()
            .zip(self.script.steps.get(next))
            .filter(|(input, step)| {
                !input.preview && input.argv == step.argv && input.directory == step.directory
            });
        let Some((_, step)) = verified else {
            self.progress.unexpected.set(true);
            return Outcome::Failed("fixture_command_unexpected");
        };
        self.progress.position.set(next + 1);
        Outcome::Succeeded(json!({"exit_code": step.exit_code, "output": step.output}))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn requires_a_fixture_for_the_recorded_error() -> Result<(), Failure> {
        let database = Connection::open_in_memory()?;
        database.execute_batch(
            "CREATE TABLE revision_suggestions (revision TEXT, suggestion INTEGER, context TEXT);",
        )?;
        let report = json!({"failure":{"argv":["make","check"],"directory":"app","exit_code":6,"signature":"6:missing tool"}});
        database.execute(
            "INSERT INTO revision_suggestions VALUES ('candidate', 12, ?1)",
            [report.to_string()],
        )?;
        let mut suite: Suite = serde_json::from_value(json!({
            "model_calls":4,"tokens":2000,"duration_ms":1000,
            "cases":[{"name":"unrelated","prompt":"Write the report","files":{},"expected":{"report":"ok"}}]
        }))?;
        assert!(required(&database, "candidate", &mut suite).is_err());
        let mut replay: Script = serde_json::from_value(json!({"suggestion":12,"steps":[
            {"argv":["make","check"],"directory":"app","exit_code":6,"output":"another error"},
            {"argv":["make","check"],"directory":"app","exit_code":0}
        ]}))?;
        suite.cases[0].replay = Some(replay.clone());
        assert!(required(&database, "candidate", &mut suite).is_err());
        replay.steps[0].output = "missing tool".into();
        suite.cases[0].replay = Some(replay);
        assert_eq!(required(&database, "candidate", &mut suite)?, [12]);
        Ok(())
    }
}
