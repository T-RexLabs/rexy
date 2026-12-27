//! Durable command approval and execution for the Rexy host.

mod automatic;
mod background;
mod output;
mod private_check;
pub(crate) use private_check::PrivateChecks;
mod profile;
pub(crate) use profile::Reviewer;
mod review;
pub(crate) mod service;
mod store;
mod tools;

use crate::workspace::Workspace;
use harness_runtime::gateway::{Capability, Gateway};
use rexy_protocol::{
    CommandDecision, CommandOutput, CommandState, CommandSummary, ImprovementSuggestion,
    PermissionsInfo,
};
use serde::Deserialize;
use std::{
    cell::Cell,
    collections::BTreeMap,
    fs::{OpenOptions, TryLockError},
    path::{Path, PathBuf},
    sync::{
        atomic::{AtomicBool, Ordering},
        Arc,
    },
    thread::{self, JoinHandle},
    time::{Duration, Instant},
};
use store::Ledger;

/// Project the bounded executor result, without interpreting terminal output as markup.
pub(crate) fn transcript_display(
    arguments: &[u8],
    result: &[u8],
) -> Option<rexy_protocol::OperatorCommandDisplay> {
    let args: Arguments = serde_json::from_slice(arguments).ok()?;
    let command = shlex::try_join(args.argv.iter().map(String::as_str)).ok()?;
    let result: serde_json::Value = serde_json::from_slice(result).ok()?;
    let capture = &result["output"];
    let mut lines = Vec::new();
    for stream in ["stdout", "stderr"] {
        if let Some(text) = capture[stream].as_str().filter(|s| !s.is_empty()) {
            lines.push(text.strip_suffix('\n').unwrap_or(text));
        }
    }
    if lines.is_empty() || result["state"] == "failed" {
        let detail = [
            &capture["detail"],
            &result["reason"],
            &result["code"],
            &result["state"],
        ]
        .into_iter()
        .find_map(|value| value.as_str())
        .unwrap_or("No output");
        lines.push(detail);
    }
    Some(rexy_protocol::OperatorCommandDisplay {
        command,
        output: lines.join("\n"),
    })
}

/// Parse argv once, before queue admission, using the executor's schema limits.
pub(crate) fn operator_arguments(command: &str) -> Result<Vec<u8>, &'static str> {
    let words = shlex::split(command).ok_or("Unclosed quote or invalid escape")?;
    let mut argv = words.as_slice();
    let mut arguments = serde_json::json!({"preview": false, "resume": false});
    while let Some((flag, rest)) = argv.split_first() {
        match flag.as_str() {
            "--user-config" => arguments["user_config"] = true.into(),
            "--network" => arguments["access"] = "network".into(),
            _ => break,
        }
        argv = rest;
    }
    arguments["argv"] = serde_json::json!(argv);
    Arguments::parse(&arguments)?;
    serde_json::to_vec(&arguments).map_err(|_| "invalid_command_arguments")
}

use crate::sandbox::{user_config, POLICY};
const MAX_ARG_BYTES: usize = 1_600;
/// Ordinary host commands have no snapshot. Git writes bind to the reviewed
/// repository state instead. The ledger stores snapshots as 64 characters.
const HOST_SNAPSHOT: &str = "hosthosthosthosthosthosthosthosthosthosthosthosthosthosthosthost";

const REVIEW_PROBE: &str = "Reviewed preflight · ";

fn probe_policy(policy: &str) -> Option<&str> {
    policy.strip_prefix(REVIEW_PROBE).filter(|bound| {
        *bound == crate::sandbox::AUTOMATIC_POLICY
            || bound.starts_with(crate::sandbox::VERIFICATION_POLICY_PREFIX)
    })
}

pub(crate) const PINS: [Capability<'static>; 3] = [
    Capability {
        name: "workspace.command",
        version: "1",
    },
    Capability {
        name: "workspace.command_result",
        version: "1",
    },
    Capability {
        name: "workspace.command_stop",
        version: "1",
    },
];

/// Waits for every background command to settle after the server stops them.
pub(crate) fn join_background() {
    background::join_all();
}

pub(crate) type ProjectChecks = BTreeMap<String, ProjectCheck>;

#[derive(Clone, Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct ProjectCheck {
    argv: Vec<String>,
    #[serde(default = "root")]
    directory: String,
}

/// Scope recorded before automatic or human review of a live command.
struct HostRun {
    tools: Arc<user_config::Tools>,
    network: bool,
    snapshot: String,
}

impl HostRun {
    fn prepare(workspace: &Path, args: &Arguments, host: &Host) -> Result<Self, &'static str> {
        let snapshot = if rexy_server::permissions::git::write(&args.argv).is_some() {
            crate::workspace_git::write_binding(workspace, &args.directory, &args.argv)?
        } else {
            HOST_SNAPSHOT.into()
        };
        Ok(Self {
            tools: host.tools.clone(),
            network: host.network_for(&args.argv),
            snapshot,
        })
    }

    fn policy(&self, automatic: bool) -> String {
        let mut policy = crate::sandbox::host_policy(self.network, automatic);
        if self.snapshot != HOST_SNAPSHOT {
            policy.push_str(" · Git write · hooks off");
        }
        policy
    }
}

/// Commands that run on the host, and the rules that decide which ask first.
#[derive(Clone)]
pub(crate) struct Host {
    network: bool,
    services_enabled: bool,
    reviewer: Reviewer,
    rules: Arc<rexy_server::permissions::rules::Rules>,
    services: Arc<service::Services>,
    tools: Arc<user_config::Tools>,
}

impl Host {
    pub(crate) fn new(
        network: bool,
        services_enabled: bool,
        reviewer: Reviewer,
        rules: rexy_server::permissions::rules::Rules,
        services: service::Services,
        tools: user_config::Tools,
    ) -> Self {
        Self {
            network,
            services_enabled,
            reviewer,
            rules: Arc::new(rules),
            services: Arc::new(services),
            tools: Arc::new(tools),
        }
    }

    pub(crate) fn capabilities(&self) -> (bool, bool, &'static str) {
        (
            self.network,
            self.services_enabled && !self.network,
            self.reviewer.name(),
        )
    }

    fn network_for(&self, argv: &[String]) -> bool {
        use rexy_server::permissions::git::{self, Write};
        self.network && matches!(git::write(argv), None | Some(Write::Remote))
    }

    pub(crate) fn reviewed_policy(&self) -> String {
        crate::sandbox::host_policy(self.network, false)
    }

    fn pending_policy(&self, command: &CommandSummary) -> String {
        if user_config::requested(command) {
            return user_config::Grant::reviewed(command, self.network, &self.tools)
                .map(|grant| grant.policy)
                .unwrap_or_default();
        }
        if is_service(&command.argv) {
            return service::lookup(&self.services, &command.argv)
                .filter(|service| self.services_enabled && service.binding() == command.snapshot)
                .map(service::Service::policy)
                .unwrap_or_default();
        }
        if command.snapshot == HOST_SNAPSHOT
            && self.network
            && (command.policy == OFFLINE_POLICY
                || command.policy == ESCALATED_POLICY
                || (cfg!(target_os = "macos") && command.policy == LOOPBACK_POLICY))
        {
            return command.policy.clone();
        }
        if command.snapshot == HOST_SNAPSHOT {
            return self.reviewed_policy();
        }
        HostRun {
            tools: self.tools.clone(),
            network: self.network_for(&command.argv),
            snapshot: command.snapshot.clone(),
        }
        .policy(false)
    }

    /// The configured rules and network setting, with the rules saved for
    /// this workspace.
    fn info(&self, saved: Vec<String>) -> PermissionsInfo {
        let texts = |patterns: &[rexy_server::permissions::rules::Pattern]| {
            patterns
                .iter()
                .map(|pattern| pattern.text().to_owned())
                .collect()
        };
        PermissionsInfo {
            host: true,
            services: service::catalog(&self.services),
            user_tools: user_config::trusted_tools(&self.tools),
            services_only: self.services_enabled && !self.network,
            reviewer: self.reviewer.name().into(),
            network: self.network,
            allow: texts(&self.rules.allow),
            ask: texts(&self.rules.ask),
            deny: texts(&self.rules.deny),
            saved,
            ..PermissionsInfo::default()
        }
    }
}

/// Settings for the command tools.
#[derive(Default)]
pub(crate) struct Settings {
    /// Named project checks the model can run.
    pub(crate) checks: ProjectChecks,
    /// Host commands, or `None` when they are off or cannot be confined here.
    pub(crate) host: Option<Host>,
    /// Independent reviewer uses the session's selected configured connection.
    pub(crate) reviewer: Option<crate::models::State>,
    /// Use the provisioned verifier guest for bundled probes or isolated checks
    /// when task verification is disabled.
    pub(crate) bundled_probes: bool,
}

pub(crate) fn validate_project_checks(checks: &ProjectChecks) -> Result<(), crate::Failure> {
    if checks.len() > 16 {
        return Err("Configure at most 16 project checks".into());
    }
    for (name, check) in checks {
        if name.is_empty()
            || name.len() > 40
            || !name
                .bytes()
                .all(|byte| matches!(byte, b'a'..=b'z' | b'0'..=b'9' | b'-' | b'_'))
        {
            return Err(
                "Use lowercase letters, digits, hyphens, or underscores in check names".into(),
            );
        }
        Arguments::parse(&serde_json::json!({"argv":check.argv,"directory":check.directory}))?;
    }
    Ok(())
}

pub(crate) struct Commands {
    ledger: Ledger,
    path: PathBuf,
    readiness: Arc<crate::sandbox::Readiness>,
    host: Option<Host>,
}

/// Changing the profile cannot upgrade a pending request or expand an old
/// network grant into permission to use a signed-in account.
fn approval_issue(
    command: &CommandSummary,
    profile: rexy_protocol::PermissionProfile,
) -> Option<&'static str> {
    if command.state != CommandState::Pending || !crate::sandbox::on_host(&command.policy) {
        return None;
    }
    if command.snapshot != HOST_SNAPSHOT
        && !is_service(&command.argv)
        && !user_config::requested(command)
        && rexy_server::permissions::git::write(&command.argv).is_none()
    {
        return Some("This review used a retired permission. Withdraw it with X and request user configuration access.");
    }
    if profile == rexy_protocol::PermissionProfile::Restricted
        && command.policy != crate::sandbox::host_policy(false, false)
        && command.policy != OFFLINE_POLICY
        && rexy_server::permissions::git::write(&command.argv).is_none()
    {
        return Some("Restricted blocks this request. Withdraw it with X or switch profiles.");
    }
    None
}

impl Commands {
    pub(crate) fn open(
        database: &Path,
        readiness: Arc<crate::sandbox::Readiness>,
        host: Option<Host>,
    ) -> Result<Self, crate::Failure> {
        let path = database.with_extension("sqlite3-commands");
        let ledger = Ledger::open(&path)?;
        Ok(Self {
            ledger,
            path,
            readiness,
            host,
        })
    }

    pub(crate) fn list(&self, session: &str) -> rusqlite::Result<Vec<CommandSummary>> {
        self.ledger.list(session)
    }

    pub(crate) fn display_list(
        &self,
        session: &str,
        store: &harness_store::Store,
    ) -> rusqlite::Result<Vec<CommandSummary>> {
        let mut commands = self.list(session)?;
        if commands
            .iter()
            .any(|command| command.state == CommandState::Pending)
        {
            let arrival = store
                .latest_user_message(session)
                .ok()
                .flatten()
                .and_then(|(sequence, _)| store.message_arrival(session, sequence).ok().flatten());
            let profile = crate::mode::profile(store, session).unwrap_or_default();
            for command in commands
                .iter_mut()
                .filter(|command| command.state == CommandState::Pending)
            {
                let issue = approval_issue(command, profile);
                if let Some(permission) = &mut command.permission {
                    if let Some(arrival) = arrival {
                        permission.optional |= self.ledger.earlier(command.id, arrival)?;
                    }
                    if profile == rexy_protocol::PermissionProfile::Restricted {
                        permission.session_allowed = false;
                        permission.config_session_allowed = false;
                        permission.session_prefix = None;
                    }
                    if profile != rexy_protocol::PermissionProfile::Trusted {
                        permission.workspace_tool = None;
                    }
                    if let Some(message) = issue {
                        permission.reason = message.into();
                    }
                }
            }
        }
        Ok(commands)
    }

    pub(crate) fn pending_suggestion(&self) -> rusqlite::Result<Option<i64>> {
        self.ledger.pending_suggestion()
    }

    pub(crate) fn suggestions(&self) -> rusqlite::Result<Vec<ImprovementSuggestion>> {
        self.ledger.suggestions()
    }

    pub(crate) fn suggestion(&self, id: i64) -> rusqlite::Result<Option<ImprovementSuggestion>> {
        self.ledger.suggestion(id)
    }

    pub(crate) fn dismiss_suggestion(&self, id: i64) -> rusqlite::Result<bool> {
        self.ledger.dismiss_suggestion(id)
    }

    pub(crate) fn output(&self, session: &str, id: i64) -> rusqlite::Result<Option<CommandOutput>> {
        self.ledger.output(session, id)
    }

    /// Host command permissions and the allow rules saved for this workspace.
    pub(crate) fn permissions(&self) -> rusqlite::Result<PermissionsInfo> {
        let saved = self.ledger.saved_rules()?;
        let mut info = match &self.host {
            Some(host) => host.info(saved),
            None => PermissionsInfo {
                saved,
                ..PermissionsInfo::default()
            },
        };
        info.trusted_tools = self.ledger.trusted_tools()?;
        Ok(info)
    }

    pub(crate) fn untrust(&self, program: &str) -> rusqlite::Result<bool> {
        self.ledger.untrust(program)
    }

    pub(crate) fn session_permissions(
        &self,
        session: &str,
        profile: rexy_protocol::PermissionProfile,
        clear: bool,
    ) -> rusqlite::Result<PermissionsInfo> {
        let mut info = self.permissions()?;
        info.profile = Some(profile);
        info.session_grants = self.ledger.session_grants(session, clear)?;
        Ok(info)
    }

    /// Removes an allow rule saved with "always allow".
    pub(crate) fn forget_rule(&self, rule: &str) -> rusqlite::Result<bool> {
        self.ledger.forget_rule(rule)
    }

    pub(crate) fn approval_issue(
        &self,
        session: &str,
        id: i64,
        decision: CommandDecision,
        profile: rexy_protocol::PermissionProfile,
        workspace: &Path,
    ) -> rusqlite::Result<Option<&'static str>> {
        let Some(command) = self.ledger.get(session, id)? else {
            return Ok(None);
        };
        if let Some(reason) = approval_issue(&command, profile) {
            return Ok(Some(reason));
        }
        if command.state == CommandState::Pending && crate::sandbox::on_host(&command.policy) {
            let Some(host) = &self.host else {
                return Ok(Some("Host commands are disabled."));
            };
            return Ok(profile::recheck(&command, decision, profile, host, workspace).err());
        }
        Ok(None)
    }

    pub(crate) fn decide(
        &mut self,
        session: &str,
        id: i64,
        snapshot: &str,
        decision: CommandDecision,
    ) -> rusqlite::Result<bool> {
        if decision == CommandDecision::Withdraw {
            return self.ledger.withdraw(session, id, snapshot);
        }
        let command = self.ledger.get(session, id)?;
        let host_policy = command.as_ref().and_then(|command| {
            if probe_policy(&command.policy).is_some() && self.readiness.can_offer_commands() {
                return Some(command.policy.clone());
            }
            self.host
                .as_ref()
                .filter(|_| crate::sandbox::on_host(&command.policy))
                .map(|host| host.pending_policy(command))
        });
        if !self.readiness.can_offer_commands()
            && host_policy.is_none()
            && decision == CommandDecision::Approve
        {
            return Ok(false);
        }
        self.ledger
            .decide(session, id, snapshot, decision, host_policy.as_deref())
    }

    pub(crate) fn worker(
        &self,
        workspace: Arc<Workspace>,
        stop: Arc<AtomicBool>,
        history: crate::workspace_history::History,
    ) -> Result<JoinHandle<()>, crate::Failure> {
        let readiness = self.readiness.clone();
        let host = self.host.clone();
        let ledger = Ledger::open(&self.path)?.with_history(history);
        let lock_path = self.path.with_extension("sqlite3-command-lock");
        Ok(thread::Builder::new()
            .name("rexy-commands".into())
            .spawn(move || {
                let place = Place {
                    workspace: &workspace,
                    host: host.as_ref(),
                };
                if let Err(error) = run(ledger, &lock_path, place, &stop, &readiness) {
                    eprintln!("Rexy command runner: {error}");
                }
            })?)
    }
}

fn register(
    gateway: &mut Gateway<'_>,
    path: &Path,
    workspace: Arc<Workspace>,
    readiness: Arc<crate::sandbox::Readiness>,
    access: &Arc<crate::access::Access>,
    history: crate::workspace_history::History,
    settings: Settings,
) -> Result<(), crate::Failure> {
    let reviews = Ledger::open(path)?;
    gateway.set_reply_guard(move |request| reviews.reply_guard(request));
    let edits = crate::edits::Edits::open(path, workspace.clone())?;
    gateway.register_turn_tool(tools::Propose::new(
        Ledger::open(path)?.with_history(history),
        workspace,
        readiness,
        edits,
        access.clone(),
        settings,
    ))?;
    gateway.register_turn_tool(tools::ResultTool::new(Ledger::open(path)?))?;
    gateway.register_turn_tool(tools::StopTool::new(Ledger::open(path)?))?;
    Ok(())
}

pub(crate) fn register_worker(
    gateway: &mut Gateway<'_>,
    database: &Path,
    workspace: Arc<Workspace>,
    readiness: Arc<crate::sandbox::Readiness>,
    access: &Arc<crate::access::Access>,
    history: crate::workspace_history::History,
    settings: Settings,
) -> Result<(), crate::Failure> {
    register(
        gateway,
        &database.with_extension("sqlite3-commands"),
        workspace,
        readiness,
        access,
        history,
        settings,
    )
}

const OFFLINE_POLICY: &str = "Host v1 · workspace write · network off · local request";
pub(crate) const ESCALATED_POLICY: &str =
    "Host v1 · outside sandbox · full user and network access · once";
pub(crate) const REVIEWED_ESCALATION: &str =
    "Host v1 · allowed by rule · outside sandbox · full user and network access · independent review";
pub(crate) const AUTOMATIC_LOOPBACK: &str =
    "Host v1 · allowed by rule · workspace write · TCP loopback only";
pub(crate) const LOOPBACK_POLICY: &str = "Host v1 · workspace write · TCP loopback only";

fn is_service(argv: &[String]) -> bool {
    argv.first()
        .is_some_and(|program| program == service::PROGRAM)
}

#[derive(Clone, Copy, PartialEq, Deserialize)]
#[serde(rename_all = "snake_case")]
enum AccessRequest {
    Network,
    Loopback,
}

#[derive(Clone, Copy, Default, PartialEq, Deserialize)]
#[serde(rename_all = "snake_case")]
enum SandboxPermissions {
    #[default]
    UseDefault,
    RequireEscalated,
}

#[derive(Default, Deserialize)]
#[serde(deny_unknown_fields)]
struct Arguments {
    #[serde(default)]
    sandbox_permissions: SandboxPermissions,
    justification: Option<String>,
    access: Option<AccessRequest>,
    #[serde(default)]
    user_config: bool,
    argv: Vec<String>,
    #[serde(default = "root")]
    directory: String,
    edit_id: Option<i64>,
    preview: Option<bool>,
    #[serde(default)]
    verification: bool,
    #[serde(default)]
    outputs: Vec<String>,
    external_input: Option<String>,
    https_origin: Option<String>,
    resume: Option<bool>,
    #[serde(default)]
    background: bool,
}

fn root() -> String {
    ".".into()
}

impl Arguments {
    fn escalated(&self) -> bool {
        self.sandbox_permissions == SandboxPermissions::RequireEscalated
    }

    fn resumes(&self, policy: &str) -> bool {
        self.background
            || (!crate::sandbox::automatic(policy)
                && self.resume.unwrap_or_else(|| {
                    (crate::sandbox::on_host(policy) || probe_policy(policy).is_some())
                        && self.preview == Some(false)
                }))
    }

    fn multiline(&self) -> bool {
        self.argv.iter().skip(1).any(|arg| arg.contains('\n'))
    }

    fn parse(value: &serde_json::Value) -> Result<Self, &'static str> {
        let args: Self =
            serde_json::from_value(value.clone()).map_err(|_| "invalid_command_arguments")?;
        let multiline = args.multiline();
        if args.escalated() {
            if args.justification.as_deref().is_none_or(|reason| {
                reason.trim().is_empty()
                    || reason.len() > 512
                    || reason.chars().any(crate::review_character_is_hidden)
            }) {
                return Err("command_escalation_requires_justification");
            }
            if args.user_config
                || args.access.is_some()
                || args.background
                || is_service(&args.argv)
            {
                return Err("invalid_command_access");
            }
        } else if args.justification.is_some() {
            return Err("invalid_command_access");
        }
        let access_error = if multiline {
            "multiline_command_use_single_line_or_script"
        } else {
            "invalid_command_access"
        };
        if (args.user_config || multiline)
            && (args.background
                || args
                    .argv
                    .first()
                    .is_none_or(|name| !rexy_server::permissions::direct_program(name))
                || args.access == Some(AccessRequest::Loopback)
                || is_service(&args.argv))
        {
            return Err(access_error);
        }
        let service = is_service(&args.argv);
        if (service || args.user_config || multiline || args.access.is_some() || args.escalated())
            && (args.edit_id.is_some()
                || args.verification
                || !args.outputs.is_empty()
                || args.external_input.is_some()
                || args.https_origin.is_some()
                || (service && (args.background || args.access.is_some() || args.directory != "."))
                || rexy_server::permissions::git::write(&args.argv).is_some())
        {
            return Err(access_error);
        }
        if args.argv.iter().map(String::len).sum::<usize>() > MAX_ARG_BYTES {
            return Err("command_argv_exceeds_1600_bytes_shorten_or_run_script_by_path");
        }
        if args.argv.is_empty()
            || args.argv[0].trim().is_empty()
            || args.argv[0].contains('\n')
            || args.argv.len() > 24
            || args.argv.iter().any(|arg| {
                arg.chars()
                    .any(|ch| ch != '\n' && crate::review_character_is_hidden(ch))
            })
            || args
                .directory
                .chars()
                .any(crate::review_character_is_hidden)
            || args.edit_id.is_some_and(|id| id <= 0)
            || (args.verification
                && (args.preview != Some(false)
                    || args.edit_id.is_some()
                    || !args.outputs.is_empty()
                    || args.external_input.is_some()
                    || args.https_origin.is_some()))
            || args.external_input.as_ref().is_some_and(|path| {
                args.preview != Some(false)
                    || path.len() > 512
                    || path.chars().any(crate::review_character_is_hidden)
                    || !Path::new(path).is_absolute()
            })
            || args.https_origin.as_ref().is_some_and(|origin| {
                args.preview != Some(false)
                    || origin.len() > 255
                    || origin.chars().any(crate::review_character_is_hidden)
            })
            || args.outputs.len() > 8
            || (!args.outputs.is_empty() && (args.preview != Some(false) || args.edit_id.is_some()))
            || args.outputs.iter().enumerate().any(|(index, path)| {
                !crate::workspace::automatic_write_path(path)
                    || args.outputs[..index].contains(path)
            })
            || (args.directory != "." && !crate::workspace::valid_path(&args.directory))
            || (args.background && !args.runs_in_background())
        {
            return Err("invalid_command_arguments");
        }
        Ok(args)
    }
}

impl Arguments {
    /// A background command runs now on the host: it cannot wait for a
    /// preview, change a staged copy, publish outputs or use special access.
    fn runs_in_background(&self) -> bool {
        self.preview == Some(false)
            && !self.escalated()
            && !self.user_config
            && !self.multiline()
            && !is_service(&self.argv)
            && self.edit_id.is_none()
            && !self.verification
            && self.outputs.is_empty()
            && self.external_input.is_none()
            && self.https_origin.is_none()
            && self.resume != Some(false)
    }
}

pub(crate) fn failure_signature(exit_code: i32, stderr: &str) -> String {
    let line = stderr
        .lines()
        .find(|line| !line.trim().is_empty())
        .unwrap_or_default();
    let text: String = line
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ")
        .chars()
        .take(240)
        .collect();
    format!("{exit_code}:{text}")
}

/// Where approved commands run.
#[derive(Clone, Copy)]
struct Place<'a> {
    workspace: &'a Workspace,
    host: Option<&'a Host>,
}

fn run(
    mut ledger: Ledger,
    lock_path: &Path,
    place: Place<'_>,
    stop: &AtomicBool,
    readiness: &crate::sandbox::Readiness,
) -> Result<(), crate::Failure> {
    let lock = OpenOptions::new()
        .create(true)
        .truncate(false)
        .read(true)
        .write(true)
        .open(lock_path)?;
    loop {
        if stop.load(Ordering::Relaxed) {
            return Ok(());
        }
        match lock.try_lock() {
            Ok(()) => break,
            Err(TryLockError::WouldBlock) => thread::park_timeout(Duration::from_millis(150)),
            Err(TryLockError::Error(error)) => return Err(error.into()),
        }
    }
    // A process owns the lock for the lifetime of its command worker.
    // Only the new owner can settle abandoned claims.
    ledger.recover_running()?;
    if let Err(error) = ledger.dispatch_findings() {
        eprintln!("Could not recover related findings: {error}");
    }
    while !stop.load(Ordering::Relaxed) {
        if let Err(error) = ledger.dispatch_resumptions() {
            eprintln!("Could not resume a command session: {error}");
            thread::park_timeout(Duration::from_secs(1));
        }
        if let Some(command) = ledger.claim(readiness.ready())? {
            let (state, output) = if crate::sandbox::on_host(&command.policy) {
                execute_on_host(&ledger, &command, place, stop)
            } else {
                execute(&ledger, &command, place, stop, readiness)
            };
            ledger.finish(command.id, state, &output)?;
        } else {
            thread::park_timeout(Duration::from_millis(125));
        }
    }
    Ok(())
}

fn execute(
    ledger: &Ledger,
    command: &CommandSummary,
    place: Place<'_>,
    stop: &AtomicBool,
    readiness: &crate::sandbox::Readiness,
) -> (&'static str, CommandOutput) {
    let workspace = place.workspace;
    let probe = probe_policy(&command.policy);
    if command.policy != POLICY && probe.is_none() {
        return (
            "stale",
            detail("The sandbox policy changed. Request a new approval."),
        );
    }
    let allow = Instant::now();
    let cancelled = Cell::new(false);
    let next = Cell::new(allow);
    let stopping = || {
        let now = Instant::now();
        if now >= next.get() {
            next.set(now + Duration::from_millis(25));
            cancelled.set(ledger.cancelled(command.id).unwrap_or(true));
        }
        stop.load(Ordering::Relaxed) || cancelled.get()
    };
    let snapshot = workspace.stage(&|| stopping() || allow.elapsed() >= Duration::from_secs(20));
    if stopping() {
        return stopped(cancelled.get());
    }
    let snapshot = match snapshot {
        Ok(snapshot) => snapshot,
        Err(error) => {
            eprintln!("Rexy staging: {error}");
            return ("failed", detail("The workspace could not be staged."));
        }
    };
    let binding = ledger
        .session(command.id)
        .map_err(|error| -> crate::Failure { error.into() })
        .and_then(|session| {
            crate::edits::stage_edit(ledger.database(), &session, command.edit_id, &snapshot)
        });
    if binding.as_deref().ok() != Some(command.snapshot.as_str()) {
        return (
            "stale",
            detail("The workspace changed. Request a new approval."),
        );
    }
    let git = crate::workspace_history::git::observe(workspace.path(), &command.directory);
    if let Err(error) = ledger.observe_git(command.id, git.as_ref()) {
        eprintln!("Could not record command Git metadata: {error}");
    }
    let mut reviewed;
    let command = if let Some(policy) = probe {
        let directory = workspace.path().join(&command.directory);
        let placement = rexy_server::permissions::risk::Place {
            workspace: workspace.path(),
            directory: &directory,
        };
        if place.host.is_none_or(|host| {
            rexy_server::permissions::check(&command.argv, &host.rules, placement).decision
                == rexy_server::permissions::Decision::Deny
        }) || readiness.wait_bound_probe(Some(policy), &stopping).is_err()
        {
            return (
                "stale",
                detail("The permissions or guest changed. Request a new check."),
            );
        }
        reviewed = command.clone();
        reviewed.policy = policy.into();
        &reviewed
    } else {
        command
    };
    let run = run_staged(&snapshot, command, false, &stopping);
    match run {
        Ok((CommandState::Cancelled, _)) => stopped(cancelled.get()),
        Ok((CommandState::Succeeded, output)) => ("succeeded", output),
        Ok((_, output)) => ("failed", output),
        Err(error) => {
            eprintln!("Rexy execution: {error}");
            (
                "failed",
                detail("The native sandbox could not start the command."),
            )
        }
    }
}

/// Keep the tail of verbose preflight output in the development VM. This
/// adapter serves workspace commands and private checks. The task evidence collector
/// continues to use `run_approved` directly with its original output limits.
fn run_staged(
    snapshot: &crate::workspace::Snapshot,
    command: &CommandSummary,
    writable: bool,
    stopping: &impl Fn() -> bool,
) -> std::io::Result<(CommandState, CommandOutput)> {
    #[cfg(target_os = "macos")]
    if command
        .policy
        .starts_with(crate::sandbox::VERIFICATION_POLICY_PREFIX)
    {
        let mut bounded = command.clone();
        bounded.argv.splice(
            ..0,
            [
                "/usr/bin/python3".into(),
                "-I".into(),
                "-c".into(),
                include_str!("commands/preflight.py").into(),
            ],
        );
        return crate::sandbox::run_approved(snapshot, &bounded, writable, stopping);
    }
    crate::sandbox::run_approved(snapshot, command, writable, stopping)
}

/// Runs an approved host command in the live workspace, if the host policy
/// it was approved under still applies.
fn execute_on_host(
    ledger: &Ledger,
    command: &CommandSummary,
    place: Place<'_>,
    stop: &AtomicBool,
) -> (&'static str, CommandOutput) {
    let Some(host) = place
        .host
        .filter(|host| host.pending_policy(command) == command.policy)
    else {
        return (
            "stale",
            detail("The host command policy changed. Request a new approval."),
        );
    };
    let directory = place.workspace.path().join(&command.directory);
    let verdict = rexy_server::permissions::check(
        &command.argv,
        &host.rules,
        rexy_server::permissions::risk::Place {
            workspace: place.workspace.path(),
            directory: &directory,
        },
    );
    if verdict.decision == rexy_server::permissions::Decision::Deny {
        return (
            "stale",
            detail("The current command policy refuses this command."),
        );
    }
    let cancelled = Cell::new(false);
    let next = Cell::new(Instant::now());
    let stopping = || {
        let now = Instant::now();
        if now >= next.get() {
            next.set(now + Duration::from_millis(25));
            cancelled.set(ledger.cancelled(command.id).unwrap_or(true));
        }
        stop.load(Ordering::Relaxed) || cancelled.get()
    };
    if is_service(&command.argv) {
        if stopping() {
            return stopped(cancelled.get());
        }
        return match service::lookup(&host.services, &command.argv) {
            Some(operation) => operation.execute(&command.argv),
            None => ("stale", detail("The service is no longer configured.")),
        };
    }
    let git = crate::workspace_history::git::observe(place.workspace.path(), &command.directory);
    if let Err(error) = ledger.observe_git(command.id, git.as_ref()) {
        eprintln!("Could not record command Git metadata: {error}");
    }
    let last_output = Cell::new(Instant::now());
    let notified = Cell::new(false);
    let monitor = || {
        if stopping() {
            return true;
        }
        if !notified.get() && last_output.get().elapsed() >= background::QUIET {
            match ledger.notify_quiet(command.id) {
                Ok(()) => notified.set(true),
                Err(error) => {
                    last_output.set(Instant::now());
                    eprintln!("Could not report quiet command: {error}");
                }
            }
        }
        false
    };
    match crate::sandbox::run_on_host_with_progress(
        place.workspace.path(),
        command,
        host.network_for(&command.argv)
            && command.policy != OFFLINE_POLICY
            && command.policy != LOOPBACK_POLICY,
        Some(&host.tools),
        &monitor,
        &|stdout, stderr| {
            last_output.set(Instant::now());
            ledger.progress(command.id)(stdout, stderr);
        },
    ) {
        Ok((CommandState::Cancelled, _)) => stopped(cancelled.get()),
        Ok((CommandState::Succeeded, output)) => ("succeeded", output),
        Ok((CommandState::Stale, output)) => ("stale", output),
        Ok((_, output)) => ("failed", output),
        Err(error) => {
            eprintln!("Rexy host command: {error}");
            ("failed", detail("The host command could not start."))
        }
    }
}

fn stopped(requested: bool) -> (&'static str, CommandOutput) {
    if requested {
        ("cancelled", detail("Cancelled by the operator."))
    } else {
        (
            "interrupted",
            detail("The command stopped when the server shut down."),
        )
    }
}

fn detail(detail: &str) -> CommandOutput {
    CommandOutput {
        exit_code: None,
        detail: detail.into(),
        stdout: String::new(),
        stderr: String::new(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[cfg(target_os = "macos")]
    #[test]
    fn verbose_preflight_keeps_both_tails_and_the_child_exit_code() -> std::io::Result<()> {
        let python = "/usr/bin/python3";
        let result = std::process::Command::new(python)
            .args(["-I", "-c", include_str!("commands/preflight.py"), python, "-I", "-c",
                "import sys; print('x' * 90000, sys.argv[1]); print('y' * 90000, 'error', file=sys.stderr); sys.exit(7)",
                "literal $argument"])
            .output()?;
        assert_eq!(result.status.code(), Some(7));
        for stream in [&result.stdout, &result.stderr] {
            assert_eq!(stream.len(), 16 * 1024);
            assert!(stream.starts_with(b"[earlier output omitted]\n"));
        }
        assert!(result.stdout.ends_with(b"literal $argument\n"));
        assert!(result.stderr.ends_with(b"error\n"));
        Ok(())
    }

    #[test]
    fn operator_and_model_use_the_same_resource_requests() -> Result<(), crate::Failure> {
        for line in [
            "--user-config --network example list",
            "--network --user-config example list",
        ] {
            let input: serde_json::Value = serde_json::from_slice(&operator_arguments(line)?)?;
            let command = Arguments::parse(&input)?;
            assert_eq!(command.argv, ["example", "list"]);
            assert!(command.user_config && command.access == Some(AccessRequest::Network));
        }
        let plain: serde_json::Value =
            serde_json::from_slice(&operator_arguments("example --network")?)?;
        let command = Arguments::parse(&plain)?;
        assert!(!command.user_config && command.access.is_none());
        assert_eq!(command.argv, ["example", "--network"]);
        Ok(())
    }

    #[test]
    fn command_limit_counts_utf8_bytes_across_all_arguments() {
        // Include a multibyte character so a character count would accept both calls.
        let script = format!(
            "{}é",
            "x".repeat(MAX_ARG_BYTES - "python3".len() - "-c".len() - "é".len())
        );
        let command = |text: &str| json!({"argv":["python3","-c",text],"preview":false});
        assert!(Arguments::parse(&command(&script)).is_ok());
        assert_eq!(
            Arguments::parse(&command(&format!("{script}x"))).err(),
            Some("command_argv_exceeds_1600_bytes_shorten_or_run_script_by_path")
        );
    }

    #[test]
    fn multiline_interpreters_report_how_to_recover_without_granting_access() {
        for program in ["python3", "bash", "sh"] {
            let rejected = json!({"argv":[program,"-c","first\nsecond"],"preview":false});
            assert_eq!(
                Arguments::parse(&rejected).err(),
                Some("multiline_command_use_single_line_or_script")
            );
            let retry = json!({"argv":[program,"script"],"preview":false});
            assert!(Arguments::parse(&retry).is_ok());
            let denied = json!({"argv":[program,"script"],"user_config":true});
            assert_eq!(
                Arguments::parse(&denied).err(),
                Some("invalid_command_access")
            );
        }
    }

    #[test]
    fn direct_text_arguments_keep_line_breaks_and_reject_hidden_controls() {
        assert!(Arguments::parse(&json!({"argv":["example","publish","first\nsecond"]})).is_ok());
        for argument in ["first\rline", "a\u{202e}b", "a\u{001b}b"] {
            assert!(Arguments::parse(&json!({"argv":["example",argument]})).is_err());
        }
        assert!(Arguments::parse(&json!({"argv":["sh","-c","date\nid"]})).is_err());
        for program in ["./example", "env", "sudo", "python3", "bash", "bad\nname"] {
            assert!(
                Arguments::parse(&json!({"argv":[program,"test"],"user_config":true})).is_err()
            );
        }
        for mut input in [
            json!({"background":true}),
            json!({"verification":true}),
            json!({"access":"loopback"}),
            json!({"edit_id":1}),
        ] {
            input["argv"] = json!(["example", "list"]);
            input["user_config"] = true.into();
            input["preview"] = false.into();
            assert!(Arguments::parse(&input).is_err());
        }
    }
}
