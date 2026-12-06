//! Project instruction files, read from the repository root down to the workspace.

use crate::{workspace::Workspace, Failure};
use std::{fmt::Write as _, path::Path};

const FILE_LIMIT: usize = 32 * 1024;
const TOTAL_LIMIT: usize = 64 * 1024;
const NAMES: [&str; 2] = ["AGENTS.md", "CLAUDE.md"];

struct Guidance {
    path: String,
    revision: String,
    text: String,
    omitted: usize,
}

/// Renders the guidance of every directory from the repository root to `workspace`,
/// deepest last. `CLAUDE.md` counts only where the directory has no `AGENTS.md`.
/// A deeper file keeps its budget first because it is the most specific.
pub(super) fn render(workspace: &Path) -> Result<String, Failure> {
    let root = repository_root(workspace);
    let opened = Workspace::open(root)?;
    let mut found = Vec::new();
    for directory in directories(root, workspace) {
        if let Some(guidance) = directory_guidance(&opened, &directory)? {
            found.push(guidance);
        }
    }
    let mut remaining = TOTAL_LIMIT;
    for guidance in found.iter_mut().rev() {
        remaining -= guidance.fit(remaining);
    }
    let mut rendered = String::new();
    for guidance in &found {
        write!(
            rendered,
            "\n\nProject guidance from {} ({})\n{}",
            guidance.path, guidance.revision, guidance.text
        )?;
        if guidance.omitted > 0 {
            write!(
                rendered,
                "\n[Truncated: {} bytes of this file were omitted]",
                guidance.omitted
            )?;
        }
    }
    Ok(rendered)
}

impl Guidance {
    /// Cuts the text to `budget` bytes and returns the bytes kept.
    fn fit(&mut self, budget: usize) -> usize {
        let kept = floor_boundary(&self.text, budget);
        self.omitted += self.text.len() - kept;
        self.text.truncate(kept);
        kept
    }
}

fn directory_guidance(workspace: &Workspace, directory: &str) -> Result<Option<Guidance>, Failure> {
    for name in NAMES {
        let path = if directory.is_empty() {
            name.to_owned()
        } else {
            format!("{directory}/{name}")
        };
        if let Some(file) = workspace.replacement_image(&path)? {
            let revision = crate::workspace::text_revision(&file.text);
            let mut guidance = Guidance {
                path,
                revision,
                text: file.text,
                omitted: 0,
            };
            guidance.fit(FILE_LIMIT);
            return Ok(Some(guidance));
        }
    }
    Ok(None)
}

/// The nearest ancestor holding `.git`, or the workspace when there is none.
fn repository_root(workspace: &Path) -> &Path {
    workspace
        .ancestors()
        .find(|candidate| candidate.join(".git").exists())
        .unwrap_or(workspace)
}

/// Relative directories from the root (empty string) down to the workspace.
fn directories(root: &Path, workspace: &Path) -> Vec<String> {
    let mut directories = vec![String::new()];
    let mut current = String::new();
    for part in workspace.strip_prefix(root).unwrap_or(Path::new("")) {
        if !current.is_empty() {
            current.push('/');
        }
        current.push_str(&part.to_string_lossy());
        directories.push(current.clone());
    }
    directories
}

fn floor_boundary(text: &str, limit: usize) -> usize {
    let mut end = limit.min(text.len());
    while !text.is_char_boundary(end) {
        end -= 1;
    }
    end
}

#[cfg(test)]
mod tests {
    use super::*;

    fn write(root: &Path, path: &str, text: &str) -> std::io::Result<()> {
        let path = root.join(path);
        if let Some(parent) = path.parent() {
            std::fs::create_dir_all(parent)?;
        }
        std::fs::write(path, text)
    }

    fn repository() -> Result<(tempfile::TempDir, std::path::PathBuf), Failure> {
        let directory = tempfile::tempdir()?;
        let repo = directory.path().canonicalize()?;
        std::fs::create_dir(repo.join(".git"))?;
        Ok((directory, repo))
    }

    #[test]
    fn nested_workspace_loads_root_then_leaf_guidance() -> Result<(), Failure> {
        let (_keep, repo) = repository()?;
        write(&repo, "AGENTS.md", "root rules")?;
        write(&repo, "app/AGENTS.md", "app rules")?;
        write(&repo, "app/api/AGENTS.md", "api rules")?;
        write(&repo, "app/api/deep/AGENTS.md", "below the workspace")?;
        let text = render(&repo.join("app/api"))?;
        let first = text.find("root rules").ok_or("missing root")?;
        let second = text.find("app rules").ok_or("missing app")?;
        let third = text.find("api rules").ok_or("missing api")?;
        assert!(first < second && second < third);
        assert!(text.contains("Project guidance from app/AGENTS.md ("));
        assert!(!text.contains("below the workspace"));
        Ok(())
    }

    #[test]
    fn claude_file_is_used_only_without_agents_file() -> Result<(), Failure> {
        let (_keep, repo) = repository()?;
        write(&repo, "CLAUDE.md", "claude root")?;
        write(&repo, "sub/AGENTS.md", "agents sub")?;
        write(&repo, "sub/CLAUDE.md", "claude sub")?;
        let text = render(&repo.join("sub"))?;
        assert!(text.contains("claude root"));
        assert!(text.contains("agents sub"));
        assert!(!text.contains("claude sub"));
        Ok(())
    }

    #[test]
    fn workspace_without_a_repository_reads_only_its_own_guidance() -> Result<(), Failure> {
        let directory = tempfile::tempdir()?;
        let workspace = directory.path().canonicalize()?;
        write(&workspace, "AGENTS.md", "own rules")?;
        assert!(render(&workspace)?.contains("own rules"));
        Ok(())
    }

    #[test]
    fn caps_mark_truncation_and_keep_the_deepest_files_whole() -> Result<(), Failure> {
        let (_keep, repo) = repository()?;
        write(&repo, "AGENTS.md", &"r".repeat(FILE_LIMIT - 10))?;
        write(&repo, "a/AGENTS.md", &"a".repeat(FILE_LIMIT))?;
        write(&repo, "a/b/AGENTS.md", &"b".repeat(FILE_LIMIT + 10))?;
        let text = render(&repo.join("a/b"))?;
        assert!(text.contains(&"a".repeat(FILE_LIMIT)));
        assert!(!text.contains(&"b".repeat(FILE_LIMIT + 1)));
        assert!(text.contains("[Truncated: 10 bytes of this file were omitted]"));
        assert!(text.matches("[Truncated: ").count() >= 2);
        assert!(!text.contains(&"r".repeat(FILE_LIMIT - 10)));
        Ok(())
    }

    #[cfg(unix)]
    #[test]
    fn a_symlink_leaving_the_repository_is_not_followed() -> Result<(), Failure> {
        let (_keep, repo) = repository()?;
        let outside = tempfile::tempdir()?;
        write(outside.path(), "outside.md", "secret outside")?;
        std::os::unix::fs::symlink(outside.path().join("outside.md"), repo.join("AGENTS.md"))?;
        let loaded = render(&repo);
        assert!(loaded.is_err() || loaded?.is_empty());
        Ok(())
    }
}
