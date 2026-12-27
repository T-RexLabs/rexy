use super::{background, detail, output as render, Arguments, Ledger};
use crate::{
    edits::Edits,
    sandbox,
    workspace::{Patch, Snapshot, Workspace},
};
use harness_runtime::gateway::{Outcome, TurnContext};
use rexy_protocol::{CommandState, EditState};
use serde_json::json;
use std::{
    cell::Cell,
    sync::Arc,
    time::{Duration, Instant},
};

#[allow(
    clippy::too_many_arguments,
    reason = "Command admission and publication share the staged input and pinned policy"
)]
pub(super) fn run(
    ledger: &mut Ledger,
    edits: &Edits,
    workspace: &Arc<Workspace>,
    context: &TurnContext<'_>,
    args: &Arguments,
    snapshot: &Snapshot,
    access: &crate::access::Access,
    policy: &str,
    review: Option<&str>,
) -> Result<Outcome, crate::Failure> {
    let mut publication = Publication::prepare(workspace, snapshot, &args.outputs)?;
    let git = crate::workspace_history::git::observe(workspace.path(), &args.directory);
    let id = ledger
        .request(
            context.action_id,
            context.session,
            args,
            snapshot.stamp(),
            git.as_ref(),
            policy,
        )?
        .ok_or("Command request limit")?;
    if let Some(reason) = review {
        ledger.note_permission(id, reason, &[])?;
    }
    let Some(command) = ledger.claim_automatic(id)? else {
        return result(ledger, context.session, id);
    };

    let next = Cell::new(Instant::now());
    let cancelled = Cell::new(false);
    let stopping = || {
        let now = Instant::now();
        if now >= next.get() {
            next.set(now + Duration::from_millis(25));
            cancelled.set(context.pause_requested() || ledger.cancelled(id).unwrap_or(true));
        }
        access.stopping() || cancelled.get() || crate::now_ms() >= context.deadline_ms
    };
    let (state, mut output) =
        match super::run_staged(snapshot, &command, !args.outputs.is_empty(), &stopping) {
            Ok((CommandState::Succeeded, output)) if !stopping() => ("succeeded", output),
            Ok((CommandState::Cancelled | CommandState::Succeeded, _)) => (
                "cancelled",
                detail("The command stopped before publication."),
            ),
            Ok((_, output)) => ("failed", output),
            Err(error) => {
                eprintln!("Rexy automatic command: {error}");
                (
                    "failed",
                    detail("The native sandbox could not start the command."),
                )
            }
        };

    let mut state = state;
    if state == "succeeded" && !args.outputs.is_empty() {
        let published = publication.publish(edits, workspace, snapshot, context, &stopping);
        output.detail = match published {
            Ok(()) => "Command completed and declared outputs were checked.".into(),
            Err(error) => {
                state = "failed";
                eprintln!("Rexy command output publication: {error}");
                "Command completed but output publication stopped. See applied edit records for files already published.".into()
            }
        };
    }
    ledger.finish(id, state, &output)?;
    result(ledger, context.session, id)
}

pub(super) enum Admission {
    Configured(String, sandbox::user_config::Source),
    Confined,
    Offline(&'static str),
    Reviewed(String),
}

/// Runs a host command that the operator's permissions allow, and records it.
pub(super) fn run_on_host(
    ledger: &mut Ledger,
    context: &TurnContext<'_>,
    args: &Arguments,
    host: &super::HostRun,
    workspace: &std::path::Path,
    access: &Arc<crate::access::Access>,
    admission: Option<&Admission>,
) -> Result<Outcome, crate::Failure> {
    let git = crate::workspace_history::git::observe(workspace, &args.directory);
    let mut policy = host.policy(true);
    let review = admission.map(|source| match source {
        Admission::Configured(scope, source) => {
            use sandbox::user_config::Source;
            policy = sandbox::user_config::automatic_policy(scope, *source);
            match *source {
                Source::Workspace => "Installed tool matches workspace trust",
                Source::User => "Installed tool matches the operator configuration",
                Source::Session => "Command and configuration match a grant for this session",
            }
        }
        Admission::Confined => {
            policy.push_str(" · confined");
            "The session profile allows this command under host confinement"
        }
        Admission::Reviewed(reason) => {
            if args.escalated() {
                super::REVIEWED_ESCALATION.clone_into(&mut policy);
            } else {
                policy.push_str(" · independent review");
            }
            reason.as_str()
        }
        Admission::Offline(reason) => {
            policy.push_str(" · offline permission");
            *reason
        }
    });
    if args.access == Some(super::AccessRequest::Loopback) {
        super::AUTOMATIC_LOOPBACK.clone_into(&mut policy);
    }
    let id = ledger
        .request(
            context.action_id,
            context.session,
            args,
            &host.snapshot,
            git.as_ref(),
            &policy,
        )?
        .ok_or("Command request limit")?;
    if let Some(reason) = review {
        ledger.note_permission(id, reason, &[])?;
    }
    let Some(command) = ledger.claim_automatic(id)? else {
        return result(ledger, context.session, id);
    };
    if args.background
        || (context.source == harness_runtime::gateway::InvocationSource::Model
            && args.runs_in_background())
    {
        let launch = background::Launch {
            workspace: workspace.to_path_buf(),
            network: host.network,
            tools: host.tools.clone(),
            access: access.clone(),
        };
        if args.background {
            background::start(ledger, command, launch)?;
        } else {
            let deadline = context.deadline_ms;
            background::supervise(ledger, command, launch, deadline, background::QUIET)?;
        }
        return result(ledger, context.session, id);
    }
    let next = Cell::new(Instant::now());
    let cancelled = Cell::new(false);
    let stopping = || {
        let now = Instant::now();
        if now >= next.get() {
            next.set(now + Duration::from_millis(25));
            cancelled.set(context.pause_requested() || ledger.cancelled(id).unwrap_or(true));
        }
        access.stopping() || cancelled.get() || crate::now_ms() >= context.deadline_ms
    };
    let (state, output) = match sandbox::run_on_host_with_progress(
        workspace,
        &command,
        host.network,
        Some(&host.tools),
        &stopping,
        &ledger.progress(command.id),
    ) {
        Ok((CommandState::Succeeded, output)) => ("succeeded", output),
        Ok((CommandState::Cancelled, output)) => ("cancelled", output),
        Ok((CommandState::Stale, output)) => ("stale", output),
        Ok((_, output)) => ("failed", output),
        Err(error) => {
            eprintln!("Rexy host command: {error}");
            ("failed", detail("The host command could not start."))
        }
    };
    ledger.finish(id, state, &output)?;
    result(ledger, context.session, id)
}

pub(super) fn result(ledger: &Ledger, session: &str, id: i64) -> Result<Outcome, crate::Failure> {
    let Some(saved) = ledger.result(session, id)? else {
        return Ok(Outcome::Failed("command_unavailable"));
    };
    let command = &saved.command;
    if command.state == CommandState::Interrupted {
        return Ok(Outcome::Unknown("command_interrupted"));
    }
    let mut result = json!({
        "command_id": id, "state": command.state, "approval_required": false,
        "policy": command.policy,
        "snapshot": command.snapshot,
        "output": saved.output.as_ref().map(render::summary),
    });
    ledger.checkout_evidence(command, &mut result)?;
    if let Some(timing) = saved.timing() {
        result["timing"] = timing;
    }
    if ledger.is_background(id)? {
        result["background"] = json!(true);
    }
    Ok(Outcome::Succeeded(result))
}

struct Publication(Vec<Patch>);

impl Publication {
    fn prepare(
        workspace: &Workspace,
        snapshot: &Snapshot,
        paths: &[String],
    ) -> Result<Self, crate::Failure> {
        let staged = Workspace::open(snapshot.path())?;
        let mut patches = Vec::with_capacity(paths.len());
        for path in paths {
            let before = staged.replacement_image(path)?;
            if before != workspace.replacement_image(path)? {
                return Err("The command output changed while staging.".into());
            }
            patches.push(Patch {
                path: path.clone(),
                before,
                after: None,
            });
        }
        Ok(Self(patches))
    }

    fn publish(
        &mut self,
        edits: &Edits,
        workspace: &Workspace,
        snapshot: &Snapshot,
        context: &TurnContext<'_>,
        stopping: &impl Fn() -> bool,
    ) -> Result<(), crate::Failure> {
        let staged = Workspace::open(snapshot.path())?;
        for patch in &mut self.0 {
            let mut after = staged
                .replacement_image(&patch.path)?
                .ok_or("Declared output is missing")?;
            after.executable = patch
                .before
                .as_ref()
                .is_some_and(|before| before.executable);
            patch.after = Some(after);
            if workspace.replacement_image(&patch.path)? != patch.before {
                return Err("A declared output changed in the live workspace".into());
            }
        }
        for (index, patch) in self.0.iter().enumerate() {
            if stopping() {
                return Err("Publication stopped".into());
            }
            if patch.before != patch.after {
                let action = format!("{}/output/{index}", context.action_id);
                if edits.publish_output(context.session, &action, patch)? != EditState::Applied {
                    return Err("The declared output could not be applied".into());
                }
            }
        }
        Ok(())
    }
}
