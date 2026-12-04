//! The plugin and hook checks operators run from a terminal.

use sha2::{Digest, Sha256};
use std::{
    path::Path,
    process::{Command, Output},
};

type Result<T> = std::result::Result<T, Box<dyn std::error::Error>>;

const SOURCE: &str = "return { run = function(input)
    local page = rexy.call('workspace.read', { path = input.path, format = 'items' })
    return { lines = #page.items }
end }";

fn server(arguments: &[&str], directory: &Path) -> Result<Output> {
    Ok(Command::new(env!("CARGO_BIN_EXE_rexy-server"))
        .args(arguments)
        .current_dir(directory)
        .env_remove("XDG_CONFIG_HOME")
        .output()?)
}

fn write_plugin(root: &Path, source: &str, digest: &str) -> Result<()> {
    let directory = root.join("plugins/lines");
    std::fs::create_dir_all(&directory)?;
    std::fs::write(directory.join("lines.lua"), source)?;
    std::fs::write(
        directory.join("rexy-plugin.json"),
        serde_json::json!({
            "schema": 1, "plugin_id": "lines", "version": "0.1.0", "api_version": 1,
            "digest": digest, "entry_point": "lines.lua",
            "capabilities": ["workspace.read", "workspace.command"],
            "owner": "tests", "description": "Count lines.", "arguments": {"type": "object"},
        })
        .to_string(),
    )?;
    Ok(())
}

fn digest(source: &str) -> String {
    format!("sha256:{:x}", Sha256::digest(source.as_bytes()))
}

#[test]
fn plugin_check_explains_a_stale_digest() -> Result<()> {
    let root = tempfile::tempdir()?;
    write_plugin(root.path(), SOURCE, "sha256:old")?;
    let output = server(&["plugin-check", "plugins/lines"], root.path())?;
    let error = String::from_utf8(output.stderr)?;
    assert!(!output.status.success());
    assert!(error.contains(&digest(SOURCE)), "{error}");
    assert!(error.contains("declares sha256:old"), "{error}");
    Ok(())
}

#[test]
fn plugin_check_prints_the_approval_entry_and_runs_the_plugin() -> Result<()> {
    let root = tempfile::tempdir()?;
    write_plugin(root.path(), SOURCE, &digest(SOURCE))?;
    std::fs::write(root.path().join("notes.txt"), "a\nb\nc\n")?;
    let output = server(
        &[
            "plugin-check",
            "plugins/lines",
            "--run",
            r#"{"path":"notes.txt"}"#,
        ],
        root.path(),
    )?;
    let text = String::from_utf8(output.stdout)?;
    assert!(output.status.success(), "{text}");
    // Only grantable capabilities appear in the entry, even when more are declared.
    let pinned = format!(r#"    digest = "{}","#, digest(SOURCE));
    assert!(text.contains(&pinned), "{text}");
    assert!(
        text.contains(r#"    capabilities = { "workspace.read" },"#),
        "{text}"
    );
    assert!(text.contains("\"lines\": 3"), "{text}");
    Ok(())
}

#[test]
fn plugin_check_shows_the_lua_error() -> Result<()> {
    let root = tempfile::tempdir()?;
    let source = "return { run = function(input) return input.missing.field end }";
    write_plugin(root.path(), source, &digest(source))?;
    let output = server(
        &["plugin-check", "plugins/lines", "--run", r#"{"path":"x"}"#],
        root.path(),
    )?;
    let error = String::from_utf8(output.stderr)?;
    assert!(!output.status.success());
    assert!(error.contains("lines.lua:1:"), "{error}");
    Ok(())
}

#[test]
fn hooks_check_reports_each_decision() -> Result<()> {
    let root = tempfile::tempdir()?;
    std::fs::write(
        root.path().join("init.lua"),
        "return { hooks = { tool_call = function(call)
            if call.arguments.path == 'secret' then return 'deny' end
            if call.tool == 'workspace.list' then return 42 end
        end } }",
    )?;
    let check = |tool: &str, arguments: &str| {
        server(
            &[
                "hooks-check",
                "--config",
                "init.lua",
                "--tool",
                tool,
                "--arguments",
                arguments,
            ],
            root.path(),
        )
    };
    let denied = check("workspace.read", r#"{"path":"secret"}"#)?;
    let text = String::from_utf8(denied.stdout)?;
    assert!(denied.status.success());
    assert!(text.contains("init.lua: deny"), "{text}");
    assert!(text.contains("operator_policy_denied"), "{text}");

    let allowed = check("workspace.read", r#"{"path":"notes"}"#)?;
    assert!(String::from_utf8(allowed.stdout)?.contains("Rexy allows this call."));

    let broken = check("workspace.list", "{}")?;
    let text = String::from_utf8(broken.stdout)?;
    assert!(!broken.status.success());
    assert!(text.contains("returned 42"), "{text}");
    Ok(())
}

#[test]
fn a_new_plugin_passes_its_check_and_runs() -> Result<()> {
    let root = tempfile::tempdir()?;
    std::fs::write(root.path().join("README.md"), "three short words\n")?;
    assert!(server(&["plugin-new", "plugins/word-count"], root.path())?
        .status
        .success());
    let output = server(
        &[
            "plugin-check",
            "plugins/word-count",
            "--run",
            r#"{"path":"README.md"}"#,
        ],
        root.path(),
    )?;
    let text = String::from_utf8(output.stdout)?;
    assert!(output.status.success(), "{text}");
    assert!(text.contains("\"words\": 3"), "{text}");
    assert!(!server(&["plugin-new", "plugins/word-count"], root.path())?
        .status
        .success());
    Ok(())
}
