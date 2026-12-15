//! Runs one plugin, hook or model-written function in a restricted process.
//!
//! The process lowers its own resource limits before it reads any Lua. It
//! reaches the host only through `rexy.call`, which writes a request to
//! standard output and waits for the host's reply on standard input.

use crate::lua_runner::{Message, Reply, Request, API_VERSION, MAX_ERROR, MAX_LINE, SCHEMA};
use crate::LuaResources;
use rexy_lua::{
    mlua::{self, LuaSerdeExt, SerializeOptions},
    Engine,
};
use serde::{de::DeserializeOwned, Serialize};
use serde_json::Value;
use std::{
    io::{self, BufRead, Read, Write},
    path::Path,
    process::ExitCode,
};

mod program;

/// Entry point for the standalone helper executable. Lowers process limits before reading input.
#[must_use]
pub fn runner_main() -> ExitCode {
    let message = match restrict() {
        Ok(()) => match run() {
            Ok(message) => message,
            Err(error) => Message::Failed {
                error: crop(&error.to_string()),
            },
        },
        Err(error) => Message::Failed {
            error: format!("cannot restrict the Lua runner: {error}"),
        },
    };
    let failed = matches!(
        message,
        Message::Failed { .. } | Message::ProgramFailed { .. }
    );
    match write(&message) {
        Ok(()) if !failed => ExitCode::SUCCESS,
        _ => ExitCode::FAILURE,
    }
}

fn run() -> Result<Message, Box<dyn std::error::Error>> {
    let request: Request = read()?;
    let resources = match request.schema {
        SCHEMA | crate::lua_runner::PROGRAM_SCHEMA => LuaResources::default(),
        crate::lua_runner::LIMITED_PROGRAM_SCHEMA => {
            serde_json::from_value(request.argument.clone())?
        }
        _ => return Err("unsupported Lua runner request".into()),
    };
    resources.validate()?;
    // The request is bounded and comes from the host. Lock in the selected CPU
    // limit before constructing a VM or compiling any untrusted source.
    #[cfg(any(target_os = "linux", target_os = "macos"))]
    lower(rustix::process::Resource::Cpu, resources.cpu_seconds)?;
    if request.schema != SCHEMA {
        return Ok(program::run(&request.source, resources));
    }
    let engine = Engine::new()?;
    let lua = engine.lua();
    let rexy = lua.create_table()?;
    rexy.set("api_version", API_VERSION)?;
    rexy.set("call", lua.create_function(call)?)?;
    lua.globals().set("rexy", rexy)?;
    let mut current = engine.evaluate_value(request.source.as_bytes(), Path::new(&request.name))?;
    for key in &request.function {
        let mlua::Value::Table(table) = current else {
            return Err(
                format!("Lua entry point {} is missing", request.function.join(".")).into(),
            );
        };
        current = table.get(key.as_str())?;
    }
    let mlua::Value::Function(function) = current else {
        return Err("Lua entry point is not a function".into());
    };
    let argument = lua.to_value_with(&request.argument, options())?;
    engine.reset_budget();
    let value: mlua::Value = function.call(argument)?;
    Ok(Message::Returned {
        nested: false,
        value: json_value(lua, value)?,
    })
}

/// Bound the expanded tree before allocating Rust values. A small Lua table
/// can reference the same large string or subtree many times.
fn json_value(lua: &mlua::Lua, value: mlua::Value) -> mlua::Result<Value> {
    let mut budget = 2 * MAX_LINE;
    check_expansion(&value, 0, &mut budget)?;
    lua.from_value(value)
}

fn check_expansion(value: &mlua::Value, depth: usize, budget: &mut usize) -> mlua::Result<()> {
    let cost = match value {
        mlua::Value::String(text) => text.as_bytes().len().max(1),
        _ => 1,
    };
    if depth > 64 || cost > *budget {
        return Err(mlua::Error::RuntimeError(
            "Lua value exceeds expansion limit".into(),
        ));
    }
    *budget -= cost;
    if let mlua::Value::Table(table) = value {
        for pair in table.pairs::<mlua::Value, mlua::Value>() {
            let (key, item) = pair?;
            check_expansion(&key, depth + 1, budget)?;
            check_expansion(&item, depth + 1, budget)?;
        }
    }
    Ok(())
}

/// Asks the host to perform one granted capability and returns its result.
fn call(
    lua: &mlua::Lua,
    (capability, argument): (String, mlua::Value),
) -> mlua::Result<mlua::Value> {
    let argument = json_value(lua, argument)?;
    write(&Message::Call {
        capability: capability.clone(),
        argument,
    })
    .map_err(mlua::Error::external)?;
    match read::<Reply>().map_err(mlua::Error::external)? {
        Reply::Value(value) => lua.to_value_with(&value, options()),
        Reply::Error(code) => Err(mlua::Error::RuntimeError(format!(
            "{capability} failed: {code}"
        ))),
    }
}

/// JSON null becomes nil, so Lua code tests absent values the usual way.
fn options() -> SerializeOptions {
    SerializeOptions::new()
        .serialize_none_to_null(false)
        .serialize_unit_to_null(false)
}

fn read<T: DeserializeOwned>() -> io::Result<T> {
    let mut line = Vec::new();
    io::stdin()
        .lock()
        .take(MAX_LINE as u64 + 1)
        .read_until(b'\n', &mut line)?;
    if line.len() > MAX_LINE {
        return Err(io::Error::other("Lua runner input exceeds its line limit"));
    }
    serde_json::from_slice(&line).map_err(io::Error::other)
}

fn write(message: &impl Serialize) -> io::Result<()> {
    let mut line = serde_json::to_vec(message)?;
    line.push(b'\n');
    let mut stdout = io::stdout().lock();
    stdout.write_all(&line)?;
    stdout.flush()
}

fn crop(text: &str) -> String {
    let mut end = text.len().min(MAX_ERROR);
    while !text.is_char_boundary(end) {
        end -= 1;
    }
    text[..end].to_owned()
}

#[cfg(any(target_os = "linux", target_os = "macos"))]
fn lower(resource: rustix::process::Resource, value: u64) -> io::Result<()> {
    use rustix::process::{getrlimit, setrlimit, Rlimit};
    let inherited = getrlimit(resource);
    let value = inherited
        .current
        .into_iter()
        .chain(inherited.maximum)
        .fold(value, u64::min);
    setrlimit(
        resource,
        Rlimit {
            current: Some(value),
            maximum: Some(value),
        },
    )
    .map_err(io::Error::from)
}

/// Establish hard ceilings even while decoding the initial request.
#[cfg(any(target_os = "linux", target_os = "macos"))]
fn restrict() -> io::Result<()> {
    use rustix::process::Resource;
    lower(Resource::Cpu, LuaResources::MAX_CPU_SECONDS)?;
    lower(Resource::Fsize, 0)?;
    lower(Resource::Core, 0)?;
    lower(Resource::Nproc, 0)?;
    // Standard input, output, and error stay open. No further descriptor can.
    lower(Resource::Nofile, 3)?;
    #[cfg(target_os = "linux")]
    lower(Resource::As, 512 * 1024 * 1024)?;
    Ok(())
}

/// Other platforms rely on the host deadline and Lua's own limits.
#[cfg(not(any(target_os = "linux", target_os = "macos")))]
fn restrict() -> io::Result<()> {
    Ok(())
}
