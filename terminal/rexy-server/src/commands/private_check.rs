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

    pub(crate) fn available(&self) -> bool {
        !self.checks.is_empty()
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
        check_arguments(&self.checks, arguments).map(|_| ())
    }

    pub(crate) fn run(
        &self,
        snapshot: &Snapshot,
        arguments: &Value,
        current_profile: &impl Fn() -> Result<PermissionProfile, &'static str>,
        stopping: &impl Fn() -> bool,
    ) -> Result<(CommandState, CommandOutput), &'static str> {
        let args = check_arguments(&self.checks, arguments)?;
        let policy = verification_policy(&self.readiness, self.bundled_probes, stopping)?;
        admit(
            self.host.as_ref(),
            snapshot.path(),
            &args,
            current_profile()?,
        )?;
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
}

fn check_arguments(checks: &ProjectChecks, arguments: &Value) -> Result<Arguments, &'static str> {
    let object = arguments.as_object().ok_or("invalid_private_check")?;
    if object.len() != 1 {
        return Err("invalid_private_check");
    }
    let name = object
        .get("check")
        .and_then(Value::as_str)
        .ok_or("invalid_private_check")?;
    let check = checks.get(name).ok_or("project_check_unavailable")?;
    let args = Arguments::parse(&json!({
        "argv":check.argv, "directory":check.directory, "verification":true, "preview":false,
    }))?;
    if permissions::git::write(&args.argv).is_some() {
        return Err("operator_command_denied");
    }
    Ok(args)
}

fn admit(
    host: Option<&Host>,
    workspace: &std::path::Path,
    args: &Arguments,
    permission: PermissionProfile,
) -> Result<(), &'static str> {
    let directory = workspace.join(&args.directory);
    if !directory.is_dir() {
        return Err("command_directory_unavailable");
    }
    let Some(host) = host else {
        return Ok(());
    };
    let place = Place {
        workspace,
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

#[cfg(test)]
mod tests {
    use super::*;
    use crate::commands::{service, user_config, Reviewer};
    use rexy_server::permissions::rules::{Pattern, Rules};

    #[test]
    fn only_a_configured_check_name_selects_arguments() -> Result<(), crate::Failure> {
        let checks = serde_json::from_value(json!({
            "range": {"argv": ["./check-range"], "directory": "src"},
        }))?;
        let args = check_arguments(&checks, &json!({"check": "range"}))?;
        assert_eq!(args.argv, ["./check-range"]);
        assert_eq!(args.directory, "src");
        assert!(args.verification);

        assert!(matches!(
            check_arguments(&checks, &json!({"check": "missing"})),
            Err("project_check_unavailable")
        ));
        for field in ["argv", "directory", "preview", "access", "user_config"] {
            let mut request = json!({"check": "range"});
            request[field] = json!(true);
            assert!(matches!(
                check_arguments(&checks, &request),
                Err("invalid_private_check")
            ));
        }
        Ok(())
    }

    #[test]
    fn configured_checks_cannot_request_git_writes() -> Result<(), crate::Failure> {
        let checks = serde_json::from_value(json!({"write": {"argv": ["git", "add", "src"]}}))?;
        assert!(matches!(
            check_arguments(&checks, &json!({"check": "write"})),
            Err("operator_command_denied")
        ));
        Ok(())
    }

    #[test]
    fn private_runner_respects_vetoes_and_does_not_obtain_approval() -> Result<(), crate::Failure> {
        let root = tempfile::tempdir()?;
        let host = Host::new(
            true,
            true,
            Reviewer::Profile,
            Rules {
                deny: vec![Pattern::parse("./check-denied")?],
                ..Rules::default()
            },
            service::Services::default(),
            user_config::Tools::default(),
        );
        let checks = serde_json::from_value(json!({
            "denied": {"argv": ["./check-denied"]},
            "unknown": {"argv": ["./check"]},
        }))?;
        let denied = check_arguments(&checks, &json!({"check":"denied"}))?;
        assert_eq!(
            admit(
                Some(&host),
                root.path(),
                &denied,
                PermissionProfile::Trusted
            ),
            Err("operator_command_denied")
        );

        let unknown = check_arguments(&checks, &json!({"check":"unknown"}))?;
        assert_eq!(
            admit(
                Some(&host),
                root.path(),
                &unknown,
                PermissionProfile::Restricted
            ),
            Err("private_check_requires_approval")
        );
        admit(
            Some(&host),
            root.path(),
            &unknown,
            PermissionProfile::Standard,
        )?;
        Ok(())
    }
}
