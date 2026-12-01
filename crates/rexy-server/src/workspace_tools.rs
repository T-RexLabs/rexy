use crate::workspace::{self, Page, ReadPage, ReadPosition, ReadRange, Workspace};
use harness_runtime::gateway::{Capability, Gateway, Outcome, TurnContext, TurnTool};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::{
    cell::Cell,
    sync::Arc,
    time::{Duration, Instant},
};

const VERSION: &str = "1";
const OUTPUT_BYTES: usize = 3_600;

pub(crate) const PINS: [Capability<'static>; 3] = [
    Capability {
        name: "workspace.list",
        version: VERSION,
    },
    Capability {
        name: "workspace.read",
        version: VERSION,
    },
    Capability {
        name: "workspace.search",
        version: VERSION,
    },
];

pub(crate) fn register(
    gateway: &mut Gateway<'_>,
    workspace: &Arc<Workspace>,
) -> Result<(), harness_runtime::gateway::Error> {
    for kind in [Kind::List, Kind::Read, Kind::Search] {
        gateway.register_turn_tool(Adapter {
            workspace: workspace.clone(),
            kind,
        })?;
    }
    Ok(())
}

#[derive(Clone, Copy)]
enum Kind {
    List,
    Read,
    Search,
}

struct Adapter {
    workspace: Arc<Workspace>,
    kind: Kind,
}

impl TurnTool for Adapter {
    fn capability(&self) -> Capability<'_> {
        match self.kind {
            Kind::List => PINS[0],
            Kind::Read => PINS[1],
            Kind::Search => PINS[2],
        }
    }

    fn description(&self) -> &'static str {
        match self.kind {
            Kind::List => "List files and subdirectories in one workspace directory.",
            Kind::Read => {
                "Read a UTF-8 workspace file using a relative path without @ or quotes. For code and documentation, use format=text with a count up to 120 for compact numbered lines. Start with a useful range. Continue a partial result with the returned next.first, next.offset, and revision. Offset is a UTF-8 byte position within the first line."
            }
            Kind::Search => {
                "Search UTF-8 files in a workspace directory for a literal, case-sensitive string."
            }
        }
    }

    fn argument_schema(&self) -> Value {
        let directory = json!({"type":"string","description":"Workspace-relative directory. Use . for the workspace root."});
        match self.kind {
            Kind::List => json!({
                "type":"object","properties":{"path":directory},"required":["path"],"additionalProperties":false,
            }),
            Kind::Read => json!({
                "type":"object",
                "properties":{
                    "path":{"type":"string","description":"Workspace-relative file path."},
                    "first":{"type":"integer","minimum":1,"default":1},
                    "count":{"type":"integer","minimum":1,"maximum":workspace::MAX_READ_LINES,"default":12},
                    "offset":{"type":"integer","minimum":0,"default":0},
                    "format":{"type":"string","enum":["items","text"],"default":"items"},
                    "revision":{"type":"string","description":"Revision returned by the previous page."}
                },
                "required":["path"],"additionalProperties":false,
            }),
            Kind::Search => json!({
                "type":"object",
                "properties":{"path":directory,"query":{"type":"string","minLength":1,"maxLength":256}},
                "required":["path","query"],"additionalProperties":false,
            }),
        }
    }

    fn validate(&self, arguments: &Value) -> Result<(), &'static str> {
        self.kind.parse(arguments).map(|_| ())
    }

    fn execute(&mut self, context: &TurnContext<'_>, arguments: &Value) -> Outcome {
        let next_check = Cell::new(Instant::now());
        let interrupted = Cell::new(false);
        let stop = || {
            let now = Instant::now();
            if now >= next_check.get() {
                next_check.set(now + Duration::from_millis(20));
                interrupted
                    .set(context.pause_requested() || crate::now_ms() >= context.deadline_ms);
            }
            interrupted.get()
        };
        let arguments = match self.kind.parse(arguments) {
            Ok(arguments) => arguments,
            Err(code) => return Outcome::Failed(code),
        };
        let result = match arguments {
            Arguments::List { path } => self.workspace.list(&path, &stop).and_then(fit),
            Arguments::Read {
                path,
                range,
                format,
            } => self
                .workspace
                .read(&path, &range, &stop)
                .and_then(|page| fit_read(page, &path, format)),
            Arguments::Search { path, query } => {
                self.workspace.search(&path, &query, &stop).and_then(fit)
            }
        };
        match result {
            Ok(value) => Outcome::Succeeded(value),
            Err(error) => Outcome::Failed(error.code()),
        }
    }

    fn reconcile(&mut self, _context: &TurnContext<'_>) -> Option<Outcome> {
        // No durable external effect may be left by these read-only adapters.
        Some(Outcome::Failed("workspace_read_interrupted"))
    }
}

impl Kind {
    fn parse(self, value: &Value) -> Result<Arguments, &'static str> {
        const INVALID: &str = "invalid_workspace_arguments";
        match self {
            Self::List => {
                let input: List = serde_json::from_value(value.clone()).map_err(|_| INVALID)?;
                directory(&input.path)?;
                Ok(Arguments::List { path: input.path })
            }
            Self::Read => {
                let input: Read = serde_json::from_value(value.clone()).map_err(|_| INVALID)?;
                if !workspace::valid_path(&input.path) {
                    return Err("invalid_workspace_path");
                }
                if input.first == 0 || !(1..=workspace::MAX_READ_LINES).contains(&input.count) {
                    return Err(INVALID);
                }
                Ok(Arguments::Read {
                    path: input.path,
                    format: input.format,
                    range: ReadRange {
                        start: ReadPosition {
                            first: input.first,
                            offset: input.offset,
                        },
                        count: input.count,
                        revision: input.revision,
                    },
                })
            }
            Self::Search => {
                let input: Search = serde_json::from_value(value.clone()).map_err(|_| INVALID)?;
                directory(&input.path)?;
                if input.query.is_empty()
                    || input.query.len() > 256
                    || input.query.chars().any(char::is_control)
                {
                    return Err(INVALID);
                }
                Ok(Arguments::Search {
                    path: input.path,
                    query: input.query,
                })
            }
        }
    }
}

fn directory(path: &str) -> Result<(), &'static str> {
    if path == "." || workspace::valid_path(path) {
        return Ok(());
    }
    Err("invalid_workspace_path")
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct List {
    path: String,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Read {
    path: String,
    #[serde(default = "first_line")]
    first: usize,
    #[serde(default = "read_count")]
    count: usize,
    #[serde(default)]
    offset: usize,
    #[serde(default)]
    format: ReadFormat,
    revision: Option<String>,
}

#[derive(Clone, Copy, Default, Deserialize)]
#[serde(rename_all = "snake_case")]
enum ReadFormat {
    #[default]
    Items,
    Text,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Search {
    path: String,
    query: String,
}

fn first_line() -> usize {
    1
}
fn read_count() -> usize {
    12
}

enum Arguments {
    List {
        path: String,
    },
    Read {
        path: String,
        range: ReadRange,
        format: ReadFormat,
    },
    Search {
        path: String,
        query: String,
    },
}

fn fit_read(mut page: ReadPage, path: &str, format: ReadFormat) -> Result<Value, workspace::Error> {
    loop {
        let value = match format {
            ReadFormat::Items => {
                serde_json::to_value(&page).map_err(|_| workspace::Error::Unavailable)?
            }
            ReadFormat::Text => text_read(&page, path),
        };
        let bytes = serde_json::to_vec(&value).map_err(|_| workspace::Error::Unavailable)?;
        if bytes.len() <= OUTPUT_BYTES {
            return Ok(value);
        }
        // A single fragment always fits. Stop if the page cannot advance.
        if page.items.len() <= 1 {
            return Err(workspace::Error::Unavailable);
        }
        let omitted = page.items.pop().ok_or(workspace::Error::Unavailable)?;
        page.next = Some(ReadPosition {
            first: omitted.line,
            offset: 0,
        });
        page.truncated = true;
    }
}

fn text_read(page: &ReadPage, path: &str) -> Value {
    let text = page
        .items
        .iter()
        .map(|item| format!("{}: {}", item.line, item.text))
        .collect::<Vec<_>>()
        .join("\n");
    json!({
        "path": path,
        "first": page.items.first().map(|item| item.line),
        "last": page.items.last().map(|item| item.line),
        "text": text,
        "truncated": page.truncated,
        "next": page.next,
        "revision": page.revision,
    })
}

fn fit<T: Serialize>(mut page: Page<T>) -> Result<Value, workspace::Error> {
    loop {
        let bytes = serde_json::to_vec(&page).map_err(|_| workspace::Error::Unavailable)?;
        if bytes.len() <= OUTPUT_BYTES {
            return serde_json::from_slice(&bytes).map_err(|_| workspace::Error::Unavailable);
        }
        page.items.pop();
        page.truncated = true;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn compact_read_returns_more_numbered_lines_with_the_same_byte_limit(
    ) -> Result<(), Box<dyn std::error::Error>> {
        let root = tempfile::tempdir()?;
        let path = "source_with_a_long_file_name.rs";
        let line = "    let ready = true;";
        std::fs::write(root.path().join(path), format!("{line}\n").repeat(96))?;
        let workspace = Workspace::open(root.path())?;
        let args = Kind::Read.parse(&json!({"path": path, "count": 96, "format": "text"}))?;
        let Arguments::Read {
            path,
            range,
            format,
        } = args
        else {
            return Err("expected read arguments".into());
        };
        let compact = fit_read(
            workspace
                .read(&path, &range, &|| false)
                .map_err(workspace::Error::code)?,
            &path,
            format,
        )
        .map_err(workspace::Error::code)?;
        let items = fit_read(
            workspace
                .read(&path, &range, &|| false)
                .map_err(workspace::Error::code)?,
            &path,
            ReadFormat::Items,
        )
        .map_err(workspace::Error::code)?;
        let expected = (1..=96)
            .map(|number| format!("{number}: {line}"))
            .collect::<Vec<_>>()
            .join("\n");

        assert_eq!(compact["text"], expected);
        assert_eq!(compact["first"], 1);
        assert_eq!(compact["last"], 96);
        assert!(compact["next"].is_null());
        assert_eq!(compact["revision"], items["revision"]);
        assert_eq!(items["truncated"], true);
        assert!(serde_json::to_vec(&compact)?.len() <= OUTPUT_BYTES);
        Ok(())
    }

    #[test]
    fn read_cursor_recovers_utf8_and_resumes_after_the_output_cap(
    ) -> Result<(), Box<dyn std::error::Error>> {
        let root = tempfile::tempdir()?;
        let path = root.path().join("notes.txt");
        let long = format!("{}é{}", "a".repeat(319), "b".repeat(500));
        let quoted_line = "\"".repeat(200) + "\n";
        let source = format!("{long}\n{}", quoted_line.repeat(20));
        std::fs::write(&path, &source)?;
        let adapter = Workspace::open(root.path())?;
        let mut position = ReadPosition {
            first: 1,
            offset: 0,
        };
        let mut expected_revision = None;
        let mut lines = std::collections::BTreeMap::<usize, String>::new();
        for _ in 0..16 {
            let page = adapter
                .read(
                    "notes.txt",
                    &ReadRange {
                        start: position,
                        count: 40,
                        revision: expected_revision.clone(),
                    },
                    &|| false,
                )
                .and_then(|page| fit_read(page, "notes.txt", ReadFormat::Items))
                .map_err(workspace::Error::code)?;
            for item in page["items"].as_array().ok_or("missing lines")? {
                let line = usize::try_from(item["line"].as_u64().ok_or("missing line")?)?;
                lines
                    .entry(line)
                    .or_default()
                    .push_str(item["text"].as_str().ok_or("missing text")?);
            }
            if page["next"].is_null() {
                break;
            }
            position = ReadPosition {
                first: usize::try_from(page["next"]["first"].as_u64().ok_or("missing first")?)?,
                offset: usize::try_from(page["next"]["offset"].as_u64().ok_or("missing offset")?)?,
            };
            if expected_revision.is_none() {
                assert_eq!(position.offset, 319);
            }
            expected_revision = Some(
                page["revision"]
                    .as_str()
                    .ok_or("missing revision")?
                    .to_owned(),
            );
        }
        assert_eq!(
            lines.values().map(String::as_str).collect::<Vec<_>>(),
            source.lines().collect::<Vec<_>>()
        );
        std::fs::write(&path, "replacement")?;
        assert!(matches!(
            adapter.read(
                "notes.txt",
                &ReadRange {
                    start: position,
                    count: 1,
                    revision: expected_revision
                },
                &|| false
            ),
            Err(workspace::Error::ReadChanged)
        ));
        Ok(())
    }
}
