//! One-use access decisions for the active workspace turn.

use crate::workspace::{Apply, Workspace};
use harness_runtime::gateway::{Capability, Gateway, Outcome, TurnContext, TurnTool};
use rexy_protocol::AccessRequest;
use serde_json::{json, Value};
use sha2::{Digest, Sha256};
use std::{
    path::{Path, PathBuf},
    sync::{
        atomic::{AtomicBool, Ordering},
        Arc, Mutex,
    },
    thread,
    time::Duration,
};

pub(crate) const PINS: [Capability<'static>; 2] = [
    Capability {
        name: "external.read",
        version: "1",
    },
    Capability {
        name: "external.replace",
        version: "1",
    },
];

pub(crate) struct Access {
    pending: Mutex<Option<Pending>>,
    timings: Option<crate::timings::Samples>,
    stopping: Arc<AtomicBool>,
    workspace_root: PathBuf,
    pub(crate) https_grants: bool,
}

struct Pending {
    session: String,
    request: AccessRequest,
    expires: i64,
    decision: Option<bool>,
}

impl Access {
    pub(crate) fn stopping(&self) -> bool {
        self.stopping.load(Ordering::Relaxed)
    }

    #[cfg(target_os = "linux")]
    pub(crate) fn command_https(
        &self,
        context: &TurnContext<'_>,
        origin: url::Url,
        snapshot: &crate::workspace::Snapshot,
    ) -> Result<crate::sandbox::relay::Relay, &'static str> {
        let request_id = format!(
            "{:x}",
            Sha256::digest(format!("https:{}", context.action_id).as_bytes())
        );
        self.authorize(
            context,
            AccessRequest {
                assignments: Vec::new(),
                id: request_id,
                operation: "Allow HTTPS GET for one command".into(),
                path: origin.to_string(),
                revision: None,
                expected_text: None,
                replacement: None,
            },
        )?;
        crate::sandbox::relay::Relay::start(&snapshot.relay_socket(), origin)
            .map_err(|_| "workspace_https_unavailable")
    }

    pub(crate) fn command_input(
        &self,
        context: &TurnContext<'_>,
        path: &Path,
        snapshot: &crate::workspace::Snapshot,
    ) -> Result<(), &'static str> {
        if !crate::sandbox::EXTERNAL_INPUT_SUPPORTED
            || path.starts_with(&self.workspace_root)
            || path.parent().is_none()
            || self.workspace_root.starts_with(path)
            || path.canonicalize().ok().as_deref() != Some(path)
        {
            return Err("external_command_input_unavailable");
        }
        let (_, _, identity) = command_input(path)?;
        let id = format!("{:x}", Sha256::digest(context.action_id.as_bytes()));
        self.authorize(
            context,
            AccessRequest {
                assignments: Vec::new(),
                id,
                operation: "Copy read-only input for one command".into(),
                path: path.to_str().ok_or("invalid_external_path")?.into(),
                revision: None,
                expected_text: None,
                replacement: None,
            },
        )?;
        let (workspace, name, current) = command_input(path)?;
        if current != identity {
            return Err("external_path_changed");
        }
        workspace
            .copy_external_input(name.as_deref(), snapshot, &|| {
                self.stopping.load(Ordering::Relaxed)
                    || context.pause_requested()
                    || crate::now_ms() >= context.deadline_ms
            })
            .map_err(|_| "external_input_staging_failed")
    }

    pub(crate) fn new(
        stopping: Arc<AtomicBool>,
        workspace_root: PathBuf,
        https_grants: bool,
        timings: Option<crate::timings::Samples>,
    ) -> Self {
        Self {
            timings,
            pending: Mutex::new(None),
            stopping,
            workspace_root,
            https_grants,
        }
    }

    pub(crate) fn pending(&self, session: &str) -> Option<AccessRequest> {
        let pending = self.pending.lock().ok()?;
        pending
            .as_ref()
            .filter(|pending| {
                pending.session == session
                    && pending.decision.is_none()
                    && crate::now_ms() < pending.expires
            })
            .map(|pending| pending.request.clone())
    }

    pub(crate) fn decide(&self, session: &str, id: &str, approve: bool) -> bool {
        let Ok(mut pending) = self.pending.lock() else {
            return false;
        };
        let Some(pending) = pending.as_mut().filter(|pending| {
            pending.session == session
                && pending.request.id == id
                && pending.decision.is_none()
                && crate::now_ms() < pending.expires
        }) else {
            return false;
        };
        pending.decision = Some(approve);
        true
    }

    pub(crate) fn authorize(
        &self,
        context: &TurnContext<'_>,
        request: AccessRequest,
    ) -> Result<(), &'static str> {
        {
            let mut pending = self.pending.lock().map_err(|_| "access_unavailable")?;
            if pending.is_some() {
                return Err("access_unavailable");
            }
            *pending = Some(Pending {
                session: context.session.into(),
                request,
                expires: context.deadline_ms,
                decision: None,
            });
        }
        let start = self.timings.as_ref().map(|_| std::time::Instant::now());
        let result = self.wait_for_decision(context);
        if let (Some(samples), Some(start)) = (&self.timings, start) {
            use harness_runtime::gateway::{Operation, Timing};
            samples.record(
                context.session,
                Timing::new(
                    context.input_sequence,
                    Operation::Permission,
                    start,
                    result.is_err(),
                ),
            );
        }
        result
    }

    fn wait_for_decision(&self, context: &TurnContext<'_>) -> Result<(), &'static str> {
        loop {
            let expired = self.stopping.load(Ordering::Relaxed)
                || context.pause_requested()
                || crate::now_ms() >= context.deadline_ms;
            let mut pending = self.pending.lock().map_err(|_| "access_unavailable")?;
            let decision = pending.as_ref().and_then(|entry| entry.decision);
            if expired || decision.is_some() {
                *pending = None;
                return if expired {
                    Err("external_access_expired")
                } else if decision == Some(true) {
                    Ok(())
                } else {
                    Err("external_access_denied")
                };
            }
            drop(pending);
            thread::park_timeout(Duration::from_millis(75));
        }
    }
}

fn command_input(
    path: &Path,
) -> Result<
    (
        Workspace,
        Option<String>,
        crate::workspace::ExternalIdentity,
    ),
    &'static str,
> {
    if let Ok((directory, identity)) = Workspace::external_directory(path) {
        return Ok((directory, None, [identity; 2]));
    }
    let (directory, name, identity) =
        Workspace::external_file(path).map_err(|_| "invalid_external_path")?;
    Ok((directory, Some(name), identity))
}

pub(crate) fn register(
    gateway: &mut Gateway<'_>,
    access: &Arc<Access>,
) -> Result<(), crate::Failure> {
    for capability in PINS {
        gateway.register_turn_tool(FileTool {
            capability,
            access: access.clone(),
        })?;
    }
    Ok(())
}

struct FileTool {
    capability: Capability<'static>,
    access: Arc<Access>,
}

impl FileTool {
    fn write(&self) -> bool {
        self.capability == PINS[1]
    }

    fn file_action(
        &self,
        context: &TurnContext<'_>,
        value: &Value,
    ) -> Result<Outcome, &'static str> {
        let path = value["path"].as_str().ok_or("invalid_external_path")?;
        let path = Path::new(path);
        if path.starts_with(&self.access.workspace_root) {
            return Err("use_workspace_tool");
        }
        if path.canonicalize().ok().as_deref() != Some(path) {
            return Err("invalid_external_path");
        }
        let (_, name, identity) =
            Workspace::external_file(path).map_err(|_| "invalid_external_path")?;
        let mut scoped = value.clone();
        scoped["path"] = json!(name);
        if self.write() && value.get("edits").is_some() {
            return Err("external_edit_single_only");
        }
        if self.write() {
            crate::edits::validate_replacement(&scoped)?;
        }

        let digest = format!("{:x}", Sha256::digest(context.action_id.as_bytes()));
        let request = AccessRequest {
            assignments: Vec::new(),
            id: digest.clone(),
            operation: if self.write() {
                "Replace text".into()
            } else {
                "Read file".into()
            },
            path: path.to_str().ok_or("invalid_external_path")?.into(),
            revision: value["revision"].as_str().map(str::to_owned),
            expected_text: value["expected_text"].as_str().map(str::to_owned),
            replacement: value["replacement"].as_str().map(str::to_owned),
        };
        self.access.authorize(context, request)?;
        let (workspace, _, current) =
            Workspace::external_file(path).map_err(|_| "external_path_changed")?;
        if current != identity {
            return Err("external_path_changed");
        }
        if self.write() {
            let change = crate::edits::replacement_patch(&workspace, &scoped)?;
            let ticket = format!("rexy-edit-external-{}", &digest[..24]);
            return Ok(match workspace.apply(&change, &ticket) {
                Ok(Apply::Applied) => Outcome::Succeeded(json!({"path": path, "state": "applied"})),
                Ok(Apply::Stale) => Outcome::Failed("edit_revision_changed"),
                Ok(Apply::Interrupted(_)) | Err(_) => Outcome::Unknown("external_edit_interrupted"),
            });
        }
        let image = workspace
            .replacement_image(&name)
            .map_err(|_| "external_file_unavailable")?
            .ok_or("external_file_unavailable")?;
        let revision = crate::workspace::text_revision(&image.text);
        let mut end = image.text.len().min(8192);
        while !image.text.is_char_boundary(end) {
            end -= 1;
        }
        Ok(Outcome::Succeeded(json!({
            "path": path, "revision": revision, "text": &image.text[..end], "truncated": end < image.text.len()
        })))
    }
}

impl TurnTool for FileTool {
    fn capability(&self) -> Capability<'_> {
        self.capability
    }

    fn available_for(&self, store: &harness_store::Store, session: &str) -> bool {
        cfg!(unix) && crate::mode::writable(store, session)
    }

    fn description(&self) -> &'static str {
        if self.write() {
            "Request one-time approval to replace an exact passage in an existing file outside the workspace. Use external.read to obtain its revision."
        } else {
            "Request one-time approval to read an exact text file outside the workspace. Use an absolute canonical path."
        }
    }

    fn argument_schema(&self) -> Value {
        if self.write() {
            json!({"type":"object","additionalProperties":false,
            "required":["path","revision","expected_text","replacement"],"properties":{
                "path":{"type":"string"},"revision":{"type":"string"},"expected_text":{"type":"string"},
                "replacement":{"type":"string"}
            }})
        } else {
            json!({"type":"object","additionalProperties":false,"required":["path"],
                "properties":{"path":{"type":"string"}}
            })
        }
    }

    fn validate(&self, value: &Value) -> Result<(), &'static str> {
        let path = value["path"].as_str().ok_or("invalid_external_path")?;
        if path.len() > 512
            || path.chars().any(crate::review_character_is_hidden)
            || !Path::new(path).is_absolute()
            || (!self.write() && value.as_object().is_none_or(|value| value.len() != 1))
            || (self.write() && value.as_object().is_none_or(|value| value.len() != 4))
        {
            return Err("invalid_external_path");
        }
        Ok(())
    }

    fn execute(&mut self, context: &TurnContext<'_>, arguments: &Value) -> Outcome {
        self.file_action(context, arguments)
            .unwrap_or_else(Outcome::Failed)
    }
}
