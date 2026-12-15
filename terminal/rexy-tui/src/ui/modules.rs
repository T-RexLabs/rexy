//! `require` for Lua modules stored in the `lua` directory beside `ui.lua`.
//!
//! The restricted VM has no `package` library. This loader reads only regular
//! files under that directory, so a module name cannot reach other paths.

use rexy_lua::mlua::{self, Lua, Table, Value};
use std::{
    cell::Cell,
    fs::{self, File},
    io::Read,
    path::{Path, PathBuf},
    rc::Rc,
};

const MAX_MODULES: u32 = 32;
const MAX_MODULE_SOURCE: u64 = 256 * 1024;
const MAX_NAME: usize = 64;

/// Defines `require`, resolving names against `root`.
pub(crate) fn install(lua: &Lua, root: Option<PathBuf>) -> mlua::Result<()> {
    let loaded = lua.create_table()?;
    let count = Rc::new(Cell::new(0));
    let require = lua.create_function(move |lua, name: String| {
        require(lua, root.as_deref(), &loaded, &count, &name)
    })?;
    lua.globals().set("require", require)
}

fn require(
    lua: &Lua,
    root: Option<&Path>,
    loaded: &Table,
    count: &Cell<u32>,
    name: &str,
) -> mlua::Result<Value> {
    match loaded.get::<Value>(name)? {
        Value::Nil => {}
        // A module that requires itself, directly or through another module.
        Value::LightUserData(_) => {
            return Err(mlua::Error::runtime(format!(
                "require: '{name}' is part of a loading cycle"
            )))
        }
        module => return Ok(module),
    }
    let root = root.ok_or_else(|| mlua::Error::runtime("require: no ui.lua directory"))?;
    if count.get() >= MAX_MODULES {
        return Err(mlua::Error::runtime("require: at most 32 modules can load"));
    }
    let path = module_path(root, name)?;
    let source = read_module(root, &path)?;
    count.set(count.get() + 1);

    loaded.set(
        name,
        Value::LightUserData(mlua::LightUserData(std::ptr::null_mut())),
    )?;
    let result = lua
        .load(source)
        .set_name(format!("@lua/{}", relative(root, &path)))
        .set_mode(mlua::ChunkMode::Text)
        .call::<Value>(());
    let module = match result {
        Ok(Value::Nil) => Value::Boolean(true),
        Ok(module) => module,
        Err(error) => {
            loaded.set(name, Value::Nil)?;
            return Err(error);
        }
    };
    loaded.set(name, module.clone())?;
    Ok(module)
}

/// Maps `a.b` to `ROOT/a/b.lua` and rejects any other name shape.
fn module_path(root: &Path, name: &str) -> mlua::Result<PathBuf> {
    let valid = !name.is_empty()
        && name.len() <= MAX_NAME
        && name.split('.').all(|part| {
            !part.is_empty()
                && part
                    .bytes()
                    .all(|byte| byte.is_ascii_alphanumeric() || byte == b'_' || byte == b'-')
        });
    if !valid {
        return Err(mlua::Error::runtime(format!(
            "require: use letters, digits, '_', '-', and '.' in module names, not '{name}'"
        )));
    }
    let mut path = root.to_path_buf();
    path.extend(name.split('.'));
    path.set_extension("lua");
    Ok(path)
}

fn read_module(root: &Path, path: &Path) -> mlua::Result<Vec<u8>> {
    let failure = |reason: &str| {
        mlua::Error::runtime(format!("require: {reason} lua/{}", relative(root, path)))
    };
    let metadata = fs::symlink_metadata(path).map_err(|_| failure("cannot find"))?;
    if !metadata.is_file() {
        return Err(failure("not a regular file:"));
    }
    // Directory links could still point outside the module directory.
    let inside = fs::canonicalize(root)
        .and_then(|root| Ok(fs::canonicalize(path)?.starts_with(root)))
        .unwrap_or(false);
    if !inside {
        return Err(failure("outside the module directory:"));
    }
    let mut source = Vec::new();
    File::open(path)
        .and_then(|file| file.take(MAX_MODULE_SOURCE + 1).read_to_end(&mut source))
        .map_err(|_| failure("cannot read"))?;
    if source.len() as u64 > MAX_MODULE_SOURCE {
        return Err(failure("256 KiB limit exceeded by"));
    }
    Ok(source)
}

fn relative(root: &Path, path: &Path) -> String {
    path.strip_prefix(root)
        .unwrap_or(path)
        .to_string_lossy()
        .into_owned()
}

#[cfg(test)]
mod tests {
    use super::*;
    use rexy_lua::Engine;

    fn engine(root: &Path) -> mlua::Result<Engine> {
        let engine = Engine::new()?;
        install(engine.lua(), Some(root.to_path_buf()))?;
        Ok(engine)
    }

    #[test]
    fn loads_nested_modules_once_and_rejects_escapes() -> Result<(), Box<dyn std::error::Error>> {
        let directory = tempfile::tempdir()?;
        let root = directory.path().join("lua");
        fs::create_dir_all(root.join("team"))?;
        fs::write(
            root.join("team/greeting.lua"),
            "loads = (loads or 0) + 1 return { text = 'hi' }",
        )?;
        fs::write(root.join("loop.lua"), "return require('loop')")?;
        fs::write(directory.path().join("secret.lua"), "return 'secret'")?;
        let engine = engine(&root)?;
        let name = Path::new("ui.lua");

        let text: String = engine.evaluate(
            b"return require('team.greeting').text .. require('team.greeting').text .. loads",
            name,
        )?;
        assert_eq!(text, "hihi1");
        for source in [
            "return require('../secret')",
            "return require('team/greeting')",
            "return require('missing')",
            "return require('loop')",
        ] {
            assert!(
                engine.evaluate_value(source.as_bytes(), name).is_err(),
                "{source}"
            );
        }
        Ok(())
    }

    #[cfg(unix)]
    #[test]
    fn rejects_links_that_leave_the_module_directory() -> Result<(), Box<dyn std::error::Error>> {
        let directory = tempfile::tempdir()?;
        let root = directory.path().join("lua");
        let outside = directory.path().join("outside");
        fs::create_dir_all(&root)?;
        fs::create_dir_all(&outside)?;
        fs::write(outside.join("secret.lua"), "return 'secret'")?;
        std::os::unix::fs::symlink(&outside, root.join("linked"))?;
        std::os::unix::fs::symlink(outside.join("secret.lua"), root.join("file.lua"))?;
        let engine = engine(&root)?;
        for source in ["return require('linked.secret')", "return require('file')"] {
            assert!(
                engine
                    .evaluate_value(source.as_bytes(), Path::new("ui.lua"))
                    .is_err(),
                "{source}"
            );
        }
        Ok(())
    }
}
