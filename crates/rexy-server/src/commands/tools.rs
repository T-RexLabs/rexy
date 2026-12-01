use super::{automatic, Arguments, Ledger, PINS};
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
    edits: crate::edits::Edits,
    access: Arc<crate::access::Access>,
}

impl Propose {
    pub(super) fn new(
        ledger: Ledger,
        workspace: Arc<Workspace>,
        enabled: bool,
        edits: crate::edits::Edits,
        access: Arc<crate::access::Access>,
    ) -> Self {
        Self {
            ledger,
            workspace,
            enabled,
            edits,
            access,
        }
    }

    fn request(
        &mut self,
        context: &TurnContext<'_>,
        arguments: &Value,
    ) -> Result<Outcome, &'static str> {
        if !self.enabled {
            return Err("workspace_command_unavailable");
        }
        if let Some(id) = self
            .ledger
            .find_action(context.action_id)
            .map_err(|_| "command_storage")?
        {
            return Ok(self.outcome(context.session, id));
        }
        let args = Arguments::parse(arguments)?;
        let work = crate::mode::writable(context.store(), context.session);
        if !work && (args.edit_id.is_some() || !args.outputs.is_empty()) {
            return Err("workspace_write_requires_work");
        }
        if args.https_origin.is_some() && !self.access.https_grants {
            return Err("workspace_https_unavailable");
        }
        if !args.outputs.is_empty() && !crate::sandbox::OUTPUT_PUBLICATION_SUPPORTED {
            return Err("workspace_output_publication_unavailable");
        }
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
        if args.preview == Some(false) {
            if args.edit_id.is_some() {
                return Err("command_preview_required");
            }
            if let Some(path) = &args.external_input {
                self.access
                    .command_input(context, std::path::Path::new(path), &snapshot)?;
            }
            #[cfg(target_os = "linux")]
            let _relay = args
                .https_origin
                .as_deref()
                .map(|requested| {
                    let origin =
                        crate::sandbox::relay::origin(requested).ok_or("invalid_https_origin")?;
                    self.access.command_https(context, origin, &snapshot)
                })
                .transpose()?;
            return automatic::run(
                &mut self.ledger,
                &self.edits,
                &self.workspace,
                context,
                &args,
                &snapshot,
                &self.access,
            )
            .map_err(|error| {
                eprintln!("Rexy automatic command: {error}");
                "automatic_command_unavailable"
            });
        }
        let binding = crate::edits::stage_edit(
            self.ledger.database(),
            context.session,
            args.edit_id,
            &snapshot,
        )
        .map_err(|_| "staged_edit_unavailable")?;
        let git = crate::workspace_history::git::observe(self.workspace.path(), &args.directory);
        self.ledger
            .request(
                context.action_id,
                context.session,
                &args,
                &binding,
                git.as_ref(),
            )
            .map_err(|_| "command_storage")?
            .ok_or("command_request_limit")
            .map(pending)
    }

    fn outcome(&self, session: &str, id: i64) -> Outcome {
        match self.ledger.get(session, id) {
            Ok(Some(command)) if crate::sandbox::automatic(&command.policy) => {
                automatic::result(&self.ledger, session, id)
                    .unwrap_or(Outcome::Unknown("command_storage"))
            }
            Ok(Some(_)) => pending(id),
            Ok(None) => Outcome::Failed("command_unavailable"),
            Err(_) => Outcome::Unknown("command_storage"),
        }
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
        if crate::sandbox::development_enabled() {
            "Run a command in the configured Linux development guest with network off. For Rexy checks use mise exec -- cargo test --locked -p rexy-tui. Pass argv and preview=false to use the provisioned tools and private Cargo cache. Use workspace.read and workspace.search for source inspection. Explicit reviews run in the standard guest. To review a command against a pending edit, pass preview=true and the edit_id."
        } else {
            "Run a command in a private native sandbox with network off. It uses the sandbox's executables and PATH. On macOS, the Linux guest cannot use host-installed development tools such as mise. Use workspace.read and workspace.search for source inspection. Pass an argv array and preview=false to run now. If the platform supports output publication, list workspace-relative text files in outputs to publish after a successful run in Work mode. Omit outputs for a read-only workspace. On supported platforms, set external_input to an absolute file or directory to request a read-only copy mounted at /workspace/.rexy-input for this command. Set preview=true and pass edit_id only to review a command against a pending edit."
        }
    }

    fn argument_schema(&self) -> Value {
        let mut schema = json!({
            "type":"object", "additionalProperties":false, "required":["argv","preview"],
            "properties":{
                "argv":{"type":"array","minItems":1,"maxItems":24,"items":{"type":"string"}},
                "directory":{"type":"string","description":"Workspace-relative directory, or . for the root."},
                "preview":{"type":"boolean"},
                "outputs":{"type":"array","maxItems":8,"items":{"type":"string"}},
                "external_input":{"type":"string"},
                "edit_id":{"type":"integer","minimum":1,"description":"Edit to apply only to the staged copy before running."}
            }
        });
        if self.access.https_grants {
            schema["properties"]["https_origin"] = json!({
                "type":"string",
                "description":"Exact HTTPS origin for one approved command. Fetch with curl --unix-socket /tmp/rexy-https.sock http://localhost/PATH. GET only."
            });
        }
        if !crate::sandbox::EXTERNAL_INPUT_SUPPORTED {
            if let Some(properties) = schema["properties"].as_object_mut() {
                properties.remove("external_input");
            }
        }
        if !crate::sandbox::OUTPUT_PUBLICATION_SUPPORTED {
            if let Some(properties) = schema["properties"].as_object_mut() {
                properties.remove("outputs");
            }
        }
        schema
    }

    fn validate(&self, arguments: &Value) -> Result<(), &'static str> {
        Arguments::parse(arguments).map(|_| ())
    }

    fn execute(&mut self, context: &TurnContext<'_>, arguments: &Value) -> Outcome {
        match self.request(context, arguments) {
            Ok(outcome) => outcome,
            Err(error) => Outcome::Failed(error),
        }
    }

    fn reconcile(&mut self, context: &TurnContext<'_>) -> Option<Outcome> {
        match self.ledger.find_action(context.action_id) {
            Ok(Some(id)) => {
                self.ledger.interrupt_automatic(id).ok()?;
                Some(self.outcome(context.session, id))
            }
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
