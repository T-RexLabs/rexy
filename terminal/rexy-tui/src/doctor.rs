//! Read-only inspection of paths selected at terminal startup.

use std::{
    fs,
    io::{self, Write},
    path::Path,
};

use rexy_protocol::state::{default_server_config_path, default_state_dir};
use serde::Serialize;

use crate::{ui, Args};

#[derive(Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
enum Status {
    Present,
    NotCreated,
    OptionalMissing,
    Missing,
    WrongType,
    Unavailable,
    Disabled,
    NotChecked,
}

impl Status {
    fn is_problem(self) -> bool {
        matches!(self, Self::Missing | Self::WrongType | Self::Unavailable)
    }

    fn label(self) -> &'static str {
        match self {
            Self::Present => "present",
            Self::NotCreated => "not created",
            Self::OptionalMissing => "optional, absent",
            Self::Missing => "missing",
            Self::WrongType => "wrong type",
            Self::Unavailable => "unavailable",
            Self::Disabled => "disabled",
            Self::NotChecked => "not checked",
        }
    }
}

#[derive(Serialize)]
struct Check {
    id: &'static str,
    label: &'static str,
    source: &'static str,
    status: Status,
    path: Option<String>,
    detail: String,
}

impl Check {
    fn new(id: &'static str, label: &'static str, source: &'static str) -> Self {
        Self {
            id,
            label,
            source,
            status: Status::NotChecked,
            path: None,
            detail: String::new(),
        }
    }

    fn finding(mut self, status: Status, path: Option<&Path>, detail: impl Into<String>) -> Self {
        self.status = status;
        self.path = path.map(|path| path.to_string_lossy().into_owned());
        self.detail = detail.into();
        self
    }

    fn inspect(self, path: &Path, kind: Kind, when_missing: Status, hint: &str) -> Self {
        let expected = kind.label();
        let (status, detail) = match fs::metadata(path) {
            Ok(metadata) if kind.matches(&metadata) => {
                (Status::Present, format!("Found a {expected}."))
            }
            Ok(_) => (Status::WrongType, format!("Expected a {expected}. {hint}")),
            Err(error) if error.kind() == io::ErrorKind::NotFound && path.is_symlink() => (
                Status::Unavailable,
                "The symbolic link has no target. Repair the link or select another path.".into(),
            ),
            Err(error) if error.kind() == io::ErrorKind::NotFound => {
                (when_missing, hint.to_owned())
            }
            Err(error) => (
                Status::Unavailable,
                format!("Cannot inspect metadata: {error}. {hint}"),
            ),
        };
        self.finding(status, Some(path), detail)
    }
}

#[derive(Clone, Copy)]
enum Kind {
    Directory,
    File,
}

impl Kind {
    fn label(self) -> &'static str {
        match self {
            Self::Directory => "directory",
            Self::File => "regular file",
        }
    }

    fn matches(self, metadata: &fs::Metadata) -> bool {
        match self {
            Self::Directory => metadata.is_dir(),
            Self::File => metadata.is_file(),
        }
    }
}

#[derive(Serialize)]
struct Report {
    checks: Vec<Check>,
    problem_count: usize,
    not_checked: &'static [&'static str],
}

impl Report {
    fn inspect(args: &Args) -> Self {
        let mut checks = vec![ui_config(args)];
        if let Some(target) = &args.attach {
            checks.push(Check::new("attach", "Attach target", "--attach").finding(
                Status::NotChecked,
                Some(target),
                "Doctor does not connect to a running server or inspect its paths.",
            ));
        } else {
            checks.extend([
                Check::new("workspace", "Workspace", "--workspace or current directory").inspect(
                    &args.workspace,
                    Kind::Directory,
                    Status::Missing,
                    "Pass an existing directory with --workspace.",
                ),
                state_dir(args),
                server(args),
                server_config(args),
            ]);
        }

        let problem_count = checks
            .iter()
            .filter(|check| check.status.is_problem())
            .count();
        Self {
            checks,
            problem_count,
            not_checked: &[
                "State writability and contents, UI preferences, and project trust",
                "Lua contents, effective settings, and extension loading",
                "Helper execution, compatibility, and server connectivity",
                "Provider credentials, network access, and model availability",
                "Host command execution, sandbox readiness, and task verification",
            ],
        }
    }

    fn write_text(&self, out: &mut impl Write) -> io::Result<()> {
        writeln!(out, "Rexy doctor — local startup paths")?;
        for check in &self.checks {
            write!(
                out,
                "  {}: {} ({})",
                check.label,
                check.status.label(),
                check.source
            )?;
            if let Some(path) = &check.path {
                write!(out, " — {path:?}")?;
            }
            writeln!(out, "\n    {}", check.detail)?;
        }
        writeln!(out, "\nNot checked:")?;
        for item in self.not_checked {
            writeln!(out, "  - {item}")?;
        }
        writeln!(out, "\nPath problems found: {}", self.problem_count)
    }
}

fn ui_config(args: &Args) -> Check {
    let explicit = args.ui_config.as_deref();
    let (source, when_missing, hint) = if explicit.is_some() {
        (
            "--ui-config",
            Status::Missing,
            "Pass an existing file or omit --ui-config.",
        )
    } else {
        (
            "platform default",
            Status::OptionalMissing,
            "No custom UI file is required.",
        )
    };

    let check = Check::new("ui_config", "Terminal UI configuration", source);
    match ui::startup_path(explicit, args.offline) {
        Some(path) => check.inspect(&path, Kind::File, when_missing, hint),
        None if args.offline => check.finding(
            Status::Disabled,
            None,
            "--offline skips the default ui.lua; --ui-config still works.",
        ),
        None => check.finding(
            Status::NotChecked,
            None,
            "No default path could be resolved; use --ui-config to select a file.",
        ),
    }
}

fn state_dir(args: &Args) -> Check {
    let (source, selected) = match &args.state_dir {
        Some(path) => ("--state-dir", Ok(path.clone())),
        None => ("platform default", default_state_dir()),
    };
    let check = Check::new("state_dir", "State directory", source);
    match selected {
        Ok(path) => check.inspect(
            &path,
            Kind::Directory,
            Status::NotCreated,
            "Normal startup may create this directory; use --state-dir to select another location.",
        ),
        Err(error) => check.finding(Status::Unavailable, None, error.to_string()),
    }
}

fn server(args: &Args) -> Check {
    let source = if args.server.is_some() {
        "--server"
    } else {
        "beside the terminal executable"
    };
    let check = Check::new("server", "Workspace server", source);
    match args.server_path() {
        // A bare program name is not necessarily relative to the working directory.
        Ok(path) if path.file_name() == Some(path.as_os_str()) => check.finding(
            Status::NotChecked,
            Some(&path),
            "Bare program name; pass an absolute --server path to inspect the file.",
        ),
        Ok(path) => check.inspect(&path, Kind::File, Status::Missing, "Install rexy-server beside rexy or pass its path with --server."),
        Err(error) => check.finding(Status::Unavailable, None, format!("Cannot locate the terminal executable: {error}. Pass --server with an absolute path.")),
    }
}

fn server_config(args: &Args) -> Check {
    let label = "Server user configuration";
    if let Some(path) = &args.config {
        return Check::new("server_config", label, "--config").inspect(
            path,
            Kind::File,
            Status::Missing,
            "Pass an existing Lua file or omit --config.",
        );
    }
    if args.offline && !args.workspace_trust.workspace_config {
        return Check::new("server_config", label, "--offline").finding(
            Status::Disabled,
            None,
            "Offline startup skips init.lua unless --config or --workspace-config is set.",
        );
    }

    let check = Check::new(
        "server_config",
        label,
        "platform default (client environment)",
    );
    match default_server_config_path() {
        Some(path) => check.inspect(
            &path,
            Kind::File,
            Status::OptionalMissing,
            "The default init.lua is optional; use --config to select another file.",
        ),
        None => check.finding(
            Status::OptionalMissing,
            None,
            "No default path could be resolved; use --config to select a file.",
        ),
    }
}

pub(crate) fn run(args: &Args, json: bool) -> io::Result<()> {
    let report = Report::inspect(args);
    let mut out = io::stdout().lock();
    if json {
        serde_json::to_writer_pretty(&mut out, &report)?;
        writeln!(out)?;
    } else {
        report.write_text(&mut out)?;
    }
    out.flush()?;

    if report.problem_count == 0 {
        Ok(())
    } else {
        Err(io::Error::other(
            "Doctor found startup path problems; see the report.",
        ))
    }
}
