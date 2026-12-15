//! Exercises the base CLI with isolated state.

use serde_json::Value;
use std::{path::Path, process::Command};

fn cli(directory: &Path, args: &[&str]) -> Result<Value, Box<dyn std::error::Error>> {
    let result = Command::new(env!("CARGO_BIN_EXE_harness-cli"))
        .current_dir(directory)
        .env("HARNESS_OPENAI_API_KEY", "local-test-key")
        .args(["--json", "--db", "host.sqlite"])
        .args(args)
        .output()?;
    assert!(
        result.status.success(),
        "{}",
        String::from_utf8_lossy(&result.stderr)
    );
    Ok(serde_json::from_slice(&result.stdout)?)
}

#[test]
fn default_host_boots_and_opens_a_session_without_workload_state(
) -> Result<(), Box<dyn std::error::Error>> {
    let temporary = tempfile::tempdir()?;
    let directory = temporary.path();
    assert_eq!(cli(directory, &["doctor"])?["ready"], true);
    assert_eq!(
        cli(directory, &["serve", "--once", "--model", "unused"])?["outcome"],
        "idle"
    );
    assert_eq!(
        cli(
            directory,
            &["open-session", "--session", "s", "--actor", "owner"]
        )?["created"],
        true
    );
    assert_eq!(
        cli(
            directory,
            &[
                "send",
                "--session",
                "s",
                "--actor",
                "owner",
                "--id",
                "one",
                "--text",
                "hello"
            ]
        )?["accepted"],
        true
    );
    assert!(!directory.join("build").exists());
    Ok(())
}
