use super::{Arguments, Ledger, PINS};
use crate::workspace::Workspace;
use harness_runtime::gateway::{Capability, Outcome, TurnContext, TurnTool};
use serde::Deserialize;
use serde_json::{json, Value};
use std::{
    cell::Cell,
    sync::Arc,
    time::{Duration, Instant},
};

pub(super) struct Propose {
    ledger: Ledger,
    workspace: Arc<Workspace>,
    enabled: bool,
}

impl Propose {
    pub(super) fn new(ledger: Ledger, workspace: Arc<Workspace>, enabled: bool) -> Self {
        Self {
            ledger,
            workspace,
            enabled,
        }
    }

    fn request(
        &mut self,
        context: &TurnContext<'_>,
        arguments: &Value,
    ) -> Result<i64, &'static str> {
        if !self.enabled {
            return Err("workspace_command_unavailable");
        }
        if let Some(id) = self
            .ledger
            .find_action(context.action_id)
            .map_err(|_| "command_storage")?
        {
            return Ok(id);
        }
        let args = Arguments::parse(arguments)?;
        let started = Instant::now();
        let next = Cell::new(started);
        let paused = Cell::new(false);
        let snapshot = self
            .workspace
            .stage(&|| {
                let now = Instant::now();
                if now >= next.get() {
                    next.set(now + Duration::from_millis(25));
                    paused.set(context.pause_requested());
                }
                paused.get()
                    || crate::now_ms() >= context.deadline_ms
                    || started.elapsed() >= Duration::from_secs(20)
            })
            .map_err(|_| "workspace_staging_failed")?;
        if args.directory != "." && !snapshot.path().join(&args.directory).is_dir() {
            return Err("command_directory_unavailable");
        }
        let binding = crate::edits::stage_edit(
            self.ledger.database(),
            context.session,
            args.edit_id,
            &snapshot,
        )
        .map_err(|_| "staged_edit_unavailable")?;
        self.ledger
            .request(context.action_id, context.session, &args, &binding)
            .map_err(|_| "command_storage")?
            .ok_or("command_request_limit")
    }
}

impl TurnTool for Propose {
    fn capability(&self) -> Capability<'_> {
        PINS[0]
    }

    fn available(&self) -> bool {
        self.enabled
    }

    fn description(&self) -> &'static str {
        "Request approval to run one command. Give the executable and each argument as separate array items. The command has a read-only workspace and no network. It runs only after the operator approves. Provide edit_id to run against that pending edit in the staged copy."
    }

    fn argument_schema(&self) -> Value {
        json!({
            "type":"object", "additionalProperties":false, "required":["argv"],
            "properties":{
                "argv":{"type":"array","minItems":1,"maxItems":24,"items":{"type":"string"}},
                "directory":{"type":"string","description":"Workspace-relative directory, or . for the root."},
                "edit_id":{"type":"integer","minimum":1,"description":"Edit to apply only to the staged copy before running."}
            }
        })
    }

    fn validate(&self, arguments: &Value) -> Result<(), &'static str> {
        Arguments::parse(arguments).map(|_| ())
    }

    fn execute(&mut self, context: &TurnContext<'_>, arguments: &Value) -> Outcome {
        match self.request(context, arguments) {
            Ok(id) => pending(id),
            Err(error) => Outcome::Failed(error),
        }
    }

    fn reconcile(&mut self, context: &TurnContext<'_>) -> Option<Outcome> {
        match self.ledger.find_action(context.action_id) {
            Ok(Some(id)) => Some(pending(id)),
            Ok(None) => Some(Outcome::Failed("command_request_interrupted")),
            Err(_) => None,
        }
    }
}

fn pending(id: i64) -> Outcome {
    Outcome::Succeeded(json!({ "command_id": id, "approval_required": true }))
}

pub(super) struct ResultTool {
    ledger: Ledger,
}

impl ResultTool {
    pub(super) fn new(ledger: Ledger) -> Self {
        Self { ledger }
    }

    fn read(&self, session: &str, id: i64) -> Result<Value, &'static str> {
        let command = self
            .ledger
            .get(session, id)
            .map_err(|_| "command_storage")?
            .ok_or("command_unavailable")?;
        let output = self
            .ledger
            .output(session, id)
            .map_err(|_| "command_storage")?;
        let output = output.map(|output| {
            json!({
                "exit_code":output.exit_code,"detail":output.detail,
                "stdout":tail(&output.stdout), "stderr":tail(&output.stderr),
                "truncated":output.stdout.len() > 240 || output.stderr.len() > 240,
            })
        });
        Ok(json!({
            "command_id":id, "state":command.state, "output":output,
        }))
    }
}

impl TurnTool for ResultTool {
    fn capability(&self) -> Capability<'_> {
        PINS[1]
    }

    fn description(&self) -> &'static str {
        "Read the recorded outcome of a command request in this session. Output is a bounded excerpt; use the recorded state and exit code to report the result."
    }

    fn argument_schema(&self) -> Value {
        json!({
            "type":"object","additionalProperties":false,"required":["id"],
            "properties":{"id":{"type":"integer","minimum":1}}
        })
    }

    fn validate(&self, arguments: &Value) -> Result<(), &'static str> {
        result_id(arguments).map(|_| ())
    }

    fn execute(&mut self, context: &TurnContext<'_>, arguments: &Value) -> Outcome {
        match result_id(arguments).and_then(|id| self.read(context.session, id)) {
            Ok(output) => Outcome::Succeeded(output),
            Err(error) => Outcome::Failed(error),
        }
    }

    fn reconcile(&mut self, _context: &TurnContext<'_>) -> Option<Outcome> {
        Some(Outcome::Failed("command_result_interrupted"))
    }
}

fn result_id(arguments: &Value) -> Result<i64, &'static str> {
    #[derive(Deserialize)]
    #[serde(deny_unknown_fields)]
    struct Input {
        id: i64,
    }
    let input: Input =
        serde_json::from_value(arguments.clone()).map_err(|_| "invalid_command_id")?;
    if input.id > 0 {
        Ok(input.id)
    } else {
        Err("invalid_command_id")
    }
}

fn tail(text: &str) -> &str {
    let mut start = text.len().saturating_sub(240);
    while !text.is_char_boundary(start) {
        start += 1;
    }
    &text[start..]
}
