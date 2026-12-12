//! Only a confirmed built-in preset is stored. A null preference follows ui.lua.

use super::Preset;
use std::{
    fs::{self, File},
    io::{self, Read, Write},
    path::{Path, PathBuf},
};

#[derive(Default)]
pub(crate) struct Preference {
    path: Option<PathBuf>,
    pub(crate) selected: Option<Preset>,
}

impl Preference {
    pub(crate) fn load(&mut self, state: Option<&Path>) -> io::Result<()> {
        let root = state.map_or_else(rexy_protocol::state::default_state_dir, |path| {
            Ok(path.to_owned())
        })?;
        let path = root.join("theme.json");
        self.path = Some(path.clone());
        self.selected = match File::open(path) {
            Ok(file) => serde_json::from_reader(file.take(128))?,
            Err(error) if error.kind() == io::ErrorKind::NotFound => None,
            Err(error) => return Err(error),
        };
        Ok(())
    }

    pub(crate) fn save(&mut self, selection: Option<Preset>) -> io::Result<()> {
        let path = self
            .path
            .as_deref()
            .ok_or_else(|| io::Error::other("No Rexy state directory"))?;
        let directory = path
            .parent()
            .ok_or_else(|| io::Error::other("Invalid state directory"))?;
        fs::create_dir_all(directory)?;
        let mut file = tempfile::NamedTempFile::new_in(directory)?;
        serde_json::to_writer(&mut file, &selection)?;
        file.flush()?;
        file.persist(path).map_err(|error| error.error)?;
        self.selected = selection;
        Ok(())
    }
}
