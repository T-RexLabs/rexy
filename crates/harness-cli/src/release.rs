use crate::Error;
use serde::Deserialize;
use std::{env, fs::File, io::Read, path::PathBuf};

pub(super) struct Selection(Option<(PathBuf, String)>);

#[derive(Deserialize)]
struct Record {
    schema: u32,
    selected: Revision,
}

#[derive(Deserialize)]
struct Revision {
    revision: String,
}

impl Selection {
    pub(super) fn from_environment() -> Result<Self, Error> {
        match (
            env::var_os("HARNESS_RELEASE_RECORD"),
            env::var("HARNESS_RELEASE_REVISION"),
        ) {
            (None, Err(env::VarError::NotPresent)) => Ok(Self(None)),
            (Some(path), Ok(revision)) if !revision.is_empty() => {
                Ok(Self(Some((path.into(), revision))))
            }
            _ => Err("incomplete launch selection".into()),
        }
    }

    pub(super) fn current(&self) -> Result<bool, Error> {
        let Some((path, expected)) = &self.0 else {
            return Ok(true);
        };
        let mut bytes = Vec::new();
        File::open(path)?.take(1_048_577).read_to_end(&mut bytes)?;
        if bytes.len() > 1_048_576 {
            return Err("release record exceeds the byte limit".into());
        }
        let record: Record = serde_json::from_slice(&bytes)?;
        if record.schema != 1 {
            return Err("release record schema is unsupported".into());
        }
        Ok(record.selected.revision == *expected)
    }
}
