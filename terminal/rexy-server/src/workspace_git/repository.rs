use super::{FAILED, INTERRUPTED};
use crate::{workspace, workspace_history::git};
use std::{
    fs::{self, File, Metadata},
    io::{self, Read, Seek, SeekFrom},
    path::{Path, PathBuf},
    process::{Command, ExitStatus, Stdio},
    thread,
    time::Duration,
};

const MAX_OUTPUT: usize = 48 * 1024;
const UNSUPPORTED: &str = "workspace_git_metadata_unavailable";

pub(super) struct Repository {
    pub(super) root: PathBuf,
    metadata: PathBuf,
    common: PathBuf,
}

impl Repository {
    pub(super) fn find(scope: &Path, directory: &str) -> Result<Self, &'static str> {
        let requested = scope.join(directory);
        for root in requested
            .ancestors()
            .take_while(|root| root.starts_with(scope))
        {
            let marker = root.join(".git");
            let Some(details) = metadata(&marker)? else {
                continue;
            };
            let git_dir = if details.is_dir() {
                marker
            } else {
                read_link_file(&marker, "gitdir: ", scope)?
            };
            let shared = git_dir.join("commondir");
            let common = if metadata(&shared)?.is_some() {
                read_link_file(&shared, "", scope)?
            } else {
                git_dir.clone()
            };
            return Ok(Self {
                root: root.into(),
                metadata: git_dir,
                common,
            });
        }
        Err("workspace_git_repository_unavailable")
    }

    pub(super) fn validate(&self, stop: &impl Fn() -> bool) -> Result<(), &'static str> {
        for name in [
            "HEAD",
            "config",
            "config.worktree",
            "index",
            "packed-refs",
            "shallow",
        ] {
            for root in [&self.metadata, &self.common] {
                if metadata(&root.join(name))?.is_some_and(|details| !details.is_file()) {
                    return Err(UNSUPPORTED);
                }
            }
        }
        for directory in ["objects", "refs", "reftable", "info"] {
            check_data_tree(&self.common.join(directory), stop)?;
        }
        if self.metadata != self.common {
            for directory in ["refs", "reftable"] {
                check_data_tree(&self.metadata.join(directory), stop)?;
            }
        }
        for entry in fs::read_dir(&self.metadata).map_err(|_| UNSUPPORTED)? {
            if stop() {
                return Err(INTERRUPTED);
            }
            let entry = entry.map_err(|_| UNSUPPORTED)?;
            if entry
                .file_name()
                .to_string_lossy()
                .starts_with("sharedindex.")
                && !metadata(&entry.path())?.is_some_and(|details| details.is_file())
            {
                return Err(UNSUPPORTED);
            }
        }
        for name in ["objects/info/alternates", "objects/info/http-alternates"] {
            if metadata(&self.common.join(name))?.is_some() {
                return Err(UNSUPPORTED);
            }
        }
        Ok(())
    }

    pub(super) fn check_config(
        &self,
        reads_worktree: bool,
        stop: &impl Fn() -> bool,
    ) -> Result<(), &'static str> {
        self.check_settings(reads_worktree, false, stop)
    }

    pub(super) fn check_write_config(&self, stop: &impl Fn() -> bool) -> Result<(), &'static str> {
        for name in ["hooks", "modules", "worktrees", "logs"] {
            if metadata(&self.metadata.join(name))?.is_some_and(|entry| !entry.is_dir()) {
                return Err(UNSUPPORTED);
            }
        }
        self.check_settings(true, true, stop)
    }

    fn check_settings(
        &self,
        reads_worktree: bool,
        writing: bool,
        stop: &impl Fn() -> bool,
    ) -> Result<(), &'static str> {
        for path in [
            self.common.join("config"),
            self.metadata.join("config.worktree"),
        ] {
            if metadata(&path)?.is_none() {
                continue;
            }
            let mut command = git::command(&self.root);
            command
                .args([
                    "config",
                    "--no-includes",
                    "--null",
                    "--name-only",
                    "--list",
                    "--file",
                ])
                .arg(path);
            let captured = capture(command, stop)?;
            if !captured.success
                || captured.limited
                || captured.text.split('\0').any(|key| {
                    key.starts_with("include.")
                        || key.starts_with("includeif.")
                        || reads_worktree && key.starts_with("filter.")
                        || writing && !super::write::supported_key(key)
                })
            {
                return Err(UNSUPPORTED);
            }
        }
        Ok(())
    }

    pub(super) fn command(&self) -> Command {
        let mut command = git::command(&self.root);
        let null_device = if cfg!(windows) { "NUL" } else { "/dev/null" };
        command
            .env("GIT_DIR", &self.metadata)
            .env("GIT_COMMON_DIR", &self.common)
            .env("GIT_WORK_TREE", &self.root)
            .env("GIT_ALLOW_PROTOCOL", "")
            .env("GIT_NO_LAZY_FETCH", "1")
            .env("GIT_TERMINAL_PROMPT", "0")
            .args([
                "--no-pager",
                "--no-replace-objects",
                "-c",
                "core.fsmonitor=false",
                "-c",
                "core.untrackedCache=false",
                "-c",
                "core.commitGraph=false",
                "-c",
                "diff.external=",
            ])
            .arg("-c")
            .arg(format!("core.attributesFile={null_device}"))
            .arg("-c")
            .arg(format!("core.excludesFile={null_device}"))
            .arg("-c")
            .arg(format!("diff.orderFile={null_device}"));
        command
    }
}

fn read_link_file(path: &Path, prefix: &str, scope: &Path) -> Result<PathBuf, &'static str> {
    let mut content = String::new();
    File::open(path)
        .and_then(|file| file.take(4097).read_to_string(&mut content))
        .map_err(|_| UNSUPPORTED)?;
    if content.len() > 4096 {
        return Err(UNSUPPORTED);
    }
    let destination = content
        .trim_end_matches(['\n', '\r'])
        .strip_prefix(prefix)
        .ok_or(UNSUPPORTED)?;
    let path = path.parent().ok_or(UNSUPPORTED)?.join(destination);
    let path = path.canonicalize().map_err(|_| UNSUPPORTED)?;
    let relative = path
        .strip_prefix(scope)
        .map_err(|_| "workspace_git_metadata_outside_workspace")?;
    for part in relative {
        if part == ".git" {
            return path.is_dir().then_some(path).ok_or(UNSUPPORTED);
        }
        if !part.to_str().is_some_and(workspace::valid_path) {
            return Err(UNSUPPORTED);
        }
    }
    Err(UNSUPPORTED)
}

fn metadata(path: &Path) -> Result<Option<Metadata>, &'static str> {
    match fs::symlink_metadata(path) {
        Ok(info) if !is_link(&info) && (info.is_dir() || info.is_file()) => Ok(Some(info)),
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(None),
        _ => Err(UNSUPPORTED),
    }
}

fn is_link(info: &Metadata) -> bool {
    #[cfg(windows)]
    {
        use std::os::windows::fs::MetadataExt;
        if info.file_attributes() & 0x0400 != 0 {
            return true;
        }
    }
    info.is_symlink()
}

fn check_data_tree(root: &Path, stop: &impl Fn() -> bool) -> Result<(), &'static str> {
    let mut pending = Vec::new();
    if metadata(root)?.is_some_and(|details| details.is_dir()) {
        pending.push(root.into());
    }
    while let Some(directory) = pending.pop() {
        for entry in fs::read_dir(directory).map_err(|_| UNSUPPORTED)? {
            if stop() {
                return Err(INTERRUPTED);
            }
            let entry = entry.map_err(|_| UNSUPPORTED)?;
            let path = entry.path();
            if metadata(&path)?.is_some_and(|details| details.is_dir()) {
                pending.push(path);
            }
        }
    }
    Ok(())
}

pub(super) struct Capture {
    pub(super) text: String,
    pub(super) success: bool,
    pub(super) limited: bool,
    pub(super) code: Option<i32>,
}

pub(super) fn capture(command: Command, stop: &impl Fn() -> bool) -> Result<Capture, &'static str> {
    capture_bounded(command, stop, MAX_OUTPUT)
}

pub(super) fn capture_bounded(
    mut command: Command,
    stop: &impl Fn() -> bool,
    max_output: usize,
) -> Result<Capture, &'static str> {
    if stop() {
        return Err(INTERRUPTED);
    }
    let mut file = tempfile::tempfile().map_err(|_| FAILED)?;
    let stdout = file.try_clone().map_err(|_| FAILED)?;
    let mut child = command
        .stdout(Stdio::from(stdout))
        .spawn()
        .map_err(|error| {
            if error.kind() == io::ErrorKind::NotFound {
                "workspace_git_executable_unavailable"
            } else {
                FAILED
            }
        })?;
    let result = loop {
        match file.metadata() {
            Ok(info) if info.len() > max_output as u64 => break Ok(None),
            Err(_) => break Err(FAILED),
            _ => {}
        }
        match child.try_wait() {
            Ok(Some(status)) => break Ok(Some(status)),
            Err(_) => break Err(FAILED),
            Ok(None) => {}
        }
        if stop() {
            break Err(INTERRUPTED);
        }
        thread::sleep(Duration::from_millis(10));
    };
    if !matches!(result, Ok(Some(_))) {
        let _ = child.kill();
        let _ = child.wait();
    }
    let status: Option<ExitStatus> = result?;
    let mut bytes = Vec::new();
    file.seek(SeekFrom::Start(0)).map_err(|_| FAILED)?;
    file.take(max_output as u64 + 1)
        .read_to_end(&mut bytes)
        .map_err(|_| FAILED)?;
    let limited = bytes.len() > max_output || status.is_none();
    bytes.truncate(max_output);
    Ok(Capture {
        text: String::from_utf8_lossy(&bytes).into_owned(),
        success: status.is_some_and(|status| status.success()),
        limited,
        code: status.and_then(|status| status.code()),
    })
}
