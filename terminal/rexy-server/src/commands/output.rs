use harness_runtime::gateway::{escaped_prefix, escaped_suffix};
use rexy_protocol::CommandOutput;
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};

/// Escaped bytes of one stream in the summary, split between its start and its end.
const PREVIEW_BYTES: usize = 8 * 1024;
/// Escaped bytes of one stream page.
const PAGE_BYTES: usize = 16 * 1024;

#[derive(Clone, Copy, Deserialize, Serialize)]
#[serde(rename_all = "snake_case")]
enum Stream {
    Stdout,
    Stderr,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct Request {
    pub(super) id: i64,
    stream: Option<Stream>,
    offset: Option<usize>,
}

impl Request {
    pub(super) fn parse(value: &Value) -> Result<Self, &'static str> {
        let request: Self = serde_json::from_value(value.clone())
            .map_err(|_| "invalid_command_result_arguments")?;
        if request.id <= 0 || (request.offset.is_some() && request.stream.is_none()) {
            return Err("invalid_command_result_arguments");
        }
        Ok(request)
    }

    pub(super) fn render(&self, output: &CommandOutput) -> Result<Value, &'static str> {
        let Some(stream) = self.stream else {
            return Ok(summary(output));
        };
        let text = match stream {
            Stream::Stdout => &output.stdout,
            Stream::Stderr => &output.stderr,
        };
        let offset = self.offset.unwrap_or_default();
        if !text.is_char_boundary(offset) {
            return Err("invalid_command_output_offset");
        }
        let (page, next) = page(text, offset, PAGE_BYTES);
        Ok(json!({
            "exit_code": output.exit_code, "detail": output.detail,
            "stream": stream, "offset": offset, "text": page, "next": next,
        }))
    }
}

pub(super) fn summary(output: &CommandOutput) -> Value {
    let Preview {
        text: stdout,
        next: stdout_next,
    } = preview(&output.stdout);
    let Preview {
        text: stderr,
        next: stderr_next,
    } = preview(&output.stderr);
    let mut result = json!({
        "exit_code": output.exit_code, "detail": output.detail,
        "stdout": stdout, "stderr": stderr,
        "truncated": stdout_next.is_some() || stderr_next.is_some(),
        "next": {"stdout": stdout_next, "stderr": stderr_next},
        "diagnostics": compiler_diagnostics(&output.stdout),
    });
    if let Some((kind, guidance)) = recovery(output) {
        result["recovery"] = json!({"kind":kind,"guidance":guidance,"source":"diagnostic_hint"});
    }
    result
}

/// Output is untrusted. Hints never grant access or trigger retries.
fn recovery(output: &CommandOutput) -> Option<(&'static str, &'static str)> {
    if output.exit_code == Some(0) {
        return None;
    }
    let text =
        format!("{}\n{}\n{}", output.detail, output.stderr, output.stdout).to_ascii_lowercase();
    if text.contains("remote outcome unknown") {
        Some((
            "unknown_outcome",
            "Check remote state before considering a new request.",
        ))
    } else if text.contains("exceeded its output limit") {
        Some(("output_limit", "Use the tool’s quiet mode. Keep the original exit status. Check for partial effects before retrying."))
    } else if text.contains("offline mode (--offline)")
        && (text.contains("no matching package named")
            || text.contains("can't checkout from")
            || text.contains("failed to download"))
    {
        Some((
            "cargo_offline_cache",
            "Cargo could not resolve a dependency offline. Check the cache against Cargo.lock before retrying. For a verification guest, report the missing package and the blocked check. Host tests do not establish guest verification.",
        ))
    } else if text.contains("create window failed: fork failed: operation not permitted") {
        Some((
            "terminal_unavailable",
            "The host denied terminal creation. Do not retry the same tmux fixture under these permissions. Report the blocked check and continue independent tests.",
        ))
    } else if output
        .stdout
        .contains("uses_the_platform_sandbox_where_it_is_required")
        && output
            .stdout
            .contains("assertion failed: runner().sandboxed()")
    {
        Some((
            "lua_confinement",
            "The Lua sandbox check failed. A confined host may prevent nested sandbox startup. Preserve the failure and run native acceptance from an independent terminal.",
        ))
    } else if text.contains("sandbox_apply: operation not permitted")
        || text.contains("bwrap: creating new namespace failed")
    {
        Some(("sandbox_start", "Sandbox startup failed in this execution environment. Nested confinement may be unavailable. Report the exact blocked check and verify it independently before diagnosing the host."))
    } else if output.exit_code == Some(127)
        || text.contains("command not found")
        || text.contains("host_go_")
        || text.contains("no version is set for shim")
        || (text.contains("mise error")
            && (text.contains("is not a valid shim")
                || text.contains("is not provided by the active")))
    {
        Some(("missing_tool", "Check the selected version and installed components. A shim on PATH does not establish tool availability. A host check cannot replace independent verification."))
    } else if text.contains("authentication")
        || text.contains("http 401")
        || text.contains("http 403")
        || text.contains(".config/gh/")
        || text.contains("gh auth login")
    {
        Some((
            "authentication",
            "Check the login outside Rexy. For a direct installed CLI, request user_config=true and access=network if needed. Never print credentials.",
        ))
    } else if text.contains("could not resolve host")
        || text.contains("network is unreachable")
        || text.contains("failed to connect")
    {
        Some((
            "network",
            "Check the network policy and target. Request access only if necessary.",
        ))
    } else if text.contains("read-only file system")
        || text.contains("permission denied")
        || text.contains("operation not permitted")
    {
        if text.contains("writing go.mod cache")
            || text.contains("/pkg/mod/cache/")
            || text.contains("/.cargo/registry/")
            || text.contains("/.cargo/git/")
        {
            return Some(("dependency_cache", "The dependency cache is read-only. Check the command's cache settings and use private writable state. Do not change permissions on shared caches."));
        }
        Some((
            "access",
            "Check the path and policy. Prefer private tool state or a scoped input grant.",
        ))
    } else {
        None
    }
}

#[cfg(test)]
#[test]
fn failure_hints_are_advisory() {
    let mut output = super::detail("Command exited with an error.");
    output.exit_code = Some(127);
    assert_eq!(summary(&output)["recovery"]["kind"], "missing_tool");
    output.exit_code = Some(1);
    output.stderr = "open .config/gh/config.yml: operation not permitted".into();
    assert_eq!(summary(&output)["recovery"]["kind"], "authentication");
    output.exit_code = Some(101);
    output.stderr = "error: no matching package named `ureq-proto` found".into();
    assert!(summary(&output).get("recovery").is_none());
    output
        .stderr
        .push_str("\nAs a reminder, you're using offline mode (--offline)");
    assert_eq!(summary(&output)["recovery"]["kind"], "cargo_offline_cache");
    output.exit_code = Some(2);
    assert_eq!(summary(&output)["recovery"]["kind"], "cargo_offline_cache");
    output.stderr = "create window failed: fork failed: Operation not permitted".into();
    assert_eq!(summary(&output)["recovery"]["kind"], "terminal_unavailable");
    output.stderr.clear();
    output.stdout = "uses_the_platform_sandbox_where_it_is_required ... ok".into();
    assert!(summary(&output).get("recovery").is_none());
    output
        .stdout
        .push_str("\nassertion failed: runner().sandboxed()");
    assert_eq!(summary(&output)["recovery"]["kind"], "lua_confinement");
    output.exit_code = Some(0);
    assert!(summary(&output).get("recovery").is_none());
}

#[cfg(test)]
#[test]
fn recognizes_build_prerequisites_and_nested_sandbox_errors() {
    let mut output = super::detail("Command exited with an error.");
    output.exit_code = Some(1);
    for (diagnostic, kind) in [
        (
            "can't checkout from 'https://example.test': you are in the offline mode (--offline)",
            "cargo_offline_cache",
        ),
        (
            "mise ERROR corepack is not provided by the active node@26",
            "missing_tool",
        ),
        ("mise ERROR cargo-fmt is not a valid shim", "missing_tool"),
        (
            "go: writing go.mod cache: open /cache: operation not permitted",
            "dependency_cache",
        ),
        (
            "failed to write cache, path: /home/u/.cargo/registry/index: Permission denied",
            "dependency_cache",
        ),
        (
            "sandbox-exec: sandbox_apply: Operation not permitted",
            "sandbox_start",
        ),
    ] {
        output.stdout = format!("{}{}\n{}", "x".repeat(9000), diagnostic, "y".repeat(9000));
        assert_eq!(summary(&output)["recovery"]["kind"], kind, "{diagnostic}");
        output.stdout.clear();
        output.stderr = diagnostic.into();
        assert_eq!(summary(&output)["recovery"]["kind"], kind, "{diagnostic}");
        output.stderr.clear();
    }
}

/// The start and end of a stream, with the position where the omitted middle begins.
struct Preview {
    text: String,
    next: Option<usize>,
}

fn preview(text: &str) -> Preview {
    let head = escaped_prefix(text, PREVIEW_BYTES / 2);
    if head == text.len() {
        return Preview {
            text: text.into(),
            next: None,
        };
    }
    let tail = escaped_suffix(text, PREVIEW_BYTES / 2).max(head);
    let omitted = tail - head;
    let marker = if omitted == 0 {
        String::new()
    } else {
        format!("\n[... {omitted} bytes omitted; read this stream from offset {head} ...]\n")
    };
    Preview {
        text: format!("{}{marker}{}", &text[..head], &text[tail..]),
        next: (omitted > 0).then_some(head),
    }
}

fn page(text: &str, offset: usize, bytes: usize) -> (&str, Option<usize>) {
    let remaining = &text[offset..];
    let end = escaped_prefix(remaining, bytes);
    (
        &remaining[..end],
        (end < remaining.len()).then_some(offset + end),
    )
}

fn compiler_diagnostics(stdout: &str) -> Vec<Value> {
    let mut errors = Vec::new();
    let mut warnings = Vec::new();
    for line in stdout.lines().filter(|line| line.starts_with('{')) {
        let Ok(value) = serde_json::from_str::<Value>(line) else {
            continue;
        };
        if value["reason"] != "compiler-message" {
            continue;
        }
        let message = &value["message"];
        let (Some(level), Some(text)) = (message["level"].as_str(), message["message"].as_str())
        else {
            continue;
        };
        let results = match level {
            "error" if errors.len() < 3 => &mut errors,
            "warning" if warnings.len() < 3 => &mut warnings,
            _ => continue,
        };
        let span = message["spans"]
            .as_array()
            .and_then(|spans| spans.iter().find(|span| span["is_primary"] == true));
        let path = span
            .and_then(|span| span["file_name"].as_str())
            .map(|file| file.strip_prefix("/workspace/").unwrap_or(file))
            .filter(|file| crate::workspace::valid_path(file) && page(file, 0, 240).1.is_none());
        results.push(json!({
            "level": level, "message": page(text, 0, 240).0,
            "code": message["code"]["code"].as_str().map(|code| page(code, 0, 32).0),
            "path": path, "line": span.and_then(|span| span["line_start"].as_u64()),
            "column": span.and_then(|span| span["column_start"].as_u64()),
        }));
    }
    errors.extend(warnings);
    errors.truncate(3);
    errors
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn saved_output_preserves_utf8_boundaries_and_errors_before_warnings(
    ) -> Result<(), &'static str> {
        let report = |level, file| {
            json!({"reason":"compiler-message","message":{
                "level":level,"message":"diagnostic", "spans":[{"is_primary":true,"file_name":file,"line_start":4,"column_start":6}],
            }})
        };
        let output = CommandOutput {
            exit_code: Some(1),
            detail: "Check failed".into(),
            stdout: format!(
                "{}\n{}\n",
                report("warning", "src/lib.rs"),
                report("error", "/workspace/src/main.rs")
            ),
            stderr: format!("{}élast", "x".repeat(PAGE_BYTES - 1)),
        };
        let default = summary(&output);
        assert_eq!(default["diagnostics"][0]["level"], "error");
        assert_eq!(default["diagnostics"][0]["path"], "src/main.rs");
        assert_eq!(default["diagnostics"][0]["line"], 4);
        let first = Request::parse(&json!({"id":1,"stream":"stderr"}))?.render(&output)?;
        assert_eq!(first["next"], PAGE_BYTES - 1);
        let last = Request::parse(&json!({"id":1,"stream":"stderr","offset":first["next"]}))?
            .render(&output)?;
        assert_eq!(last["text"], "élast");
        assert!(last["next"].is_null());
        assert_eq!(
            Request::parse(&json!({"id":1,"stream":"stderr","offset":PAGE_BYTES}))?.render(&output),
            Err("invalid_command_output_offset")
        );
        assert_eq!(page("\0\0", 0, 6), ("\0", Some(1)));
        Ok(())
    }

    #[test]
    fn a_long_preview_keeps_the_start_and_the_end_and_marks_the_omission() {
        let output = CommandOutput {
            exit_code: Some(1),
            detail: String::new(),
            stdout: format!("first line\n{}\nfinal error: boom", "m".repeat(50_000)),
            stderr: "short".into(),
        };
        let summary = summary(&output);
        let stdout = summary["stdout"].as_str().unwrap_or_default();
        assert!(stdout.starts_with("first line\n"));
        assert!(stdout.ends_with("final error: boom"));
        assert!(stdout.contains("bytes omitted; read this stream from offset"));
        assert!(stdout.len() <= PREVIEW_BYTES + 128);
        assert_eq!(summary["stderr"], "short");
        assert_eq!(summary["truncated"], true);
        let next = summary["next"]["stdout"].as_u64().unwrap_or_default();
        assert!((4_000..=4_096).contains(&next));
        assert!(summary["next"]["stderr"].is_null());
    }

    #[test]
    fn a_stream_page_returns_sixteen_kibibytes() -> Result<(), &'static str> {
        let output = CommandOutput {
            exit_code: Some(0),
            detail: String::new(),
            stdout: "y".repeat(40_000),
            stderr: String::new(),
        };
        let page = Request::parse(&json!({"id":1,"stream":"stdout"}))?.render(&output)?;
        assert_eq!(page["text"].as_str().map(str::len), Some(PAGE_BYTES));
        assert_eq!(page["next"], PAGE_BYTES);
        Ok(())
    }
}
