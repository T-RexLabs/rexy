use super::{
    automatic, output,
    profile::{self, Route},
    review, Arguments, Host, Ledger, Settings, PINS,
};
use crate::workspace::Workspace;
use harness_runtime::gateway::{Capability, Outcome, TurnContext, TurnTool};
use rexy_server::permissions::{self, risk::Place, rules::Pattern, Decision, Verdict};
use serde_json::{json, Value};
use std::{
    cell::Cell,
    sync::Arc,
    time::{Duration, Instant},
};

const ARGV_GUIDANCE: &str = "The program name and all arguments together must fit in 1600 UTF-8 bytes. Shorten long commands or run a workspace script by path. Keep shell and interpreter arguments on one line. Literal newlines in python3 -c or bash -c are rejected before execution. Only eligible direct programs can take multiline text as one literal argument. Do not retry the same rejected command.";

enum SessionOffer {
    None,
    Exact,
    Config(Option<super::user_config::Prefix>, String),
}

enum Preflight {
    Run(Option<String>),
    Review(String),
}

pub(super) struct Propose {
    ledger: Ledger,
    workspace: Arc<Workspace>,
    readiness: Arc<crate::sandbox::Readiness>,
    edits: crate::edits::Edits,
    access: Arc<crate::access::Access>,
    settings: Settings,
}

impl Propose {
    pub(super) fn new(
        ledger: Ledger,
        workspace: Arc<Workspace>,
        readiness: Arc<crate::sandbox::Readiness>,
        edits: crate::edits::Edits,
        access: Arc<crate::access::Access>,
        settings: Settings,
    ) -> Self {
        Self {
            ledger,
            workspace,
            readiness,
            edits,
            access,
            settings,
        }
    }

    fn arguments(&self, arguments: &Value) -> Result<Arguments, &'static str> {
        let args = self.expand_check(arguments)?;
        if self.host_route(&args, true).is_some()
            && !args.escalated()
            && permissions::git::unsupported_write(&args.argv)
        {
            return Err("git_metadata_write_unavailable");
        }
        Ok(args)
    }

    fn expand_check(&self, arguments: &Value) -> Result<Arguments, &'static str> {
        let Some(check) = arguments.get("check") else {
            return Arguments::parse(arguments);
        };
        let check = check
            .as_str()
            .and_then(|name| self.settings.checks.get(name))
            .ok_or("project_check_unavailable")?;
        let mut arguments = arguments
            .as_object()
            .cloned()
            .ok_or("invalid_command_arguments")?;
        if arguments.keys().any(|key| {
            !matches!(
                key.as_str(),
                "check" | "preview" | "edit_id" | "resume" | "verification" | "background"
            )
        }) {
            return Err("invalid_command_arguments");
        }
        arguments.remove("check");
        arguments.insert("argv".into(), json!(check.argv));
        arguments.insert("directory".into(), json!(check.directory));
        Arguments::parse(&Value::Object(arguments))
    }

    fn request(
        &mut self,
        context: &TurnContext<'_>,
        arguments: &Value,
    ) -> Result<Outcome, &'static str> {
        if let Some(id) = self
            .ledger
            .find_action(context.action_id)
            .map_err(|_| "command_storage")?
        {
            return Ok(self.outcome(context.session, id));
        }
        let args = self.arguments(arguments)?;
        let work = crate::mode::writable(context.store(), context.session);
        self.admit(&args, work)?;
        let permission = self.verification_permission(context, &args)?;
        if let Some(host) = self.host_route(&args, work) {
            return self.on_host(context, &args, &host);
        }
        let automatic = args.preview == Some(false);
        let policy = self.command_policy(context, automatic, args.verification)?;
        let snapshot = self.stage_workspace(context, &args)?;
        let review_reason = match permission {
            Preflight::Run(reason) => reason,
            Preflight::Review(reason) => {
                let policy = format!("{}{policy}", super::REVIEW_PROBE);
                let verdict = Verdict {
                    decision: Decision::Ask,
                    reason: format!("Review this isolated check. {reason}"),
                    suggestions: Vec::new(),
                    review_eligible: false,
                    confined_only: false,
                    trusted_only: false,
                };
                return self.ask(
                    context,
                    &args,
                    snapshot.stamp(),
                    &policy,
                    &verdict,
                    SessionOffer::None,
                );
            }
        };
        if automatic {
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
                &policy,
                review_reason.as_deref(),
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
                &policy,
            )
            .map_err(|_| "command_storage")?
            .ok_or("command_request_limit")
            .map(|id| pending(id, args.resumes(&policy)))
    }

    fn stage_workspace(
        &self,
        context: &TurnContext<'_>,
        args: &Arguments,
    ) -> Result<crate::workspace::Snapshot, &'static str> {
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
            .map_err(|error| {
                eprintln!("Rexy staging: {error}");
                crate::workspace::staging_failure(&error)
            })?;
        if args.directory != "." && !snapshot.path().join(&args.directory).is_dir() {
            return Err("command_directory_unavailable");
        }
        Ok(snapshot)
    }

    /// Allow rules saved with "always allow". A saved rule that no longer
    /// parses is skipped rather than widening anything.
    fn saved_rules(&self) -> Result<Vec<Pattern>, &'static str> {
        Ok(self
            .ledger
            .saved_rules()
            .map_err(|_| "command_storage")?
            .iter()
            .filter_map(|rule| Pattern::parse(rule).ok())
            .collect())
    }

    /// Refuses requests the session mode or platform cannot serve.
    fn admit(&self, args: &Arguments, work: bool) -> Result<(), &'static str> {
        if !work {
            return Err("workspace_command_requires_work");
        }
        if (args.access.is_some()
            || args.escalated()
            || super::is_service(&args.argv)
            || args.user_config
            || args.multiline())
            && self.settings.host.is_none()
        {
            return Err("host_access_unavailable");
        }
        if args.background && self.settings.host.is_none() {
            return Err("workspace_background_requires_host");
        }
        if args.https_origin.is_some() && !self.access.https_grants {
            return Err("workspace_https_unavailable");
        }
        if !args.outputs.is_empty() && !crate::sandbox::OUTPUT_PUBLICATION_SUPPORTED {
            return Err("workspace_output_publication_unavailable");
        }
        Ok(())
    }

    /// Host settings when this request runs on the host. Requests that need
    /// an isolated copy, such as reviewing a pending edit, use the sandbox.
    fn host_route(&self, args: &Arguments, work: bool) -> Option<Host> {
        let isolated = args.edit_id.is_some()
            || !args.outputs.is_empty()
            || args.external_input.is_some()
            || args.https_origin.is_some()
            || args.verification;
        self.settings.host.clone().filter(|_| work && !isolated)
    }

    /// Evaluates the command against the configured and saved operator rules.
    fn host_verdict(&self, args: &Arguments, host: &Host) -> Result<Verdict, &'static str> {
        let directory = self.workspace.path().join(&args.directory);
        if !directory.is_dir() {
            return Err("command_directory_unavailable");
        }
        let place = Place {
            workspace: self.workspace.path(),
            directory: &directory,
        };
        let mut rules = (*host.rules).clone();
        rules.allow.extend(self.saved_rules()?);
        Ok(permissions::check(&args.argv, &rules, place))
    }

    fn policy(
        context: &TurnContext<'_>,
        args: &Arguments,
        host: &Host,
        verdict: &Verdict,
    ) -> Result<(rexy_protocol::PermissionProfile, profile::Plan), &'static str> {
        let profile = crate::mode::profile(context.store(), context.session)
            .map_err(|_| "command_profile_unavailable")?;
        Ok((profile, profile::plan(profile, host, args, verdict)?))
    }

    /// A verification preflight is not an alternate way around a host veto.
    fn verification_permission(
        &self,
        context: &TurnContext<'_>,
        args: &Arguments,
    ) -> Result<Preflight, &'static str> {
        if !args.verification {
            return Ok(Preflight::Run(None));
        }
        let Some(host) = &self.settings.host else {
            return Ok(Preflight::Run(None));
        };
        let verdict = self.host_verdict(args, host)?;
        let (_, plan) = Self::policy(context, args, host, &verdict)?;
        match plan.route {
            Route::Rule => return Ok(Preflight::Run(None)),
            Route::Confined => {
                return Ok(Preflight::Run(Some(
                    "Confined verification preflight".into(),
                )))
            }
            Route::Ask | Route::Resources => return Ok(Preflight::Review(verdict.reason)),
            Route::Review => {}
        }
        if let Some(models) = &self.settings.reviewer {
            let reviewed = review::decide(models, context, args);
            if context.pause_requested() || crate::now_ms() >= context.deadline_ms {
                return Err("command_review_interrupted");
            }
            match reviewed.decision {
                review::Decision::Allow => return Ok(Preflight::Run(Some(reviewed.reason))),
                review::Decision::Deny => return Err("operator_command_denied"),
                review::Decision::Ask => return Ok(Preflight::Review(reviewed.reason)),
            }
        }
        Ok(Preflight::Review(verdict.reason))
    }

    /// Checks the command against the operator's permissions, then runs it,
    /// records it for approval, or refuses it.
    fn on_host(
        &mut self,
        context: &TurnContext<'_>,
        args: &Arguments,
        host: &Host,
    ) -> Result<Outcome, &'static str> {
        let mut verdict = self.host_verdict(args, host)?;
        let (profile, plan) = Self::policy(context, args, host, &verdict)?;
        let route = plan.route;
        let mut run = super::HostRun::prepare(self.workspace.path(), args, host)?;
        if route == Route::Resources {
            return self.request_resources(context, args, host, run, verdict, &plan);
        }
        let reusable = plan.session
            && !args.background
            && permissions::git::write(&args.argv).is_none()
            && permissions::suggest(&args.argv).is_some();
        let mut reason = if reusable
            && args.access.is_none()
            && args.preview != Some(true)
            && self
                .ledger
                .granted(context.session, args)
                .map_err(|_| "command_storage")?
        {
            Some(automatic::Admission::Offline(
                "Exact offline command approved for this session",
            ))
        } else if route == Route::Confined {
            Some(automatic::Admission::Confined)
        } else {
            None
        };
        if reason.is_none() && route == Route::Review {
            if let Some(models) = &self.settings.reviewer {
                let reviewed = review::decide(models, context, args);
                if context.pause_requested() || crate::now_ms() >= context.deadline_ms {
                    return Err("command_review_interrupted");
                }
                match reviewed.decision {
                    review::Decision::Allow => {
                        let approval = if let Some(why) = &args.justification {
                            format!("{} · Requested reason: {why}", reviewed.reason)
                        } else {
                            reviewed.reason
                        };
                        reason = Some(automatic::Admission::Reviewed(approval));
                    }
                    review::Decision::Deny => {
                        return Ok(Outcome::Succeeded(json!({
                            "state": "rejected", "approval_required": false,
                            "decision": "deny", "reason": reviewed.reason, "executed": false,
                        })))
                    }
                    review::Decision::Ask => {
                        verdict.reason = reviewed.reason;
                        verdict.suggestions.clear();
                        verdict.review_eligible = false;
                        verdict.decision = Decision::Ask;
                    }
                }
            }
        }
        if reason.is_some() || route == Route::Rule {
            if matches!(reason, Some(automatic::Admission::Offline(_))) || !plan.network {
                run.network = false;
            }
            return automatic::run_on_host(
                &mut self.ledger,
                context,
                args,
                &run,
                self.workspace.path(),
                &self.access,
                reason.as_ref(),
            )
            .map_err(|_| "host_command_unavailable");
        }
        if args.escalated() {
            return self.request_resources(context, args, host, run, verdict, &plan);
        }
        // An exact session offer covers offline commands only, including the
        // first invocation in a Trusted session with manual review enabled.
        let policy = if run.network
            && run.snapshot == super::HOST_SNAPSHOT
            && (reusable || profile != rexy_protocol::PermissionProfile::Trusted)
        {
            super::OFFLINE_POLICY.to_owned()
        } else {
            run.policy(false)
        };
        let offer = if reusable {
            SessionOffer::Exact
        } else {
            SessionOffer::None
        };
        self.ask(context, args, &run.snapshot, &policy, &verdict, offer)
    }

    fn grant_source(
        &self,
        session: &str,
        args: &Arguments,
        grant: &super::user_config::Grant,
        plan: &profile::Plan,
    ) -> Result<Option<super::user_config::Source>, &'static str> {
        use super::user_config::Source;
        if plan.session
            && self
                .ledger
                .granted_scope(session, args, &grant.binding, grant.prefix.as_ref())
                .map_err(|_| "command_storage")?
        {
            return Ok(Some(Source::Session));
        }
        if plan.tool {
            if grant.user_trusted {
                return Ok(Some(Source::User));
            }
            if self
                .ledger
                .trusted(&grant.tool_binding)
                .map_err(|_| "command_storage")?
            {
                return Ok(Some(Source::Workspace));
            }
        }
        Ok(None)
    }

    /// General command rules alone cannot grant resources.
    fn request_resources(
        &mut self,
        context: &TurnContext<'_>,
        args: &Arguments,
        host: &Host,
        mut run: super::HostRun,
        mut verdict: Verdict,
        plan: &profile::Plan,
    ) -> Result<Outcome, &'static str> {
        let original = (!verdict.review_eligible && verdict.decision == Decision::Ask)
            .then(|| verdict.reason.clone());
        verdict.suggestions.clear();
        let mut offer = SessionOffer::None;
        let policy = if let Some(reason) = &args.justification {
            verdict.reason = format!("Outside the sandbox, this command and its children can read credentials, change files anywhere your account can and use the network. Output is saved and shared with the model. Requested reason: {reason}");
            super::ESCALATED_POLICY.to_owned()
        } else if args.user_config {
            let grant = crate::sandbox::user_config::Grant::resolve(
                &args.argv,
                &args.directory,
                args.access == Some(super::AccessRequest::Network),
                &host.tools,
            )?;
            if !grant.outside(self.workspace.path()) {
                return Err("command_user_config_refused");
            }
            run.snapshot.clone_from(&grant.binding);
            let reusable = plan.session
                && original.is_none()
                && !args.multiline()
                && grant.token_env.is_none()
                && !grant.writable_copy;
            if reusable {
                if let Some(source) = self.grant_source(context.session, args, &grant, plan)? {
                    run.network = args.access == Some(super::AccessRequest::Network);
                    let admission = automatic::Admission::Configured(grant.policy, source);
                    return automatic::run_on_host(
                        &mut self.ledger,
                        context,
                        args,
                        &run,
                        self.workspace.path(),
                        &self.access,
                        Some(&admission),
                    )
                    .map_err(|_| "host_command_unavailable");
                }
                offer = SessionOffer::Config(grant.prefix, grant.tool_binding);
            }
            let network = if args.access.is_some() {
                " Network destinations are unrestricted."
            } else {
                ""
            };
            verdict.reason = format!("This command and its children can use your credentials.{network} Output is saved and shared with the model. Reject requests that print secrets.");
            grant.policy
        } else if super::is_service(&args.argv) {
            let operation = super::service::lookup(&host.services, &args.argv)
                .ok_or("command_service_unavailable")?;
            run.snapshot = operation.binding();
            verdict.reason =
                "Review this service operation and its exact arguments. It may change remote data."
                    .into();
            operation.policy()
        } else if args.access == Some(super::AccessRequest::Loopback) {
            if !cfg!(target_os = "macos") {
                return Err("command_loopback_unavailable");
            }
            verdict.reason = "Allow this command to use local TCP ports on this machine.".into();
            super::LOOPBACK_POLICY.to_owned()
        } else if args.access == Some(super::AccessRequest::Network) {
            verdict.reason = "Allow network access for this invocation and its child processes. Destinations are unrestricted.".into();
            run.policy(false)
        } else {
            verdict.reason = "Review the full multiline argument shown as JSON.".into();
            if host.network {
                super::OFFLINE_POLICY.to_owned()
            } else {
                run.policy(false)
            }
        };
        if let Some(reason) = original {
            verdict.reason = format!("{reason}. {}", verdict.reason);
        }
        self.ask(context, args, &run.snapshot, &policy, &verdict, offer)
    }

    fn ask(
        &mut self,
        context: &TurnContext<'_>,
        args: &Arguments,
        snapshot: &str,
        policy: &str,
        verdict: &Verdict,
        offer: SessionOffer,
    ) -> Result<Outcome, &'static str> {
        let git = crate::workspace_history::git::observe(self.workspace.path(), &args.directory);
        let id = self
            .ledger
            .request(
                context.action_id,
                context.session,
                args,
                snapshot,
                git.as_ref(),
                policy,
            )
            .map_err(|_| "command_storage")?
            .ok_or("command_request_limit")?;
        self.ledger
            .note_permission(id, &verdict.reason, &verdict.suggestions)
            .map_err(|_| "command_storage")?;
        match offer {
            SessionOffer::None => Ok(()),
            SessionOffer::Exact => self.ledger.offer_session(id, None, None),
            SessionOffer::Config(prefix, binding) => {
                self.ledger
                    .offer_session(id, prefix.as_ref(), Some((&args.argv[0], &binding)))
            }
        }
        .map_err(|_| "command_storage")?;
        let foreground = args.preview == Some(false) && !args.background;
        Ok(asking(id, verdict, args.resumes(policy), foreground))
    }

    fn command_policy(
        &self,
        context: &TurnContext<'_>,
        automatic: bool,
        verification: bool,
    ) -> Result<String, &'static str> {
        let stopping = || {
            self.access.stopping()
                || crate::now_ms() >= context.deadline_ms
                || context.pause_requested()
        };
        if verification {
            return super::private_check::verification_policy(
                &self.readiness,
                self.settings.bundled_probes,
                &stopping,
            );
        }
        self.readiness.wait_standard(&stopping)?;
        if !automatic {
            return Ok(super::POLICY.into());
        }
        if self.readiness.wait_development(&stopping)? {
            return crate::sandbox::automatic_policy().map_err(|_| "automatic_command_unavailable");
        }
        Ok(crate::sandbox::AUTOMATIC_POLICY.into())
    }

    fn outcome(&self, session: &str, id: i64) -> Outcome {
        match self.ledger.get(session, id) {
            Ok(Some(command)) if crate::sandbox::automatic(&command.policy) => {
                automatic::result(&self.ledger, session, id)
                    .unwrap_or(Outcome::Unknown("command_storage"))
            }
            Ok(Some(command)) => pending(id, command.permission.is_some_and(|p| !p.optional)),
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
        self.settings.host.is_some() || self.readiness.can_offer_commands()
    }

    fn available_for(&self, store: &harness_store::Store, session: &str) -> bool {
        crate::mode::writable(store, session) && self.available()
    }

    fn description(&self) -> &'static str {
        if self.settings.host.is_some() {
            "Run a command on the operator's machine in the workspace, with their installed tools. Prefer direct argv. Use direct arguments for tool help and versions. Command substitution $(...) can require approval. Trusted can run inspected shell commands under confinement. Avoid redirecting to a computed path just to limit output. When a command needs a file list, get the list first and pass the relevant paths as separate arguments. Use [\"bash\", \"-c\", \"...\"] for pipes and && when needed. Confined commands can write only the workspace and temporary files. For requested Git changes in the workspace root use direct argv, e.g. [\"git\",\"add\",\"--\",\"path\"] then [\"git\",\"commit\",\"-m\",\"message\"]. Inspect unstaged changes before adding a file and staged changes before committing. Stage explicit paths instead of wildcard patterns. Staging is whole-file only. If a file includes unrelated edits, leave it unstaged and report the overlap. Do not create temporary patches for git apply --cached. Use git restore --staged, branch or switch for local operations. Git writes run with hooks disabled. Local Git writes have network off. Supported pull, merge, rebase, push and destructive operations require operator approval. Ordinary approval cannot enable git fetch or git rebase --continue. Shell scripts and wrappers cannot write .git. Request one command at a time and check its result. Use preview=false for normal execution. Standard runs eligible commands offline under host confinement. Restricted requires review of unclassified commands. Trusted can use the configured network. Operator rules and review settings still apply. Outside Restricted request access=network when needed, or access=loopback for local TCP on macOS. Only retry after checking for partial effects. Never request credentials in arguments. For a direct installed CLI that needs a saved login, request user_config=true and, only if needed, access=network together. Network alone does not grant saved logins. The operator can configure paths, a temporary writable copy or a token for the program. Request user_config for these too. Session grants cover exact commands or approved prefixes. Trusted can also use explicitly trusted tools in this workspace or user configuration. Never assume a different operation is covered. Never print tokens or export credentials. Use the detected host toolchain inventory and disposable tool state where provided. Network-enabled host commands use fresh dependency caches for Cargo, Go and pnpm. Run dependent steps together if they need those downloads. If workspace staging exceeds a limit, inspect generated files with workspace.git status. Do not remove or move user files to fit a snapshot. This does not grant installation or project-trust permission. Host confinement can block tmux and nested sandboxes. If a necessary command needs to run outside confinement, request sandbox_permissions=require_escalated with a short justification when available. Check for partial effects before retrying. Never use escalation to override a refusal or obtain credentials. Report blocked checks separately. Set verification=true and preview=false for checks in the independent verifier sandbox. On macOS, for authorized private TCP tests use verification=true and preview=false with the provisioned development guest: its loopback is private to the VM, not the host or external network. Use its detected tools and leave CARGO_HOME and CARGO_TARGET_DIR as provisioned; /tmp is small scratch space, not a build target. Commands that need approval report approval_required and the reason. Withdraw superseded pending requests with workspace.command_stop. Check the returned state before starting a replacement to avoid duplicate work. Omit resume for ordinary commands so an approval delivers the saved outcome. Set resume=false only when the user explicitly wants no continuation. A command_completion finding supersedes the earlier approval request for that id. Its state is the actual outcome: succeeded means the command ran successfully, rejected means it did not run. Use workspace.command_result only for more detail. Never repeat a completed command to check its status. Some commands are refused by operator rules. Set background=true with preview=false to start a long-running command (a dev server, a watcher, a slow test run) and return at once with its command_id and state running; read its output so far with workspace.command_result, stop it with workspace.command_stop, and the session is woken with a command_completion finding when it settles. A background command follows the same permission, review and sandbox rules; one that needs approval reports approval_required and starts after approval. Background commands run on the host only, keep the 10 minute host time limit, and are marked interrupted, never succeeded, if the server stops. Set preview=true to ask for approval even when a rule allows the command. To check a pending edit in an isolated copy, pass preview=true and edit_id."
        } else if self.readiness.can_offer_development() {
            "Run a command in the configured Linux development guest with no host or external network access. Provisioned guests can run private loopback tests. For Rexy checks use mise exec -- cargo test --locked -p rexy-tui. Pass argv and preview=false to use the provisioned tools, Cargo cache and build target. Leave CARGO_HOME and CARGO_TARGET_DIR unchanged; do not redirect builds to /tmp. Use workspace.read and workspace.search for source inspection. Explicit reviews run in the standard guest. To review a command against a pending edit, pass preview=true and the edit_id."
        } else {
            "Run a command in a private native sandbox with network off. It uses the sandbox's executables and PATH. On macOS, the Linux guest cannot use host-installed development tools such as mise. Use workspace.read and workspace.search for source inspection. Pass an argv array and preview=false to run now. If the platform supports output publication, list workspace-relative text files in outputs to publish after a successful run in Work mode. Omit outputs for a read-only workspace. On supported platforms, set external_input to an absolute file or directory to request a read-only copy mounted at /workspace/.rexy-input for this command. Set preview=true and pass edit_id only to review a command against a pending edit."
        }
    }

    fn argument_schema(&self) -> Value {
        let mut schema = json!({
            "type":"object", "additionalProperties":false, "required":["argv","preview"],
            "properties":{
                "argv":{"type":"array","description":ARGV_GUIDANCE,"minItems":1,"maxItems":24,"items":{"type":"string"}},
                "directory":{"type":"string","description":"Workspace-relative directory, or . for the root."},
                "preview":{"type":"boolean"},
                "verification":{"type":"boolean","description":"With preview=false, run in the independent task-verification sandbox on a filtered snapshot, with no host or external network access. A provisioned development guest supports private loopback tests. Does not publish changes or grant permission. Use for independent project checks and local TCP tests."},
                "background":{"type":"boolean","description":"With preview=false, start the command and return at once with state running. Read progress with workspace.command_result, stop it with workspace.command_stop. The session is woken when it settles. Host commands only, with the usual 10 minute limit; not with verification, edit_id, outputs, external_input or https_origin."},
                "resume":{"type":"boolean","description":"Omit for normal execution. After review, ordinary host commands resume with the saved outcome. Set true to resume after an explicit preview. Set false only for an explicit opt-out. Direct execution returns its result immediately."},
                "outputs":{"type":"array","maxItems":8,"items":{"type":"string"}},
                "external_input":{"type":"string"},
                "edit_id":{"type":"integer","minimum":1,"description":"Edit to apply only to the staged copy before running."}
            }
        });
        if self.settings.host.is_some() {
            schema["properties"]["user_config"] = json!({"type":"boolean","description":"Request the installed program’s configured resources or read-only ~/.config/PROGRAM or ~/.PROGRAM. Requires a matching grant or operator approval in Standard or Trusted. No shells, wrappers, staged inputs, background commands or Git writes. Combine with access=network for a signed-in remote operation."});
        }
        if self.settings.host.as_ref().is_some_and(|host| host.network) {
            schema["properties"]["sandbox_permissions"] = json!({"enum":["use_default","require_escalated"],"description":"Default commands are confined. Outside Restricted, request require_escalated only if the task needs one command outside confinement, such as a native Seatbelt test. Requires justification and separate review. Full user and network access. No background, access, user_config, Git writes, checks or staged inputs."});
            schema["properties"]["justification"] = json!({"type":"string","description":"Only with require_escalated. Explain why this command needs to run outside the sandbox. One line, up to 512 UTF-8 bytes. No secrets."});
            let scopes = if cfg!(target_os = "macos") {
                vec!["network", "loopback"]
            } else {
                vec!["network"]
            };
            schema["properties"]["access"] = json!({"enum":scopes,"description":"Network allows all destinations. Standard asks for network access. Loopback always asks. Incompatible with verification and staged inputs."});
        }
        if let Some(host) = self
            .settings
            .host
            .as_ref()
            .filter(|host| host.services_enabled)
        {
            if !host.services.is_empty() {
                let catalog = super::service::catalog(&host.services).join("; ");
                schema["properties"]["argv"]["description"] = json!(format!("{ARGV_GUIDANCE} For operator-configured services use [\"rexy-service\", NAME] for GET or add one JSON object encoded as a string for POST. Always asks. No access flag or credentials. {catalog}"));
            }
        }
        if !self.settings.checks.is_empty() {
            schema["required"] = json!(["preview"]);
            schema["oneOf"] = json!([{"required":["argv"]},{"required":["check"]}]);
            schema["properties"]["check"] = json!({
                "enum":self.settings.checks.keys().collect::<Vec<_>>(),
                "description":"Trusted project check. Supply check in place of argv and directory. Use preview=false for a direct sandbox check, or preview=true with edit_id to check a reviewable patch."
            });
        }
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
        self.arguments(arguments).map(|_| ())
    }

    fn validation_hint(&self, _: &Value, code: &str) -> Option<String> {
        (code == "git_metadata_write_unavailable").then(|| {
            "This Git operation needs .git writes that ordinary approval cannot grant. Inspect local state, report the blocked step and continue independent work. Do not retry with a wrapper.".into()
        })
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

/// A host command waiting for approval, with why it asks and the rules that
/// would let commands like it run without asking.
fn asking(id: i64, verdict: &Verdict, resumes: bool, foreground: bool) -> Outcome {
    Outcome::Succeeded(json!({
        "command_id": id, "approval_required": true, "resumes": resumes,
        "reason": verdict.reason, "suggested_rules": verdict.suggestions, "foreground": foreground,
    }))
}

fn pending(id: i64, resumes: bool) -> Outcome {
    Outcome::Succeeded(json!({ "command_id": id, "approval_required": true, "resumes": resumes }))
}

pub(super) struct ResultTool {
    ledger: Ledger,
}

impl ResultTool {
    pub(super) fn new(ledger: Ledger) -> Self {
        Self { ledger }
    }

    pub(super) fn read(
        &self,
        session: &str,
        request: &output::Request,
    ) -> Result<Value, &'static str> {
        let id = request.id;
        let saved = self
            .ledger
            .result(session, id)
            .map_err(|_| "command_storage")?
            .ok_or("command_unavailable")?;
        let timing = saved.timing();
        let command = saved.command;
        let output = saved
            .output
            .as_ref()
            .map(|output| request.render(output))
            .transpose()?;
        let mut result = json!({
            "command_id":id, "state":command.state, "snapshot":command.snapshot,
            "policy":command.policy, "edit_id":command.edit_id, "output":output,
        });
        self.ledger
            .checkout_evidence(&command, &mut result)
            .map_err(|_| "command_storage")?;
        if let Some(timing) = timing {
            result["timing"] = timing;
        }
        if self
            .ledger
            .is_background(id)
            .map_err(|_| "command_storage")?
        {
            result["background"] = json!(true);
        }
        Ok(result)
    }
}

impl TurnTool for ResultTool {
    fn capability(&self) -> Capability<'_> {
        PINS[1]
    }

    fn description(&self) -> &'static str {
        "Read a command's saved state, execution policy, snapshot, exit code, diagnostics, and output. Running host commands report available output, elapsed_ms, timeout_ms and no_output_ms in timing. quiet means no new visible output for 60 seconds. A quiet command may still be working. Do not launch a duplicate. Each stream shows up to 8 KiB, keeping its start and end and marking omitted bytes. To read more, pass stream=stdout or stderr and the next byte offset for that stream; each page is up to 16 KiB."
    }

    fn argument_schema(&self) -> Value {
        json!({
            "type":"object","additionalProperties":false,"required":["id"],
            "properties":{
                "id":{"type":"integer","minimum":1},
                "stream":{"enum":["stdout","stderr"]},
                "offset":{"type":"integer","minimum":0}
            }
        })
    }

    fn validate(&self, arguments: &Value) -> Result<(), &'static str> {
        output::Request::parse(arguments).map(|_| ())
    }

    fn execute(&mut self, context: &TurnContext<'_>, arguments: &Value) -> Outcome {
        match output::Request::parse(arguments)
            .and_then(|request| self.read(context.session, &request))
        {
            Ok(output) => Outcome::Succeeded(output),
            Err(error) => Outcome::Failed(error),
        }
    }

    fn reconcile(&mut self, _context: &TurnContext<'_>) -> Option<Outcome> {
        Some(Outcome::Failed("command_result_interrupted"))
    }
}

/// How long a stop request waits for the command to settle before reporting.
const STOP_WAIT: Duration = Duration::from_secs(5);

pub(super) struct StopTool {
    ledger: Ledger,
}

impl StopTool {
    pub(super) fn new(ledger: Ledger) -> Self {
        Self { ledger }
    }

    fn stop(&mut self, session: &str, id: i64) -> Result<Value, &'static str> {
        let command = self
            .ledger
            .get(session, id)
            .map_err(|_| "command_storage")?
            .ok_or("command_unavailable")?;
        if command.state == rexy_protocol::CommandState::Pending
            && !crate::sandbox::automatic(&command.policy)
        {
            let withdrawn = self
                .ledger
                .withdraw(session, id, &command.snapshot)
                .map_err(|_| "command_storage")?;
            if !withdrawn {
                return Err("command_state_changed");
            }
            return Ok(json!({"command_id":id, "state":"cancelled", "withdrawn":true}));
        }
        if !self
            .ledger
            .is_background(id)
            .map_err(|_| "command_storage")?
        {
            return Err("command_not_background");
        }
        let requested = self
            .ledger
            .request_stop(session, id)
            .map_err(|_| "command_storage")?;
        let mut state = command.state;
        let waiting = Instant::now();
        while requested && state == rexy_protocol::CommandState::Running {
            if waiting.elapsed() >= STOP_WAIT {
                break;
            }
            std::thread::sleep(Duration::from_millis(25));
            state = self
                .ledger
                .get(session, id)
                .map_err(|_| "command_storage")?
                .map_or(state, |command| command.state);
        }
        if requested && state == rexy_protocol::CommandState::Approved {
            state = rexy_protocol::CommandState::Cancelled;
        }
        Ok(json!({"command_id":id, "state":state, "stop_requested":requested}))
    }
}

impl TurnTool for StopTool {
    fn capability(&self) -> Capability<'_> {
        PINS[2]
    }

    fn description(&self) -> &'static str {
        "Withdraw a pending command in this session when superseded, or stop a running background command. The stop is recorded and the command is terminated with its whole process group; the result reports the state it reached, normally cancelled, and workspace.command_result keeps the output it produced. A command that already settled is reported unchanged with stop_requested=false."
    }

    fn argument_schema(&self) -> Value {
        json!({
            "type":"object","additionalProperties":false,"required":["id"],
            "properties":{"id":{"type":"integer","minimum":1}}
        })
    }

    fn validate(&self, arguments: &Value) -> Result<(), &'static str> {
        stop_id(arguments).map(|_| ())
    }

    fn available_for(&self, store: &harness_store::Store, session: &str) -> bool {
        crate::mode::writable(store, session)
    }

    fn execute(&mut self, context: &TurnContext<'_>, arguments: &Value) -> Outcome {
        if !crate::mode::writable(context.store(), context.session) {
            return Outcome::Failed("workspace_command_requires_work");
        }
        match stop_id(arguments).and_then(|id| self.stop(context.session, id)) {
            Ok(result) => Outcome::Succeeded(result),
            Err(error) => Outcome::Failed(error),
        }
    }

    fn reconcile(&mut self, _context: &TurnContext<'_>) -> Option<Outcome> {
        Some(Outcome::Failed("command_stop_interrupted"))
    }
}

fn stop_id(arguments: &Value) -> Result<i64, &'static str> {
    let object = arguments
        .as_object()
        .filter(|object| object.len() == 1)
        .ok_or("invalid_command_stop_arguments")?;
    object
        .get("id")
        .and_then(Value::as_i64)
        .filter(|id| *id > 0)
        .ok_or("invalid_command_stop_arguments")
}
