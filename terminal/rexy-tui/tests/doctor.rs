//! Exercises startup diagnostics through the installed command interface.

use std::{
    fs, io,
    path::Path,
    process::{Command, Output},
};

use serde_json::Value;

fn rexy(root: &Path) -> Command {
    let mut command = Command::new(env!("CARGO_BIN_EXE_rexy"));
    command
        .current_dir(root)
        .env("APPDATA", root.join("config"))
        .env("XDG_CONFIG_HOME", root.join("config"))
        .env("LOCALAPPDATA", root.join("state"))
        .env("XDG_STATE_HOME", root.join("state"));
    command
}

fn report(output: &Output) -> io::Result<Value> {
    Ok(serde_json::from_slice(&output.stdout)?)
}

fn check<'a>(report: &'a Value, id: &str) -> &'a Value {
    report["checks"]
        .as_array()
        .and_then(|checks| checks.iter().find(|check| check["id"] == id))
        .unwrap_or(&Value::Null)
}

#[test]
fn reports_platform_defaults_without_creating_state() -> io::Result<()> {
    let root = tempfile::tempdir()?;
    let output = rexy(root.path()).args(["doctor", "--json"]).output()?;
    let report = report(&output)?;
    let ui = check(&report, "ui_config");
    let state = check(&report, "state_dir");
    let server = check(&report, "server");

    assert_eq!(ui["source"], "platform default");
    assert_eq!(ui["status"], "optional_missing");
    assert_eq!(state["source"], "platform default");
    assert_eq!(state["status"], "not_created");
    assert_eq!(check(&report, "workspace")["status"], "present");
    assert_eq!(server["source"], "beside the terminal executable");
    assert!(server["path"].as_str().is_some_and(
        |path| path.ends_with(&format!("rexy-server{}", std::env::consts::EXE_SUFFIX))
    ));
    assert!(!root.path().join("state").exists());
    assert!(!root.path().join("config").exists());
    Ok(())
}

#[test]
fn reports_the_default_server_config_without_evaluating_it() -> io::Result<()> {
    let root = tempfile::tempdir()?;
    let config = root.path().join("config/rexy");
    fs::create_dir_all(&config)?;
    let path = config.join("init.lua");
    fs::write(&path, "error('do not evaluate or report this text')")?;
    let output = rexy(root.path())
        .args(["--server", "server", "doctor", "--json"])
        .output()?;

    assert!(output.status.success());
    let report = report(&output)?;
    let check = check(&report, "server_config");
    assert_eq!(check["path"], path.to_string_lossy().as_ref());
    assert_eq!(check["status"], "present");
    assert!(!String::from_utf8_lossy(&output.stdout).contains("do not evaluate"));
    Ok(())
}

#[test]
fn offline_skips_default_ui_but_inspects_an_explicit_file() -> io::Result<()> {
    let root = tempfile::tempdir()?;
    fs::create_dir_all(root.path().join("config/rexy/ui.lua"))?;
    fs::write(root.path().join("custom.lua"), "not valid Lua")?;
    fs::write(root.path().join("server"), "not a runnable server")?;

    let output = rexy(root.path())
        .args(["--offline", "--server", "./server", "doctor", "--json"])
        .output()?;
    assert!(output.status.success());
    let offline = report(&output)?;
    assert_eq!(check(&offline, "ui_config")["status"], "disabled");
    assert_eq!(check(&offline, "server_config")["status"], "disabled");

    let output = rexy(root.path())
        .args([
            "--offline",
            "--server",
            "./server",
            "--ui-config",
            "custom.lua",
            "doctor",
            "--json",
        ])
        .output()?;
    assert!(output.status.success());
    let report = report(&output)?;
    let ui = check(&report, "ui_config");
    assert_eq!(ui["status"], "present");
    assert_eq!(ui["source"], "--ui-config");
    assert_eq!(ui["path"], "custom.lua");
    Ok(())
}

#[test]
fn reports_path_problems_in_both_formats() -> io::Result<()> {
    let root = tempfile::tempdir()?;
    fs::write(root.path().join("not-a-directory"), "file")?;
    let flags = [
        "--workspace",
        "not-a-directory",
        "--server",
        "./missing-server",
        "--ui-config",
        "missing.lua",
    ];

    let output = rexy(root.path())
        .args(flags)
        .args(["doctor", "--json"])
        .output()?;
    assert_eq!(output.status.code(), Some(1));
    let report = report(&output)?;
    assert_eq!(report["problem_count"], 3);
    assert_eq!(check(&report, "workspace")["status"], "wrong_type");
    assert_eq!(check(&report, "server")["status"], "missing");
    assert_eq!(check(&report, "ui_config")["status"], "missing");
    assert!(report["not_checked"]
        .as_array()
        .is_some_and(|items| !items.is_empty()));

    let output = rexy(root.path()).args(flags).arg("doctor").output()?;
    assert_eq!(output.status.code(), Some(1));
    let text = String::from_utf8(output.stdout).map_err(io::Error::other)?;
    assert!(text.contains("Workspace: wrong type"));
    assert!(text.contains("Pass an existing directory with --workspace"));
    assert!(text.contains("Not checked:"));
    assert!(text.contains("Path problems found: 3"));
    Ok(())
}

#[test]
fn attach_target_is_not_probed() -> io::Result<()> {
    let root = tempfile::tempdir()?;
    let output = rexy(root.path())
        .args(["--attach", "missing-target", "doctor", "--json"])
        .output()?;
    assert!(output.status.success());
    let report = report(&output)?;
    assert_eq!(check(&report, "attach")["status"], "not_checked");
    assert_eq!(report["checks"].as_array().map(Vec::len), Some(2));
    Ok(())
}

#[test]
fn bare_server_name_is_not_treated_as_a_relative_file() -> io::Result<()> {
    let root = tempfile::tempdir()?;
    fs::write(root.path().join("server"), "local file")?;
    let output = rexy(root.path())
        .args(["--server", "server", "doctor", "--json"])
        .output()?;
    assert!(output.status.success());
    assert_eq!(check(&report(&output)?, "server")["status"], "not_checked");
    Ok(())
}

#[cfg(unix)]
#[test]
fn dangling_state_link_cannot_be_created_on_startup() -> io::Result<()> {
    let root = tempfile::tempdir()?;
    let state = root.path().join("broken");
    std::os::unix::fs::symlink("missing", &state)?;
    let output = rexy(root.path())
        .args(["--state-dir", "broken", "doctor", "--json"])
        .output()?;
    let report = report(&output)?;
    assert_eq!(check(&report, "state_dir")["status"], "unavailable");
    assert_eq!(output.status.code(), Some(1));
    assert!(state.is_symlink());
    assert!(!root.path().join("missing").exists());
    Ok(())
}

#[cfg(unix)]
#[test]
fn does_not_run_helpers_evaluate_lua_or_change_trust() -> io::Result<()> {
    use std::os::unix::fs::PermissionsExt;

    let root = tempfile::tempdir()?;
    let helper = root.path().join("server");
    fs::write(&helper, "#!/bin/sh\ntouch server-ran\n")?;
    fs::set_permissions(&helper, fs::Permissions::from_mode(0o700))?;
    fs::write(
        root.path().join("config.lua"),
        "error('doctor must not evaluate Lua')",
    )?;

    let output = rexy(root.path())
        .args([
            "--server",
            "./server",
            "--config",
            "config.lua",
            "--ui-config",
            "config.lua",
            "--trust-workspace",
            "--state-dir",
            "new-state",
            "doctor",
            "--json",
        ])
        .output()?;
    assert!(output.status.success());
    assert!(output.stderr.is_empty());
    let report = report(&output)?;
    assert_eq!(check(&report, "server")["status"], "present");
    assert_eq!(check(&report, "server_config")["status"], "present");
    assert_eq!(check(&report, "ui_config")["status"], "present");
    assert_eq!(check(&report, "state_dir")["source"], "--state-dir");
    assert_eq!(check(&report, "state_dir")["status"], "not_created");
    assert!(!root.path().join("server-ran").exists());
    assert!(!root.path().join("new-state").exists());
    Ok(())
}
