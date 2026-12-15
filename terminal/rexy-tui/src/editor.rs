//! Open a transcript target in the user's foreground editor.
mod embedded;
mod input;
mod panes;
mod tmux;

pub(crate) use panes::Panes;

use std::{
    env, fs,
    io::{self, Write},
    path::{Path, PathBuf},
    process::{Command, ExitStatus},
    rc::Rc,
};

/// Return the path part of a local Markdown link.
pub(crate) fn link_path(destination: &str) -> Option<Rc<str>> {
    let path = destination.split('#').next()?;
    let path = if let Some(local) = path.strip_prefix("file://") {
        let local = local
            .strip_prefix("localhost")
            .filter(|p| p.starts_with('/'))
            .unwrap_or(local);
        local.starts_with('/').then_some(local)?
    } else {
        let first = path.split('/').next()?;
        if first.contains(':') && !Path::new(path).is_absolute() {
            return None;
        }
        path
    };
    let path = percent_encoding::percent_decode_str(path)
        .decode_utf8()
        .ok()?;
    (!path.is_empty() && !path.starts_with("//") && !path.chars().any(char::is_control))
        .then(|| Rc::from(path.as_ref()))
}

/// Recognize a single path in inline code without probing the disk during redraw.
pub(crate) fn looks_like_path(value: &str) -> bool {
    !value.is_empty()
        && !value.starts_with('-')
        && !value.chars().any(char::is_whitespace)
        && !value.chars().any(char::is_control)
        && !value.contains("://")
        && (value.contains('/') || Path::new(value).extension().is_some())
}

#[derive(Clone, PartialEq, Eq)]
pub(crate) struct Target {
    cwd: PathBuf,
    path: PathBuf,
}

impl Target {
    pub(crate) fn resolve(workspace: &Path, path: &str) -> io::Result<Self> {
        let root = workspace.canonicalize()?;
        let path = root.join(path).canonicalize()?;
        if !path.starts_with(&root) {
            return Err(io::Error::other("Path is outside this workspace"));
        }
        let metadata = path.metadata()?;
        let cwd = if metadata.is_dir() {
            path.clone()
        } else if metadata.is_file() {
            root
        } else {
            return Err(io::Error::other("Choose a regular file or directory"));
        };
        Ok(Self { cwd, path })
    }

    fn launch(&self, editor: &str, endpoint: Option<&Path>) -> io::Result<ExitStatus> {
        let words = shlex::split(editor)
            .ok_or_else(|| io::Error::other("Invalid editor command quoting"))?;
        let (program, args) = words
            .split_first()
            .ok_or_else(|| io::Error::other("Empty editor command"))?;
        let mut command = Command::new(program);
        command.args(args);
        if let Some(endpoint) = endpoint.filter(|_| is_nvim(program)) {
            command.arg("--listen").arg(endpoint);
        }
        command.arg(&self.path).current_dir(&self.cwd).status()
    }
}

fn endpoint(directory: &Path) -> PathBuf {
    #[cfg(windows)]
    {
        let name = directory.file_name().unwrap_or_default();
        Path::new(r"\\.\pipe").join(name)
    }
    #[cfg(not(windows))]
    directory.join("n")
}

pub(crate) fn run_pane(
    workspace: &Path,
    path: &str,
    directory: &Path,
    configured: Option<&str>,
) -> io::Result<()> {
    let result = Target::resolve(workspace, path)
        .and_then(|target| open(&target, workspace, configured, Some(&endpoint(directory))));
    // The tmux pane closes as the helper exits. Report its result to the owning
    // client before tmux removes the pane. A detached editor can outlive Rexy.
    if let Ok(mut report) = tempfile::NamedTempFile::new_in(directory) {
        if let Err(error) = &result {
            let _ = write!(report, "{error}");
        }
        let _ = report.persist(directory.join("exited"));
    }
    result
}

fn is_nvim(program: &str) -> bool {
    Path::new(program)
        .file_stem()
        .is_some_and(|name| name.eq_ignore_ascii_case("nvim"))
}

fn prompt(label: &str) -> io::Result<String> {
    print!("{label}");
    io::stdout().flush()?;
    let mut line = String::new();
    io::stdin().read_line(&mut line)?;
    Ok(line.trim().to_owned())
}

fn remember(path: &Path, command: &str) -> io::Result<()> {
    let root = path
        .parent()
        .ok_or_else(|| io::Error::other("Invalid state directory"))?;
    fs::create_dir_all(root)?;
    let mut file = tempfile::NamedTempFile::new_in(root)?;
    file.write_all(command.as_bytes())?;
    file.persist(path)?;
    Ok(())
}

/// Only the user's own state directory can supply an executable preference.
fn preference(workspace: &Path) -> Option<PathBuf> {
    let root = rexy_protocol::state::default_state_dir().ok()?;
    let root = root.canonicalize().unwrap_or(root);
    let path = root.join("terminal-editor");
    if root.starts_with(workspace) {
        return None;
    }
    match path.symlink_metadata() {
        Ok(meta) if meta.is_file() => Some(path),
        Err(error) if error.kind() == io::ErrorKind::NotFound => Some(path),
        _ => None,
    }
}

pub(crate) fn configured(workspace: &Path) -> Option<String> {
    let preference = preference(workspace);
    let saved = preference
        .as_ref()
        .and_then(|path| fs::read_to_string(path).ok());
    saved
        .into_iter()
        .chain(
            ["VISUAL", "EDITOR"]
                .into_iter()
                .filter_map(|name| env::var(name).ok()),
        )
        .find(|value| !value.trim().is_empty())
}

pub(crate) fn open(
    target: &Target,
    workspace: &Path,
    configured: Option<&str>,
    endpoint: Option<&Path>,
) -> io::Result<()> {
    if let Some(command) = configured {
        match target.launch(command, endpoint) {
            Ok(status) => return check_exit(status),
            Err(error) => println!("Could not start the configured editor: {error}"),
        }
    } else {
        println!("No terminal editor is configured.");
    }
    loop {
        let command = prompt("Editor command (for example nvim, Enter to cancel): ")?;
        if command.is_empty() {
            return Ok(());
        }
        match target.launch(&command, endpoint) {
            Ok(status) => {
                check_exit(status)?;
                if let Some(path) = preference(workspace) {
                    if prompt("Remember this editor? [y/N] ")?.eq_ignore_ascii_case("y") {
                        remember(&path, &command)?;
                    }
                }
                return Ok(());
            }
            Err(error) => println!("Could not start that editor: {error}"),
        }
    }
}

fn check_exit(status: ExitStatus) -> io::Result<()> {
    if status.success() {
        Ok(())
    } else {
        Err(io::Error::other(format!("Editor exited with {status}")))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn links_decode_local_paths_only() {
        assert_eq!(link_path("sub/a%20b.rs#L1").as_deref(), Some("sub/a b.rs"));
        assert_eq!(
            link_path("file:///src/main.rs").as_deref(),
            Some("/src/main.rs")
        );
        for url in [
            "https://example.org",
            "file://elsewhere/tmp",
            "//remote",
            "#section",
            "a%00b",
        ] {
            assert!(link_path(url).is_none());
        }
    }

    #[test]
    fn targets_use_the_active_workspace_or_selected_directory() -> io::Result<()> {
        let fixture = tempfile::tempdir()?;
        let root = fixture.path().canonicalize()?;
        let project = root.join("project");
        fs::create_dir_all(project.join("src"))?;
        fs::write(project.join("src/a b.rs"), "")?;
        let target = Target::resolve(&project, "src/a b.rs")?;
        assert_eq!(target.cwd, project);
        assert_eq!(target.path, project.join("src/a b.rs"));
        assert_eq!(Target::resolve(&project, "src")?.cwd, project.join("src"));
        assert!(Target::resolve(&project, "../").is_err());
        assert!(Target::resolve(&project, "missing").is_err());
        #[cfg(unix)]
        {
            std::os::unix::fs::symlink(&root, project.join("external"))?;
            assert!(Target::resolve(&project, "external").is_err());
        }
        Ok(())
    }
}
