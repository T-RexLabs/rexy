use crate::workspace::{self, Workspace};
use serde::Deserialize;
use std::{
    collections::BTreeMap,
    path::{Component, Path, PathBuf},
};

pub(crate) type Declarations = BTreeMap<String, Declaration>;

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct Declaration {
    path: PathBuf,
    workspaces: Option<Vec<PathBuf>>,
    #[serde(default)]
    writable: bool,
}

#[derive(Clone, Default)]
pub(crate) struct Roots(pub(super) BTreeMap<String, Root>);

#[derive(Clone)]
pub(super) struct Root {
    pub(super) path: PathBuf,
    pub(super) writable: bool,
    pub(super) identity: Option<(u64, u64)>,
}

impl Roots {
    pub(crate) fn resolve(
        workspace: &Path,
        user: &Declarations,
        project: Option<&Declarations>,
    ) -> Result<Self, crate::Failure> {
        let mut roots = BTreeMap::new();
        for (name, entry) in user {
            let scopes = entry
                .workspaces
                .as_ref()
                .filter(|paths| !paths.is_empty())
                .ok_or("User knowledge requires at least one absolute workspace scope.")?;
            if !valid_name(name)
                || !absolute_root(&entry.path)
                || !scopes.iter().all(|scope| absolute_path(scope))
            {
                return Err(
                    "Invalid user knowledge name, absolute root or workspace scope.".into(),
                );
            }
            if scopes.iter().any(|scope| {
                scope
                    .canonicalize()
                    .is_ok_and(|scope| workspace.starts_with(scope))
            }) {
                roots.insert(name.clone(), entry.root());
            }
        }
        for (name, entry) in project.into_iter().flatten() {
            if !valid_name(name)
                || !entry.path.to_str().is_some_and(visible_path)
                || entry.workspaces.is_some()
            {
                return Err("Project knowledge requires a workspace-relative directory and cannot set workspace scopes.".into());
            }
            if user.contains_key(name) {
                return Err("Project knowledge cannot reuse a user knowledge name.".into());
            }
            roots.insert(name.clone(), entry.root());
        }
        if roots.len() > 64 {
            return Err("Too many knowledge directories for this workspace.".into());
        }
        Ok(Self(roots))
    }
}

impl Declaration {
    fn root(&self) -> Root {
        Root {
            path: self.path.clone(),
            writable: self.writable,
            identity: None,
        }
    }
}

impl Root {
    pub(super) fn open(&self, workspace: &Workspace) -> Result<Workspace, &'static str> {
        const UNAVAILABLE: &str = "knowledge_directory_unavailable";
        if self.path.is_absolute() {
            Workspace::open_knowledge_directory(&self.path).map_err(|_| UNAVAILABLE)
        } else {
            let directory = workspace
                .knowledge_subdirectory(self.path.to_str().ok_or(UNAVAILABLE)?)
                .map_err(|_| UNAVAILABLE)?;
            if let Some(identity) = self.identity {
                if directory.knowledge_directory_id().ok() != Some(identity) {
                    return Err(UNAVAILABLE);
                }
            }
            Ok(directory)
        }
    }
}

fn absolute_path(path: &Path) -> bool {
    path.is_absolute()
        && path.parent().is_some()
        && path.components().all(|part| {
            matches!(
                part,
                Component::Prefix(_) | Component::RootDir | Component::Normal(_)
            )
        })
}

fn absolute_root(path: &Path) -> bool {
    absolute_path(path)
        && path.components().all(|part| match part {
            Component::Normal(part) => part.to_str().is_some_and(workspace::automatic_write_path),
            _ => true,
        })
}

pub(super) fn valid_name(name: &str) -> bool {
    !name.is_empty()
        && name.len() <= 48
        && name.bytes().all(|byte| {
            byte.is_ascii_lowercase() || byte.is_ascii_digit() || matches!(byte, b'-' | b'_')
        })
}

pub(super) fn visible_path(path: &str) -> bool {
    workspace::automatic_write_path(path) && path.split('/').all(|part| !part.starts_with('.'))
}

pub(super) fn markdown(path: &str) -> bool {
    let name = path
        .rsplit('/')
        .next()
        .unwrap_or_default()
        .to_ascii_lowercase();
    visible_path(path)
        && !matches!(
            name.as_str(),
            "agents.md"
                | "agents.override.md"
                | "claude.md"
                | "gemini.md"
                | "skill.md"
                | "copilot-instructions.md"
                | "credentials.md"
                | "private.md"
                | "secrets.md"
        )
        && Path::new(path)
            .extension()
            .is_some_and(|ext| ext.eq_ignore_ascii_case("md"))
}
