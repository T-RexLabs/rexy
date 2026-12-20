//! Credential identity contains no token value and remains stable when a key rotates.

use crate::Failure;
use std::{env, path::PathBuf};

#[derive(Clone)]
pub(super) enum Source {
    Env(String),
    File(PathBuf),
}

impl Source {
    pub(super) fn scope(&self) -> String {
        match self {
            Self::Env(name) => format!("env:{name}"),
            Self::File(path) => format!(
                "file:{}",
                crate::improvements::digest(path.as_os_str().as_encoded_bytes())
            ),
        }
    }

    pub(super) fn label(&self) -> String {
        match self {
            Self::Env(name) => name.clone(),
            Self::File(path) => path.display().to_string(),
        }
    }

    /// A conventional base URL belongs only to its conventional key source.
    pub(super) fn is_env(&self, name: &str) -> bool {
        matches!(self, Self::Env(source) if source == name)
    }
}

pub(super) struct Credential {
    pub(super) token: String,
    pub(super) source: Source,
}

impl Credential {
    pub(super) fn env(name: &str) -> Result<Self, Failure> {
        let token = env::var(name).map_err(|_| format!("Set {name} in the server environment."))?;
        Ok(Self {
            token,
            source: Source::Env(name.to_owned()),
        })
    }
}
