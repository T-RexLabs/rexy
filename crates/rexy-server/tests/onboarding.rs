//! Checks the startup handshake and provider settings without using a live API.

use rexy_protocol::{
    read_frame, write_frame, Reply, ReplyBody, SETUP_REPAIR, SETUP_REQUIRED, VERSION,
};
use serde_json::{json, Value};
use std::{
    fs,
    io::BufReader,
    path::Path,
    process::{Command, Stdio},
};

type TestResult<T> = Result<T, Box<dyn std::error::Error>>;

#[test]
fn embedded_first_run_saves_a_provider_without_copying_the_key() -> TestResult<()> {
    let fixture = tempfile::tempdir()?;
    let root = fixture.path();
    let project = root.join("project");
    let dotenv = project.join(".env");
    let init = config_directory(root).join("init.lua");
    fs::create_dir_all(&project)?;
    fs::create_dir_all(config_directory(root))?;
    let user_settings = b"return { instructions = 'Follow the project conventions.' }\n";
    fs::write(&init, user_settings)?;
    fs::write(
        &dotenv,
        "OPENAI_API_KEY='synthetic-fixture-key'\nOTHER=$(untrusted)\n",
    )?;

    assert!(
        matches!(initialize(root)?, ReplyBody::Failure { error } if error.code == SETUP_REQUIRED)
    );
    let output = server(root)
        .args([
            "configure",
            "--provider",
            "openai",
            "--model",
            "model-fixture",
        ])
        .arg("--env-file")
        .arg(&dotenv)
        .output()?;
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );

    let saved = fs::read_to_string(config_directory(root).join("provider.json"))?;
    assert!(!saved.contains("synthetic-fixture-key"));
    let provider: Value = serde_json::from_str(&saved)?;
    assert_eq!(provider["provider"], "openai");
    assert_eq!(provider["model"], "model-fixture");
    assert_eq!(fs::read(&init)?, user_settings);
    assert!(
        matches!(initialize(root)?, ReplyBody::Success { result } if result["model"] == "model-fixture")
    );

    fs::write(
        &init,
        "return { conversation = { provider = 'openai', model = 'manual-model' } }",
    )?;
    assert!(
        matches!(initialize(root)?, ReplyBody::Failure { error } if error.code == SETUP_REPAIR && error.message.contains("OPENAI_API_KEY"))
    );
    let denied = server(root)
        .args(["configure", "--provider", "openai", "--model", "replace"])
        .arg("--env-file")
        .arg(&dotenv)
        .output()?;
    assert!(!denied.status.success());
    assert_eq!(
        fs::read_to_string(config_directory(root).join("provider.json"))?,
        saved
    );
    Ok(())
}

fn config_directory(root: &Path) -> std::path::PathBuf {
    let directory = root.join("config");
    directory.join("rexy")
}

fn server(root: &Path) -> Command {
    let mut command = Command::new(env!("CARGO_BIN_EXE_rexy-server"));
    command
        .env("XDG_CONFIG_HOME", root.join("config"))
        .env("APPDATA", root.join("config"))
        .env("REXY_EMBEDDED_SETUP", "1")
        .env("REXY_MACOS_SANDBOX_DIR", root.join("absent"))
        .env("REXY_WINDOWS_SANDBOX_DIR", root.join("absent"))
        .env_remove("REXY_OPENAI_MODEL")
        .env_remove("OPENAI_API_KEY")
        .env_remove("OPENAI_BASE_URL")
        .env_remove("HARNESS_OPENAI_API_KEY")
        .env_remove("ANTHROPIC_API_KEY");
    command
}

fn initialize(root: &Path) -> TestResult<ReplyBody> {
    let mut child = server(root)
        .arg("--workspace")
        .arg(root.join("project"))
        .arg("--state-dir")
        .arg(root.join("state"))
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .spawn()?;
    let result: TestResult<ReplyBody> = (|| {
        let mut input = child.stdin.take().ok_or("No server input")?;
        let mut output = BufReader::new(child.stdout.take().ok_or("No server output")?);
        write_frame(
            &mut input,
            &json!({
                "jsonrpc": "2.0", "id": 1, "method": "initialize",
                "params": {"version": VERSION}
            }),
        )?;
        let response: Reply =
            serde_json::from_slice(&read_frame(&mut output)?.ok_or("No handshake response")?)?;
        assert_eq!(response.id, Some(1));
        Ok(response.body)
    })();
    let _ = child.kill();
    child.wait()?;
    result
}
