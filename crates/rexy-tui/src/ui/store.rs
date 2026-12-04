//! `rexy.store`: small values that `ui.lua` keeps across restarts.
//!
//! Each workspace has one JSON file in the Rexy state directory. Callbacks
//! change the values in memory, and the client writes the file after the
//! callbacks finish. Two windows on the same workspace keep the last write.

use rexy_lua::mlua::{self, Lua, LuaSerdeExt, Table, Value};
use serde_json::{Map, Value as Json};
use sha2::{Digest, Sha256};
use std::{
    cell::RefCell,
    fs::{self, File},
    io::{self, Read, Write},
    path::{Path, PathBuf},
    rc::Rc,
};

const MAX_BYTES: usize = 64 * 1024;
const MAX_KEYS: usize = 256;
const MAX_KEY: usize = 64;

#[derive(Default)]
pub(crate) struct Store {
    path: Option<PathBuf>,
    values: Map<String, Json>,
    dirty: bool,
}

pub(crate) type SharedStore = Rc<RefCell<Store>>;

impl Store {
    /// Opens the store file for a workspace. A missing file starts empty.
    pub(crate) fn open(state: &Path, target: &Path, mode: &str) -> io::Result<Self> {
        let path = file_path(state, target, mode);
        let values = match File::open(&path) {
            Ok(file) => {
                let mut source = Vec::new();
                file.take(MAX_BYTES as u64 + 1).read_to_end(&mut source)?;
                serde_json::from_slice(&source).map_err(io::Error::other)?
            }
            Err(error) if error.kind() == io::ErrorKind::NotFound => Map::new(),
            Err(error) => return Err(error),
        };
        Ok(Self {
            path: Some(path),
            values,
            dirty: false,
        })
    }

    /// Writes changed values. Without a file, values last until Rexy exits.
    pub(crate) fn flush(&mut self) -> io::Result<()> {
        if !self.dirty {
            return Ok(());
        }
        self.dirty = false;
        let Some(path) = &self.path else {
            return Ok(());
        };
        let directory = path
            .parent()
            .ok_or_else(|| io::Error::other("UI store path has no directory"))?;
        let mut builder = fs::DirBuilder::new();
        builder.recursive(true);
        #[cfg(unix)]
        {
            use std::os::unix::fs::DirBuilderExt;
            builder.mode(0o700);
        }
        builder.create(directory)?;
        let mut file = tempfile::NamedTempFile::new_in(directory)?;
        serde_json::to_writer(&mut file, &self.values)?;
        file.flush()?;
        file.persist(path).map_err(|error| error.error)?;
        Ok(())
    }

    fn set(&mut self, key: String, value: Json) -> mlua::Result<()> {
        if key.is_empty() || key.len() > MAX_KEY {
            return Err(mlua::Error::runtime("rexy.store keys use 1 to 64 bytes"));
        }
        let previous = if value.is_null() {
            self.values.remove(&key)
        } else {
            if !self.values.contains_key(&key) && self.values.len() >= MAX_KEYS {
                return Err(mlua::Error::runtime("rexy.store holds at most 256 keys"));
            }
            self.values.insert(key.clone(), value)
        };
        let size = serde_json::to_vec(&self.values)
            .map_err(mlua::Error::external)?
            .len();
        if size > MAX_BYTES {
            match previous {
                Some(previous) => self.values.insert(key, previous),
                None => self.values.remove(&key),
            };
            return Err(mlua::Error::runtime("rexy.store is limited to 64 KiB"));
        }
        self.dirty = true;
        Ok(())
    }
}

fn file_path(state: &Path, target: &Path, mode: &str) -> PathBuf {
    let mut digest = Sha256::new();
    digest.update(mode);
    digest.update([0]);
    digest.update(target.as_os_str().as_encoded_bytes());
    state
        .join("ui-store")
        .join(format!("{:x}.json", digest.finalize()))
}

/// Adds `get`, `set`, and `keys` to the `rexy.store` table.
pub(crate) fn install(lua: &Lua, rexy: &Table, store: &SharedStore) -> mlua::Result<()> {
    let table = lua.create_table()?;

    let reader = Rc::clone(store);
    table.set(
        "get",
        lua.create_function(
            move |lua, key: String| match reader.borrow().values.get(&key) {
                Some(value) => lua.to_value(value),
                None => Ok(Value::Nil),
            },
        )?,
    )?;

    let writer = Rc::clone(store);
    table.set(
        "set",
        lua.create_function(move |lua, (key, value): (String, Value)| {
            let value: Json = lua.from_value(value)?;
            writer.borrow_mut().set(key, value)
        })?,
    )?;

    let lister = Rc::clone(store);
    table.set(
        "keys",
        lua.create_function(move |_, ()| {
            Ok(lister.borrow().values.keys().cloned().collect::<Vec<_>>())
        })?,
    )?;
    rexy.set("store", table)
}

#[cfg(test)]
mod tests {
    use super::*;
    use rexy_lua::Engine;

    fn engine(store: &SharedStore) -> mlua::Result<Engine> {
        let engine = Engine::new()?;
        let rexy = engine.lua().create_table()?;
        install(engine.lua(), &rexy, store)?;
        engine.lua().globals().set("rexy", rexy)?;
        Ok(engine)
    }

    #[test]
    fn values_survive_a_reopen_and_nil_removes_them() -> Result<(), Box<dyn std::error::Error>> {
        let state = tempfile::tempdir()?;
        let target = Path::new("/workspace");
        let store = Rc::new(RefCell::new(Store::open(
            state.path(),
            target,
            "workspace",
        )?));
        engine(&store)?.evaluate_value(
            b"rexy.store.set('count', 2) rexy.store.set('tags', { 'a', 'b' }) \
              rexy.store.set('gone', true) rexy.store.set('gone', nil)",
            Path::new("ui.lua"),
        )?;
        store.borrow_mut().flush()?;

        let reopened = Rc::new(RefCell::new(Store::open(
            state.path(),
            target,
            "workspace",
        )?));
        let summary: String = engine(&reopened)?.evaluate(
            b"return rexy.store.get('count') .. rexy.store.get('tags')[2] .. #rexy.store.keys() \
              .. tostring(rexy.store.get('gone'))",
            Path::new("ui.lua"),
        )?;
        assert_eq!(summary, "2b2nil");
        let other = Store::open(state.path(), target, "offline")?;
        assert!(other.values.is_empty(), "modes keep separate stores");
        Ok(())
    }

    #[test]
    fn rejects_functions_large_values_and_long_keys() -> mlua::Result<()> {
        let store = SharedStore::default();
        let engine = engine(&store)?;
        for source in [
            "rexy.store.set('f', function() end)",
            "rexy.store.set('big', string.rep('x', 70000))",
            "rexy.store.set(string.rep('k', 65), 1)",
        ] {
            assert!(
                engine
                    .evaluate_value(source.as_bytes(), Path::new("ui.lua"))
                    .is_err(),
                "{source}"
            );
        }
        assert!(store.borrow().values.is_empty());
        Ok(())
    }
}
