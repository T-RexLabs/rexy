use super::{profile, run_staged, Arguments, Host, ProjectChecks, Settings};
use crate::{sandbox::Readiness, workspace::Snapshot};
use rexy_protocol::{CommandOutput, CommandState, CommandSummary, PermissionProfile};
use rexy_server::permissions::{self, risk::Place};
use serde_json::{json, Value};
use std::sync::Arc;

/// Only operator-configured checks, their current veto policy, and the isolated runner.
/// No command ledger, review model, resource grants, or publication handle.
pub(crate) struct PrivateChecks {
    checks: ProjectChecks,
    host: Option<Host>,
    readiness: Arc<Readiness>,
    bundled_probes: bool,
}

impl PrivateChecks {
    pub(crate) fn new(settings: &Settings, readiness: Arc<Readiness>) -> Self {
        Self {
            checks: settings.checks.clone(),
            host: settings.host.clone(),
            readiness,
            bundled_probes: settings.bundled_probes,
        }
    }

    pub(crate) fn schema(&self) -> Value {
        let mut schema = json!({
            "type":"object", "additionalProperties":false, "required":["check"],
            "properties":{"check":{"type":"string"}},
        });
        if !self.checks.is_empty() {
            schema["properties"]["check"]["enum"] = json!(self.checks.keys().collect::<Vec<_>>());
        }
        schema
    }

    pub(crate) fn validate(&self, arguments: &Value) -> Result<(), &'static str> {
        self.arguments(arguments).map(|_| ())
    }

    fn arguments(&self, arguments: &Value) -> Result<Arguments, &'static str> {
        let object = arguments.as_object().ok_or("invalid_private_check")?;
        if object.len() != 1 {
            return Err("invalid_private_check");
        }
        let name = object
            .get("check")
            .and_then(Value::as_str)
            .ok_or("invalid_private_check")?;
        let check = self.checks.get(name).ok_or("project_check_unavailable")?;
        let args = Arguments::parse(&json!({
            "argv":check.argv, "directory":check.directory, "verification":true, "preview":false,
        }))?;
        if permissions::git::write(&args.argv).is_some() {
            return Err("operator_command_denied");
        }
        Ok(args)
    }

    pub(crate) fn run(
        &self,
        snapshot: &Snapshot,
        arguments: &Value,
        current_profile: &impl Fn() -> Result<PermissionProfile, &'static str>,
        stopping: &impl Fn() -> bool,
    ) -> Result<(CommandState, CommandOutput), &'static str> {
        let args = self.arguments(arguments)?;
        let policy = verification_policy(&self.readiness, self.bundled_probes, stopping)?;
        self.admit(snapshot, &args, current_profile()?)?;
        if stopping() {
            return Err("implementation_interrupted");
        }
        let command = CommandSummary {
            id: 0,
            argv: args.argv,
            directory: args.directory,
            snapshot: snapshot.stamp().into(),
            policy,
            edit_id: None,
            state: CommandState::Approved,
            permission: None,
        };
        // Linux may write to this owned tree. macOS uses the disposable guest disk.
        // No changes from either are imported into the proposal or workspace.
        run_staged(snapshot, &command, cfg!(target_os = "linux"), stopping)
            .map_err(|_| "private_check_unavailable")
    }

    fn admit(
        &self,
        snapshot: &Snapshot,
        args: &Arguments,
        permission: PermissionProfile,
    ) -> Result<(), &'static str> {
        let directory = snapshot.path().join(&args.directory);
        if !directory.is_dir() {
            return Err("command_directory_unavailable");
        }
        let Some(host) = &self.host else {
            return Ok(());
        };
        let place = Place {
            workspace: snapshot.path(),
            directory: &directory,
        };
        let verdict = permissions::check(&args.argv, &host.rules, place);
        let permission = match permission {
            PermissionProfile::Trusted => PermissionProfile::Standard,
            other => other,
        };
        match profile::plan(permission, host, args, &verdict)?.route {
            profile::Route::Rule | profile::Route::Confined => Ok(()),
            _ => Err("private_check_requires_approval"),
        }
    }
}

pub(super) fn verification_policy(
    readiness: &Readiness,
    bundled_probes: bool,
    stopping: &impl Fn() -> bool,
) -> Result<String, &'static str> {
    readiness.wait_standard(stopping)?;
    let policy = readiness.task_probe_policy(bundled_probes)?;
    readiness.wait_bound_probe(Some(&policy), stopping)?;
    Ok(policy)
}
