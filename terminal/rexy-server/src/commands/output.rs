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
    json!({
        "exit_code": output.exit_code, "detail": output.detail,
        "stdout": stdout, "stderr": stderr,
        "truncated": stdout_next.is_some() || stderr_next.is_some(),
        "next": {"stdout": stdout_next, "stderr": stderr_next},
        "diagnostics": compiler_diagnostics(&output.stdout),
    })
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
