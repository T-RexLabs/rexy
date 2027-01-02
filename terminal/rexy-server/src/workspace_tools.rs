use crate::workspace::{
    self, Page, PathPattern, Query, ReadPage, ReadPosition, ReadRange, SearchCursor, SearchOptions,
    SearchPage, Workspace,
};
use harness_runtime::gateway::{
    Capability, ConcurrentRead, Gateway, Outcome, ReadContext, TurnContext, TurnTool,
};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::{
    cell::Cell,
    sync::Arc,
    time::{Duration, Instant},
};

mod explorer;
pub(crate) use explorer::{
    context_bytes as explorer_context_bytes, register as register_explorer,
    scope_authorized as explorer_scope_authorized, tool_pins as explorer_tool_pins,
    Profile as ExplorerProfile, Request as ExplorerRequest, Scope as ExplorerScope,
    MAX_CONTEXT_BYTES as MAX_DELEGATION_CONTEXT_BYTES,
};

const VERSION: &str = "1";
/// Serialized bytes of one result, well inside the gateway payload limit.
const OUTPUT_BYTES: usize = 24 * 1024;
/// Compiled size allowed for a model-supplied regular expression.
const REGEX_SIZE_LIMIT: usize = 256 * 1024;
const MAX_CONTEXT: usize = 10;
const MAX_QUERIES: usize = 8;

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
pub(crate) enum Kind {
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

    fn revision_matches(&self, path: &str, revision: &str) -> bool {
        if !matches!(self.kind, Kind::Read) || !workspace::valid_path(path) {
            return false;
        }
        let range = ReadRange {
            start: ReadPosition {
                first: 1,
                offset: 0,
            },
            count: 1,
            revision: Some(revision.to_owned()),
        };
        self.workspace.read(path, &range, &|| false).is_ok()
    }

    fn description(&self) -> &'static str {
        if std::env::var_os("REXY_DESKTOP").is_some_and(|value| value == "1") {
            return match self.kind {
                Kind::List => "List up to 500 children. Use pattern for recursive matches. Narrow if truncated.",
                Kind::Read => "Read numbered UTF-8 lines (1 MiB file, 24 KiB/page). Prefer whole files. Continue with next.first, next.offset (byte within line) and revision, including for clipped lines. items returns line objects.",
                Kind::Search => "Search UTF-8 lines recursively. Set query or queries. Rust regex supports (?i). Returns items (path,line,text), up to 100 matches/24 KiB. Skips generated and ignored paths by default. Pass next as after with unchanged options. Pages are live. Narrow truncated results without next. Incomplete results cannot establish absence.",
            };
        }
        match self.kind {
            Kind::List => "List files and subdirectories, up to 500 items per call. Set pattern to find paths recursively, for example **/*.rs. If truncated, list narrower directories or use a more specific pattern.",
            Kind::Read => {
                "Read numbered lines from a UTF-8 workspace file up to 1 MiB. One call returns up to 2,000 lines and 24 KiB; read whole files or large sections instead of many small slices. Use first and count to target a range. Lines over 2,000 bytes are cut with a marker that names the offset to continue from. Continue with next.first, next.offset, and revision. Offset is a UTF-8 byte position within the first line. Request format=items for individual line objects."
            }
            Kind::Search => {
                "Find text in a UTF-8 file or recursively in a directory. Use query for one string or queries for up to eight alternatives; set regex=true to treat them as Rust regular expressions (linear-time, one line at a time, use (?i) for case-insensitive). Returns {items: [{path, line, text}], truncated, incomplete, next} with up to 100 matches and 24 KiB per call. Narrow results with pattern, e.g. **/*.rs, or suffix, e.g. .rs. Request up to ten lines of context on each side. Recursive searches skip generated directories and Git-ignored untracked paths unless include_ignored=true. Continue with next as after using the same query and scope. Pages describe live files, not a pinned snapshot. incomplete=true means some text or scope was not covered, even if next is present. If truncated with no next, narrow the search or read the relevant file; do not treat missing matches as absence."
            }
        }
    }

    fn argument_schema(&self) -> Value {
        self.kind.argument_schema()
    }

    fn validate(&self, arguments: &Value) -> Result<(), &'static str> {
        self.kind.parse(arguments).map(|_| ())
    }

    fn validation_hint(&self, arguments: &Value, code: &str) -> Option<String> {
        match code {
            "invalid_workspace_path_pattern" => Some(
                "Use a relative pattern such as **/*.rs. Use separate calls for alternatives. Braces and brackets are unsupported.".into(),
            ),
            "workspace_search_context_must_be_0_to_10" => Some(format!(
                "Set context to 0 through {MAX_CONTEXT}. For more lines, use workspace.read on the matching file."
            )),
            "invalid_workspace_arguments" if matches!(self.kind, Kind::Search) => {
                search_argument_hint(arguments)
            }
            "invalid_workspace_regex" => regex_hint(arguments),
            _ => None,
        }
    }

    fn program_source(&self) -> Option<&str> {
        Some("workspace")
    }

    fn concurrent_read(&self) -> Option<&dyn ConcurrentRead> {
        Some(self)
    }

    fn execute(&mut self, context: &TurnContext<'_>, arguments: &Value) -> Outcome {
        context.run_read(self, arguments)
    }

    fn reconcile(&mut self, _context: &TurnContext<'_>) -> Option<Outcome> {
        // No durable external effect may be left by these read-only adapters.
        Some(Outcome::Failed("workspace_read_interrupted"))
    }
}

fn search_argument_hint(arguments: &Value) -> Option<String> {
    // Only name known fields. Unknown keys and values may contain private text.
    if let Some(field) = ["limit", "max_matches", "max_files"]
        .into_iter()
        .find(|key| arguments.get(*key).is_some())
    {
        return Some(format!(
            "Remove {field}. Narrow the path or pattern. To continue, pass the returned next object as after."
        ));
    }
    let input: Search = serde_json::from_value(arguments.clone()).ok()?;
    if input.after.is_some_and(|cursor| cursor.line == 0) {
        return Some("Omit after on the first page. For later pages, copy next into after unchanged. Line numbers start at 1.".into());
    }
    let queries = search_queries(input.query, input.queries);
    if let Some(queries) = queries.filter(|q| (1..=MAX_QUERIES).contains(&q.len())) {
        return queries
            .iter()
            .any(|q| q.chars().any(char::is_control))
            .then(|| {
                "Remove control characters from the search text. Search one line at a time.".into()
            });
    }
    Some(format!(
        "Use query for one string or queries for 1 to {MAX_QUERIES} strings. Split larger lists across calls."
    ))
}

fn search_queries(query: Option<String>, queries: Option<Vec<String>>) -> Option<Vec<String>> {
    match (query, queries) {
        (Some(query), None) => Some(vec![query]),
        (None, Some(queries)) => Some(queries),
        _ => None,
    }
}

fn regex_hint(arguments: &Value) -> Option<String> {
    // Only this error has passed the query count and length checks.
    // Keep the parser's explanation, never its rendering of the pattern.
    let input: Search = serde_json::from_value(arguments.clone()).ok()?;
    let queries = search_queries(input.query, input.queries)?;
    match compile(&queries).err()? {
        regex::Error::Syntax(message) => {
            let reason = message.lines().last()?.strip_prefix("error: ")?;
            Some(format!(
                "The regex parser reported {reason}. For literal text, omit regex."
            ))
        }
        regex::Error::CompiledTooBig(_) => Some("Simplify the regex or split the search.".into()),
        _ => None,
    }
}

impl Kind {
    pub(crate) fn private_schema(self) -> Value {
        let mut schema = self.argument_schema();
        if let Some(properties) = schema["properties"].as_object_mut() {
            properties.remove("include_ignored");
        }
        schema
    }

    pub(crate) fn read_private(
        self,
        workspace: &Workspace,
        arguments: &Value,
        stop: &impl Fn() -> bool,
    ) -> Result<Value, &'static str> {
        Self::perform_parsed(workspace, self.parse_private(arguments)?, stop)
    }

    pub(crate) fn validate_private(self, arguments: &Value) -> Result<(), &'static str> {
        self.parse_private(arguments).map(|_| ())
    }

    fn parse_private(self, arguments: &Value) -> Result<Arguments, &'static str> {
        let parsed = self.parse(arguments)?;
        if matches!(&parsed, Arguments::Search { options, .. } if options.include_ignored) {
            return Err("implementation_search_option_unavailable");
        }
        Ok(parsed)
    }

    fn argument_schema(self) -> Value {
        let directory = json!({"type":"string","description":"Workspace-relative directory. Use . for the workspace root."});
        let pattern = json!({"type":"string","maxLength":512,"description":"Relative to path (the parent for a single file). * and ? match within a name. ** as a whole segment matches zero or more directories. Use separate calls for alternatives. Braces and brackets are unsupported."});
        match self {
            Kind::List => json!({
                "type":"object","properties":{"path":directory,"pattern":pattern},"required":["path"],"additionalProperties":false,
            }),
            Kind::Read => json!({
                "type":"object",
                "properties":{
                    "path":{"type":"string","description":"Workspace-relative file path."},
                    "first":{"type":"integer","minimum":1,"default":1},
                    "count":{"type":"integer","minimum":1,"maximum":workspace::MAX_READ_LINES,"default":workspace::MAX_READ_LINES},
                    "offset":{"type":"integer","minimum":0,"default":0},
                    "format":{"type":"string","enum":["items","text","revision"],"default":"text"},
                    "revision":{"type":"string","description":"Revision returned by the previous page."}
                },
                "required":["path"],"additionalProperties":false,
            }),
            Kind::Search => json!({
                "type":"object",
                "properties":{
                    "path":{"type":"string","description":"Workspace-relative file or directory. Use . for the workspace root."},
                    "query":{"type":"string","minLength":1,"maxLength":256},
                    "queries":{"type":"array","minItems":1,"maxItems":MAX_QUERIES,"items":{"type":"string","minLength":1,"maxLength":256}},
                    "regex":{"type":"boolean","default":false,"description":"Treat query or queries as Rust regular expressions matched against each line."},
                    "suffix":{"type":"string","minLength":1,"maxLength":128},
                    "pattern":pattern,
                    "context":{"type":"integer","minimum":0,"maximum":MAX_CONTEXT},
                    "include_ignored":{"type":"boolean","default":false},
                    "after":{"type":"object","required":["path","line"],"additionalProperties":false,"properties":{"path":{"type":"string"},"line":{"type":"integer","minimum":1}}}
                },
                "required":["path"],"additionalProperties":false,
            }),
        }
    }
}

impl ConcurrentRead for Adapter {
    fn execute_read(&self, context: &ReadContext<'_>, arguments: &Value) -> Outcome {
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
        Self::perform_parsed(workspace, self.parse(arguments)?, stop)
    }

    fn perform_parsed(
        workspace: &Workspace,
        arguments: Arguments,
        stop: &impl Fn() -> bool,
    ) -> Result<Value, &'static str> {
        let result = match arguments {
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
                .and_then(|page| fit_read(page, &path, format)),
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
                let queries = search_queries(input.query, input.queries).ok_or(INVALID)?;
                let valid = |value: &str, bytes| {
                    !value.is_empty()
                        && value.len() <= bytes
                        && !value.chars().any(char::is_control)
                };
                if input.context > MAX_CONTEXT {
                    return Err("workspace_search_context_must_be_0_to_10");
                }
                if queries.is_empty()
                    || queries.len() > MAX_QUERIES
                    || queries.iter().any(|query| !valid(query, 256))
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
                let query = if input.regex {
                    Query::Pattern(compile(&queries).map_err(|_| "invalid_workspace_regex")?)
                } else {
                    Query::Literals(queries)
                };
                Ok(Arguments::Search {
                    path: input.path,
                    options: SearchOptions {
                        query,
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

/// Compiles the alternatives as one bounded expression, reporting a precise code on failure.
fn compile(queries: &[String]) -> Result<regex::Regex, regex::Error> {
    let combined = queries
        .iter()
        .map(|query| format!("(?:{query})"))
        .collect::<Vec<_>>()
        .join("|");
    regex::RegexBuilder::new(&combined)
        .size_limit(REGEX_SIZE_LIMIT)
        .dfa_size_limit(REGEX_SIZE_LIMIT)
        .build()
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
    Revision,
    #[default]
    Text,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Search {
    path: String,
    query: Option<String>,
    queries: Option<Vec<String>>,
    #[serde(default)]
    regex: bool,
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

fn fit_read(mut page: ReadPage, path: &str, format: ReadFormat) -> Result<Value, workspace::Error> {
    // Each serialized line costs at least its text plus this fixed framing, so
    // this prunes the bulk of an oversized page without serializing it.
    let framing = match format {
        ReadFormat::Items => path.len() + 30,
        ReadFormat::Text => 5,
        ReadFormat::Revision => return read_value(&page, path, format),
    };
    let mut lower_bound = page
        .items
        .iter()
        .map(|item| item.text.len() + framing)
        .sum::<usize>();
    while lower_bound > OUTPUT_BYTES && page.items.len() > 1 {
        lower_bound -= drop_last_line(&mut page)? + framing;
    }
    loop {
        let value = read_value(&page, path, format)?;
        if fits(&value)? {
            return Ok(value);
        }
        // A single line is capped far below the output limit, so a page that
        // still does not fit has at least two lines.
        if page.items.len() <= 1 {
            return Err(workspace::Error::Unavailable);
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
        // A freshness check is not evidence that the file contents were reviewed.
        ReadFormat::Revision => Ok(json!({"checked_revision": page.revision})),
    }
}

fn fits(value: &Value) -> Result<bool, workspace::Error> {
    let bytes = serde_json::to_vec(value).map_err(|_| workspace::Error::Unavailable)?;
    Ok(bytes.len() <= OUTPUT_BYTES)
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

// The full page already failed. Discard at least one item, then keep every
// prefix that might fit. The caller checks the exact envelope and cursor again.
fn trim_oversized<T: Serialize>(items: &mut Vec<T>) -> Result<(), workspace::Error> {
    items.pop().ok_or(workspace::Error::Unavailable)?;
    let mut bytes = Vec::new();
    for (index, item) in items.iter().enumerate() {
        serde_json::to_writer(&mut bytes, item).map_err(|_| workspace::Error::Unavailable)?;
        // There is one comma before each item except the first.
        if bytes.len() + index > OUTPUT_BYTES {
            items.truncate(index);
            break;
        }
    }
    Ok(())
}

fn fit<T: Serialize>(mut page: Page<T>) -> Result<Value, workspace::Error> {
    loop {
        let bytes = serde_json::to_vec(&page).map_err(|_| workspace::Error::Unavailable)?;
        if bytes.len() <= OUTPUT_BYTES {
            return serde_json::from_slice(&bytes).map_err(|_| workspace::Error::Unavailable);
        }
        trim_oversized(&mut page.items)?;
        page.truncated = true;
    }
}

fn fit_search(mut page: SearchPage) -> Result<Value, workspace::Error> {
    loop {
        let bytes = serde_json::to_vec(&page).map_err(|_| workspace::Error::Unavailable)?;
        if bytes.len() <= OUTPUT_BYTES {
            return serde_json::from_slice(&bytes).map_err(|_| workspace::Error::Unavailable);
        }
        trim_oversized(&mut page.items)?;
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
    fn dense_literal_search_checks_for_interruption_in_batches(
    ) -> Result<(), Box<dyn std::error::Error>> {
        let root = tempfile::tempdir()?;
        let text = format!("{}åland\r\n", "x\n".repeat(65_536));
        std::fs::write(root.path().join("dense.txt"), text)?;
        let workspace = Workspace::open(root.path())?;
        let Arguments::Search { path, options } =
            Kind::Search.parse(&json!({"path":"dense.txt","query":"åland"}))?
        else {
            return Err("expected search arguments".into());
        };
        let checks = Cell::new(0);
        let page = workspace
            .search(&path, &options, &|| {
                checks.set(checks.get() + 1);
                false
            })
            .map_err(workspace::Error::code)?;
        assert_eq!(
            json!(page)["items"],
            json!([{"path":"dense.txt","line":65537,"text":"åland"}])
        );
        assert!(checks.get() < 1024, "{} interruption checks", checks.get());
        Ok(())
    }

    #[test]
    fn resumed_search_keeps_context_before_the_cursor() -> Result<(), Box<dyn std::error::Error>> {
        let root = tempfile::tempdir()?;
        let text = "åland\r\n\r\nåland\r\nslut";
        std::fs::write(root.path().join("names.txt"), text)?;
        let workspace = Workspace::open(root.path())?;
        let page = search_page(
            &workspace,
            &json!({"path":"names.txt","query":"^åland$","regex":true,"context":2,
                    "after":{"path":"names.txt","line":1}}),
        )?;
        assert_eq!(
            page["items"],
            json!([{"path":"names.txt","line":3,"text":"åland",
            "context":"1: åland\n2: \n3: åland\n4: slut\n",
            "revision":workspace::text_revision(text)}])
        );
        Ok(())
    }

    #[test]
    fn search_continuation_preserves_every_match_across_output_and_hit_limits(
    ) -> Result<(), Box<dyn std::error::Error>> {
        let root = tempfile::tempdir()?;
        std::fs::create_dir(root.path().join("a"))?;
        let contents = format!("needle {}\n", "å\"\t".repeat(60)).repeat(23);
        std::fs::write(root.path().join("a/source.rs"), &contents)?;
        std::fs::write(root.path().join("a.rs"), &contents)?;
        let workspace = Workspace::open(root.path())?;
        let mut args = json!({"path":".","query":"needle","context":1});
        let mut observed = Vec::new();
        let mut previous: Option<Value> = None;
        for _ in 0..46 {
            let page = search_page(&workspace, &args)?;
            assert_eq!(page["incomplete"], false);
            assert!(fits(&page).map_err(workspace::Error::code)?);
            if let Some(mut extended) = previous.take() {
                let next = &page["items"][0];
                extended["items"]
                    .as_array_mut()
                    .ok_or("items")?
                    .push(next.clone());
                extended["next"] = json!({"path":next["path"],"line":next["line"]});
                assert!(!fits(&extended).map_err(workspace::Error::code)?);
            }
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
            previous = Some(page);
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
    fn compact_read_returns_more_numbered_lines_than_the_item_format_within_the_byte_limit(
    ) -> Result<(), Box<dyn std::error::Error>> {
        let root = tempfile::tempdir()?;
        let path = "source_with_a_long_file_name.rs";
        let line = "    let ready = true;";
        std::fs::write(root.path().join(path), format!("{line}\n").repeat(700))?;
        let workspace = Workspace::open(root.path())?;
        let args = Kind::Read.parse(&json!({"path": path, "count": 700, "format": "text"}))?;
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
        let expected = (1..=700)
            .map(|number| format!("{number}: {line}"))
            .collect::<Vec<_>>()
            .join("\n");

        assert_eq!(compact["text"], expected);
        assert_eq!(compact["first"], 1);
        assert_eq!(compact["last"], 700);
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
        std::fs::write(root.path().join("long.txt"), "line\n".repeat(2_500))?;
        let workspace = Workspace::open(root.path())?;
        let Arguments::Read {
            path,
            range,
            format,
        } = Kind::Read.parse(&json!({"path": "long.txt", "first": 1, "count": 3000}))?
        else {
            return Err("expected read arguments".into());
        };
        let page = fit_read(
            workspace
                .read(&path, &range, &|| false)
                .map_err(workspace::Error::code)?,
            &path,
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
    fn a_long_line_is_cut_with_a_marker_whose_offset_resumes_on_a_character_boundary(
    ) -> Result<(), Box<dyn std::error::Error>> {
        let root = tempfile::tempdir()?;
        let path = root.path().join("notes.txt");
        let long = format!("{}é{}", "a".repeat(1_999), "é".repeat(2_400));
        let source = format!("{long}\nshort\n");
        std::fs::write(&path, &source)?;
        let workspace = Workspace::open(root.path())?;
        let read = |first: usize, offset: usize, revision: Option<String>| {
            workspace
                .read(
                    "notes.txt",
                    &ReadRange {
                        start: ReadPosition { first, offset },
                        count: 40,
                        revision,
                    },
                    &|| false,
                )
                .and_then(|page| fit_read(page, "notes.txt", ReadFormat::Items))
        };
        let mut rebuilt = String::new();
        let mut offset = 0;
        let mut revision = None;
        loop {
            let page = read(1, offset, revision.clone()).map_err(workspace::Error::code)?;
            let text = page["items"][0]["text"].as_str().ok_or("missing text")?;
            revision = page["revision"].as_str().map(str::to_owned);
            let Some((shown, marker)) = text.split_once('…') else {
                rebuilt.push_str(text);
                assert_eq!(page["items"][1]["text"], "short");
                break;
            };
            rebuilt.push_str(shown);
            offset += shown.len();
            assert!(marker.contains(&format!("first=1 offset={offset}")));
            assert!(long.is_char_boundary(offset));
            assert_eq!(page["truncated"], true);
            assert_eq!(page["next"], json!({"first":1,"offset":offset}));
        }
        assert_eq!(rebuilt, long);
        std::fs::write(&path, "replacement")?;
        assert!(matches!(
            workspace.read(
                "notes.txt",
                &ReadRange {
                    start: ReadPosition { first: 1, offset },
                    count: 1,
                    revision
                },
                &|| false
            ),
            Err(workspace::Error::ReadChanged)
        ));
        Ok(())
    }

    #[test]
    fn a_five_hundred_line_file_is_returned_in_one_read() -> Result<(), Box<dyn std::error::Error>>
    {
        let root = tempfile::tempdir()?;
        let source = (1..=500)
            .map(|number| format!("fn function_{number}() {{ /* body */ }}\n"))
            .collect::<Vec<_>>()
            .concat();
        std::fs::write(root.path().join("big.rs"), &source)?;
        let workspace = Workspace::open(root.path())?;
        let page = Kind::Read.perform(&workspace, &json!({"path": "big.rs"}), &|| false)?;
        assert_eq!(page["first"], 1);
        assert_eq!(page["last"], 500);
        assert_eq!(page["truncated"], false);
        assert!(page["next"].is_null());
        assert!(serde_json::to_vec(&page)?.len() <= OUTPUT_BYTES);
        Ok(())
    }

    #[test]
    fn regex_search_matches_alternatives_and_rejects_invalid_expressions(
    ) -> Result<(), Box<dyn std::error::Error>> {
        let root = tempfile::tempdir()?;
        std::fs::write(
            root.path().join("a.rs"),
            "fn alpha() {}\nlet beta_2 = 1;\nFN gamma() {}\n",
        )?;
        let workspace = Workspace::open(root.path())?;
        let found = |args: Value| -> Result<Vec<u64>, Box<dyn std::error::Error>> {
            let page = search_page(&workspace, &args)?;
            page["items"]
                .as_array()
                .ok_or("items")?
                .iter()
                .map(|item| item["line"].as_u64().ok_or("line".into()))
                .collect()
        };
        assert_eq!(
            found(json!({"path":"a.rs","query":r"fn \w+\(\)","regex":true}))?,
            [1]
        );
        assert_eq!(
            found(json!({"path":"a.rs","query":r"(?i)fn \w+\(\)","regex":true}))?,
            [1, 3]
        );
        assert_eq!(
            found(json!({"path":"a.rs","queries":[r"beta_\d","gamma"],"regex":true}))?,
            [2, 3]
        );
        assert!(found(json!({"path":"a.rs","query":r"fn \w+\(\)"}))?.is_empty());
        assert_eq!(
            Kind::Search
                .parse(&json!({"path":"a.rs","query":"(unclosed","regex":true}))
                .err(),
            Some("invalid_workspace_regex")
        );
        Ok(())
    }

    #[test]
    fn rejected_searches_explain_how_to_retry_without_echoing_input(
    ) -> Result<(), Box<dyn std::error::Error>> {
        let root = tempfile::tempdir()?;
        let workspace = Arc::new(Workspace::open(root.path())?);
        let search = Adapter {
            workspace: workspace.clone(),
            kind: Kind::Search,
        };
        for (key, value, correction) in [
            ("limit", json!(10), "Remove limit"),
            ("max_files", json!(3), "Remove max_files"),
            ("after", json!({"path":"private.go","line":0}), "next"),
            ("pattern", json!("{private,other}.go"), "separate"),
            ("query", json!("private\u{0}"), "control characters"),
        ] {
            let mut args = json!({"path":".","query":"private"});
            args[key] = value;
            let code = search
                .validate(&args)
                .err()
                .ok_or("accepted invalid search")?;
            let hint = search.validation_hint(&args, code).ok_or("missing hint")?;
            assert!(hint.contains(correction), "{hint}");
            assert!(!hint.contains("private"));
        }
        let many = json!({"path":".","queries":vec!["private"; 9]});
        let code = search
            .validate(&many)
            .err()
            .ok_or("accepted too many queries")?;
        assert!(search
            .validation_hint(&many, code)
            .is_some_and(|hint| hint.contains("1 to 8 strings")));
        let list = Adapter {
            workspace,
            kind: Kind::List,
        };
        let args = json!({"path":".","pattern":"00[78]*"});
        let code = list
            .validate(&args)
            .err()
            .ok_or("accepted character class")?;
        assert_eq!(code, "invalid_workspace_path_pattern");
        assert!(list
            .validation_hint(&args, code)
            .is_some_and(|hint| hint.contains("brackets")));
        Ok(())
    }

    #[test]
    fn search_pages_hold_one_hundred_hits_and_ten_context_lines(
    ) -> Result<(), Box<dyn std::error::Error>> {
        let root = tempfile::tempdir()?;
        std::fs::write(root.path().join("hits.txt"), "needle\n".repeat(250))?;
        let workspace = Workspace::open(root.path())?;
        let mut args = json!({"path":".","query":"needle"});
        let mut sizes = Vec::new();
        loop {
            let page = search_page(&workspace, &args)?;
            sizes.push(page["items"].as_array().ok_or("items")?.len());
            if page["next"].is_null() {
                break;
            }
            args["after"] = page["next"].clone();
        }
        assert_eq!(sizes, [100, 100, 50]);
        std::fs::write(
            root.path().join("ctx.txt"),
            (1..=30)
                .map(|n| format!("row {n}\n"))
                .collect::<Vec<_>>()
                .concat(),
        )?;
        let page = search_page(
            &workspace,
            &json!({"path":"ctx.txt","query":"row 15","context":10}),
        )?;
        assert_eq!(
            page["items"][0]["context"]
                .as_str()
                .ok_or("context")?
                .lines()
                .count(),
            21
        );
        assert_eq!(
            Kind::Search
                .parse(&json!({"path":".","query":"row","context":11}))
                .err(),
            Some("workspace_search_context_must_be_0_to_10")
        );
        Ok(())
    }

    #[test]
    fn oversized_listing_keeps_the_largest_prefix_without_encoding_every_suffix(
    ) -> Result<(), Box<dyn std::error::Error>> {
        struct Counted<'a>(&'a Cell<usize>, &'a str);
        impl Serialize for Counted<'_> {
            fn serialize<S: serde::Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
                self.0.set(self.0.get() + 1);
                serializer.serialize_str(self.1)
            }
        }

        let calls = Cell::new(0);
        let name = "å\"".repeat(75);
        let page = Page {
            items: (0..500).map(|_| Counted(&calls, &name)).collect(),
            truncated: false,
        };
        let mut result = fit(page).map_err(workspace::Error::code)?;
        assert_eq!(result["truncated"], true);
        assert!(fits(&result).map_err(workspace::Error::code)?);
        result["items"]
            .as_array_mut()
            .ok_or("items")?
            .push(json!(name));
        assert!(!fits(&result).map_err(workspace::Error::code)?);
        assert!(calls.get() < 2_000, "{} item encodings", calls.get());
        Ok(())
    }

    #[test]
    fn a_listing_holds_five_hundred_items() -> Result<(), Box<dyn std::error::Error>> {
        let root = tempfile::tempdir()?;
        for index in 0..520 {
            std::fs::write(root.path().join(format!("f{index:03}.txt")), "")?;
        }
        let workspace = Workspace::open(root.path())?;
        let page = Kind::List.perform(&workspace, &json!({"path":"."}), &|| false)?;
        assert_eq!(page["items"].as_array().ok_or("items")?.len(), 500);
        assert_eq!(page["truncated"], true);
        assert!(serde_json::to_vec(&page)?.len() <= OUTPUT_BYTES);
        Ok(())
    }
}
