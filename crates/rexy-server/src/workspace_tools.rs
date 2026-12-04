use crate::workspace::{
    self, Page, PathPattern, ReadPage, ReadPosition, ReadRange, SearchCursor, SearchOptions,
    SearchPage, Workspace,
};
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
        self.kind.pin()
    }

    fn description(&self) -> &'static str {
        match self.kind {
            Kind::List => "List files and subdirectories. Set pattern to find paths recursively, for example **/*.rs. If truncated, list narrower directories or use a more specific pattern.",
            Kind::Read => {
                "Read compact numbered lines from a UTF-8 workspace file. Use first and count to target the relevant code or documentation. Continue with next.first, next.offset, and revision. Offset is a UTF-8 byte position within the first line. Request format=items for individual line objects."
            }
            Kind::Search => {
                "Find exact strings in a UTF-8 file or recursively in a directory. Use query for one string or queries for up to eight alternatives. Narrow results with pattern, e.g. **/*.rs, or suffix, e.g. .rs. Request up to five lines of context on each side. Recursive searches skip generated directories and Git-ignored untracked paths unless include_ignored=true. Continue with next as after using the same query and scope. Pages describe live files, not a pinned snapshot. incomplete=true means some text or scope was not covered, even if next is present. If truncated with no next, narrow the search or read the relevant file; do not treat missing matches as absence."
            }
        }
    }

    fn argument_schema(&self) -> Value {
        let directory = json!({"type":"string","description":"Workspace-relative directory. Use . for the workspace root."});
        let pattern = json!({"type":"string","maxLength":512,"description":"Relative to path (the parent for a single file). * and ? match within a name. ** as a whole segment matches zero or more directories."});
        match self.kind {
            Kind::List => json!({
                "type":"object","properties":{"path":directory,"pattern":pattern},"required":["path"],"additionalProperties":false,
            }),
            Kind::Read => json!({
                "type":"object",
                "properties":{
                    "path":{"type":"string","description":"Workspace-relative file path."},
                    "first":{"type":"integer","minimum":1,"default":1},
                    "count":{"type":"integer","minimum":1,"maximum":workspace::MAX_READ_LINES,"default":120},
                    "offset":{"type":"integer","minimum":0,"default":0},
                    "format":{"type":"string","enum":["items","text"],"default":"text"},
                    "revision":{"type":"string","description":"Revision returned by the previous page."}
                },
                "required":["path"],"additionalProperties":false,
            }),
            Kind::Search => json!({
                "type":"object",
                "properties":{
                    "path":{"type":"string","description":"Workspace-relative file or directory. Use . for the workspace root."},
                    "query":{"type":"string","minLength":1,"maxLength":256},
                    "queries":{"type":"array","minItems":1,"maxItems":8,"items":{"type":"string","minLength":1,"maxLength":256}},
                    "suffix":{"type":"string","minLength":1,"maxLength":128},
                    "pattern":pattern,
                    "context":{"type":"integer","minimum":0,"maximum":5},
                    "include_ignored":{"type":"boolean","default":false},
                    "after":{"type":"object","required":["path","line"],"additionalProperties":false,"properties":{"path":{"type":"string"},"line":{"type":"integer","minimum":1}}}
                },
                "required":["path"],"additionalProperties":false,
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
        match self.kind.perform(&self.workspace, arguments, &stop) {
            Ok(value) => Outcome::Succeeded(value),
            Err(code) => Outcome::Failed(code),
        }
    }

    fn reconcile(&mut self, _context: &TurnContext<'_>) -> Option<Outcome> {
        // No durable external effect may be left by these read-only adapters.
        Some(Outcome::Failed("workspace_read_interrupted"))
    }
}

/// Reports whether a Lua plugin can be granted this read-only workspace capability.
pub(crate) fn read_only_capability(name: &str) -> bool {
    Kind::named(name).is_some()
}

/// Performs a read-only workspace capability for code other than the model, such as a
/// Lua plugin, with the same path policy and output limits as the model's tools.
pub(crate) fn read_only(
    workspace: &Workspace,
    capability: &str,
    arguments: &Value,
    stop: &impl Fn() -> bool,
) -> Result<Value, &'static str> {
    Kind::named(capability)
        .ok_or("capability_unavailable")?
        .perform(workspace, arguments, stop)
}

impl Kind {
    fn named(name: &str) -> Option<Self> {
        [Self::List, Self::Read, Self::Search]
            .into_iter()
            .find(|kind| kind.pin().name == name)
    }

    fn pin(self) -> Capability<'static> {
        match self {
            Self::List => PINS[0],
            Self::Read => PINS[1],
            Self::Search => PINS[2],
        }
    }

    fn perform(
        self,
        workspace: &Workspace,
        arguments: &Value,
        stop: &impl Fn() -> bool,
    ) -> Result<Value, &'static str> {
        let result = match self.parse(arguments)? {
            Arguments::List { path, pattern } => match pattern {
                Some(pattern) => workspace.list_matching(&path, &pattern, stop),
                None => workspace.list(&path, stop),
            }
            .and_then(fit),
            Arguments::Read {
                path,
                range,
                format,
            } => workspace
                .read(&path, &range, stop)
                .and_then(|page| fit_read(page, &path, range.start.offset, format)),
            Arguments::Search { path, options } => {
                workspace.search(&path, &options, stop).and_then(fit_search)
            }
        };
        result.map_err(workspace::Error::code)
    }

    fn parse(self, value: &Value) -> Result<Arguments, &'static str> {
        const INVALID: &str = "invalid_workspace_arguments";
        match self {
            Self::List => {
                let input: List = serde_json::from_value(value.clone()).map_err(|_| INVALID)?;
                directory(&input.path)?;
                Ok(Arguments::List {
                    path: input.path,
                    pattern: input
                        .pattern
                        .as_deref()
                        .map(PathPattern::parse)
                        .transpose()?,
                })
            }
            Self::Read => {
                let input: Read = serde_json::from_value(value.clone()).map_err(|_| INVALID)?;
                if !workspace::valid_path(&input.path) {
                    return Err("invalid_workspace_path");
                }
                if input.first == 0 || input.count == 0 {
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
                        // A larger page is served as the first page with a
                        // continuation, so a model that asks for too much still
                        // makes progress instead of repeating a rejected call.
                        count: input.count.min(workspace::MAX_READ_LINES),
                        revision: input.revision,
                    },
                })
            }
            Self::Search => {
                let input: Search = serde_json::from_value(value.clone()).map_err(|_| INVALID)?;
                directory(&input.path)?;
                let queries = match (input.query, input.queries) {
                    (Some(query), None) => vec![query],
                    (None, Some(queries)) => queries,
                    _ => return Err(INVALID),
                };
                let valid = |value: &str, bytes| {
                    !value.is_empty()
                        && value.len() <= bytes
                        && !value.chars().any(char::is_control)
                };
                if queries.is_empty()
                    || queries.len() > 8
                    || queries.iter().any(|query| !valid(query, 256))
                    || input.context > 5
                    || input
                        .suffix
                        .as_ref()
                        .is_some_and(|suffix| !valid(suffix, 128))
                {
                    return Err(INVALID);
                }
                if input.after.as_ref().is_some_and(|after| {
                    after.line == 0
                        || !workspace::valid_path(&after.path)
                        || !(input.path == "."
                            || after.path == input.path
                            || after
                                .path
                                .strip_prefix(&input.path)
                                .is_some_and(|suffix| suffix.starts_with('/')))
                }) {
                    return Err(INVALID);
                }
                Ok(Arguments::Search {
                    path: input.path,
                    options: SearchOptions {
                        queries,
                        suffix: input.suffix,
                        context: input.context,
                        pattern: input
                            .pattern
                            .as_deref()
                            .map(PathPattern::parse)
                            .transpose()?,
                        include_ignored: input.include_ignored,
                        after: input.after,
                    },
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
    pattern: Option<String>,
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
    Items,
    #[default]
    Text,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Search {
    path: String,
    query: Option<String>,
    queries: Option<Vec<String>>,
    suffix: Option<String>,
    pattern: Option<String>,
    #[serde(default)]
    context: usize,
    #[serde(default)]
    include_ignored: bool,
    after: Option<SearchCursor>,
}

fn first_line() -> usize {
    1
}
fn read_count() -> usize {
    workspace::MAX_READ_LINES
}

enum Arguments {
    List {
        path: String,
        pattern: Option<PathPattern>,
    },
    Read {
        path: String,
        range: ReadRange,
        format: ReadFormat,
    },
    Search {
        path: String,
        options: SearchOptions,
    },
}

fn fit_read(
    mut page: ReadPage,
    path: &str,
    offset: usize,
    format: ReadFormat,
) -> Result<Value, workspace::Error> {
    let mut raw_bytes = page.items.iter().map(|item| item.text.len()).sum::<usize>();
    while raw_bytes > OUTPUT_BYTES && page.items.len() > 1 {
        raw_bytes -= drop_last_line(&mut page)?;
    }
    loop {
        let value = read_value(&page, path, format)?;
        if fits(&value)? {
            return Ok(value);
        }
        if page.items.len() <= 1 {
            return fit_fragment(page, path, offset, format);
        }
        drop_last_line(&mut page)?;
    }
}

fn drop_last_line(page: &mut ReadPage) -> Result<usize, workspace::Error> {
    let omitted = page.items.pop().ok_or(workspace::Error::Unavailable)?;
    page.next = Some(ReadPosition {
        first: omitted.line,
        offset: 0,
    });
    page.truncated = true;
    Ok(omitted.text.len())
}

fn read_value(page: &ReadPage, path: &str, format: ReadFormat) -> Result<Value, workspace::Error> {
    match format {
        ReadFormat::Items => serde_json::to_value(page).map_err(|_| workspace::Error::Unavailable),
        ReadFormat::Text => Ok(text_read(page, path)),
    }
}

fn fits(value: &Value) -> Result<bool, workspace::Error> {
    let bytes = serde_json::to_vec(value).map_err(|_| workspace::Error::Unavailable)?;
    Ok(bytes.len() <= OUTPUT_BYTES)
}

fn fit_fragment(
    mut page: ReadPage,
    path: &str,
    offset: usize,
    format: ReadFormat,
) -> Result<Value, workspace::Error> {
    let item = page
        .items
        .first_mut()
        .ok_or(workspace::Error::Unavailable)?;
    let line = item.line;
    let text = std::mem::take(&mut item.text);
    let boundaries: Vec<_> = text
        .char_indices()
        .take_while(|(index, _)| *index <= OUTPUT_BYTES)
        .map(|(index, _)| index)
        .filter(|index| *index != 0)
        .collect();
    page.truncated = true;
    let mut fragment = |end: usize| {
        page.next = Some(ReadPosition {
            first: line,
            offset: offset + end,
        });
        page.items[0].text = text[..end].into();
        read_value(&page, path, format)
    };
    let count =
        boundaries.partition_point(|&end| fragment(end).and_then(|value| fits(&value)) == Ok(true));
    let index = count.checked_sub(1).ok_or(workspace::Error::Unavailable)?;
    fragment(boundaries[index])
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

fn fit_search(mut page: SearchPage) -> Result<Value, workspace::Error> {
    loop {
        let bytes = serde_json::to_vec(&page).map_err(|_| workspace::Error::Unavailable)?;
        if bytes.len() <= OUTPUT_BYTES {
            return serde_json::from_slice(&bytes).map_err(|_| workspace::Error::Unavailable);
        }
        page.items.pop();
        page.truncated = true;
        page.next = page.items.last().map(workspace::SearchMatch::cursor);
        page.incomplete |= page.items.is_empty();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn search_page(
        workspace: &Workspace,
        args: &Value,
    ) -> Result<Value, Box<dyn std::error::Error>> {
        let Arguments::Search { path, options } = Kind::Search.parse(args)? else {
            return Err("expected search arguments".into());
        };
        Ok(fit_search(
            workspace
                .search(&path, &options, &|| false)
                .map_err(workspace::Error::code)?,
        )
        .map_err(workspace::Error::code)?)
    }

    #[test]
    fn search_continuation_preserves_every_match_across_output_and_hit_limits(
    ) -> Result<(), Box<dyn std::error::Error>> {
        let root = tempfile::tempdir()?;
        std::fs::create_dir(root.path().join("a"))?;
        let contents = format!("needle {}\n", "x".repeat(240)).repeat(23);
        std::fs::write(root.path().join("a/source.rs"), &contents)?;
        std::fs::write(root.path().join("a.rs"), &contents)?;
        let workspace = Workspace::open(root.path())?;
        let mut args = json!({"path":".","query":"needle","context":1});
        let mut observed = Vec::new();
        for _ in 0..46 {
            let page = search_page(&workspace, &args)?;
            assert_eq!(page["incomplete"], false);
            for item in page["items"].as_array().ok_or("missing items")? {
                observed.push((
                    item["path"].as_str().ok_or("path")?.to_owned(),
                    item["line"].as_u64().ok_or("line")?,
                ));
            }
            if page["next"].is_null() {
                assert_eq!(page["truncated"], false);
                break;
            }
            args["after"] = page["next"].clone();
        }
        let expected: Vec<_> = ["a/source.rs", "a.rs"]
            .into_iter()
            .flat_map(|path| (1..=23).map(move |line| (path.to_owned(), line)))
            .collect();
        assert_eq!(observed, expected);
        Ok(())
    }

    #[test]
    fn search_respects_git_ignore_without_suppressing_tracked_sources(
    ) -> Result<(), Box<dyn std::error::Error>> {
        let root = tempfile::tempdir()?;
        let git = |argv: &[&str]| -> Result<(), Box<dyn std::error::Error>> {
            if !std::process::Command::new("git")
                .args(argv)
                .current_dir(root.path())
                .output()?
                .status
                .success()
            {
                return Err("git fixture failed".into());
            }
            Ok(())
        };
        git(&["init", "--quiet"])?;
        std::fs::write(root.path().join("tracked.txt"), "needle")?;
        git(&["add", "tracked.txt"])?;
        std::fs::write(root.path().join(".gitignore"), "*.txt\n")?;
        std::fs::write(root.path().join("ignored.txt"), "needle")?;
        let workspace = Workspace::open(root.path())?;
        let page = search_page(&workspace, &json!({"path":".","query":"needle"}))?;
        assert_eq!(page["items"].as_array().ok_or("items")?.len(), 1);
        assert_eq!(page["items"][0]["path"], "tracked.txt");
        let page = search_page(
            &workspace,
            &json!({"path":".","query":"needle","include_ignored":true}),
        )?;
        assert_eq!(page["items"].as_array().ok_or("items")?.len(), 2);
        Ok(())
    }

    #[test]
    fn broad_search_skips_generated_trees_and_explicit_scope_can_read_them(
    ) -> Result<(), Box<dyn std::error::Error>> {
        let root = tempfile::tempdir()?;
        std::fs::create_dir(root.path().join("target"))?;
        for i in 0..4100 {
            std::fs::write(root.path().join(format!("target/{i}.txt")), "needle")?;
        }
        std::fs::write(root.path().join("z.txt"), "needle")?;
        let workspace = Workspace::open(root.path())?;
        let page = search_page(&workspace, &json!({"path":".","query":"needle"}))?;
        assert_eq!(page["items"][0]["path"], "z.txt");
        assert_eq!(page["truncated"], false);
        let page = search_page(&workspace, &json!({"path":"target","query":"needle"}))?;
        assert_eq!(page["incomplete"], true);
        let page = search_page(&workspace, &json!({"path":"target/0.txt","query":"needle"}))?;
        assert_eq!(page["items"][0]["path"], "target/0.txt");
        assert!(Kind::Search
            .parse(&json!({"path":"target","query":"needle","after":{"path":"other.txt","line":1}}))
            .is_err());
        Ok(())
    }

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
            0,
            format,
        )
        .map_err(workspace::Error::code)?;
        let items = fit_read(
            workspace
                .read(&path, &range, &|| false)
                .map_err(workspace::Error::code)?,
            &path,
            0,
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
    fn an_oversized_read_returns_the_first_page_with_a_continuation(
    ) -> Result<(), Box<dyn std::error::Error>> {
        let root = tempfile::tempdir()?;
        std::fs::write(root.path().join("long.txt"), "line\n".repeat(300))?;
        let workspace = Workspace::open(root.path())?;
        let Arguments::Read {
            path,
            range,
            format,
        } = Kind::Read.parse(&json!({"path": "long.txt", "first": 1, "count": 260}))?
        else {
            return Err("expected read arguments".into());
        };
        let page = fit_read(
            workspace
                .read(&path, &range, &|| false)
                .map_err(workspace::Error::code)?,
            &path,
            0,
            format,
        )
        .map_err(workspace::Error::code)?;

        assert_eq!(page["first"], 1);
        assert_eq!(page["last"], workspace::MAX_READ_LINES);
        assert_eq!(page["next"]["first"], workspace::MAX_READ_LINES + 1);
        assert!(Kind::Read
            .parse(&json!({"path": "long.txt", "count": 0}))
            .is_err());
        Ok(())
    }

    #[test]
    fn read_cursor_recovers_utf8_and_resumes_after_the_output_cap(
    ) -> Result<(), Box<dyn std::error::Error>> {
        let root = tempfile::tempdir()?;
        let path = root.path().join("notes.txt");
        let long = format!("{}é{}", "a".repeat(319), "é".repeat(2400));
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
                .and_then(|page| fit_read(page, "notes.txt", position.offset, ReadFormat::Items))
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
                assert!(position.offset > 320 && long.is_char_boundary(position.offset));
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
