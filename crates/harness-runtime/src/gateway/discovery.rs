use super::{Capability, Exposure, Outcome, ToolSummary, TurnContext, TurnTool};
use harness_store::Store;
use serde::Deserialize;
use serde_json::{json, Value};
use std::collections::{BTreeMap, HashSet};

/// Finds deferred tools by keyword and loads them for the applicable discovery scope.
pub const TOOL_SEARCH: Capability<'static> = Capability {
    name: "tool_search",
    version: "1",
};

/// Most extension tools a session keeps loaded at once.
pub const MAX_LOADED_TOOLS: usize = 24;

const DEFAULT_LIMIT: usize = 5;
const MAX_LIMIT: usize = 10;
const MAX_QUERY_CHARS: usize = 256;
const MAX_DESCRIPTION_CHARS: usize = 800;
const MAX_SCHEMA_BYTES: usize = 6 * 1024;
const NAME_WEIGHT: usize = 3;
const BM25_K1: f64 = 1.2;
const BM25_B: f64 = 0.75;

/// Bounded metadata queries against a program's own permitted tools.
#[derive(Deserialize)]
#[serde(rename_all = "snake_case", deny_unknown_fields)]
pub enum ProgramQuery {
    /// Resolve a canonical name and its input schema.
    Describe(String),
    /// Rank permitted tools by keyword.
    Search(String),
    /// Page through a dotted namespace, starting at a zero-based offset.
    List {
        /// Namespace prefix, or empty for all eligible tools.
        namespace: String,
        /// First match to return.
        offset: usize,
    },
}

pub(crate) fn program_catalog(
    tools: &[ToolSummary],
    query: ProgramQuery,
) -> Result<Value, &'static str> {
    let invalid = "invalid_program_query";
    let (matches, offset) = match query {
        ProgramQuery::Describe(name) => {
            if name.is_empty() || name.len() > MAX_QUERY_CHARS {
                return Err(invalid);
            }
            return Ok(tools
                .iter()
                .find(|t| t.name == name)
                .map_or(Value::Null, |tool| {
                    json!({"name":tool.name, "version":tool.version,
                    "description":clip(&tool.description, MAX_DESCRIPTION_CHARS),
                    "arguments":tool.arguments})
                }));
        }
        ProgramQuery::Search(query) => {
            if query.trim().is_empty() || query.len() > MAX_QUERY_CHARS {
                return Err(invalid);
            }
            (rank(tools, &query, tools.len()), 0)
        }
        ProgramQuery::List { namespace, offset } => {
            if namespace.len() > MAX_QUERY_CHARS {
                return Err(invalid);
            }
            let prefix = format!("{namespace}.");
            (
                tools
                    .iter()
                    .filter(|tool| namespace.is_empty() || tool.name.starts_with(&prefix))
                    .collect(),
                offset,
            )
        }
    };
    let page: Vec<_> = matches
        .iter()
        .skip(offset)
        .take(MAX_LIMIT)
        .map(|tool| {
            json!({"name":tool.name, "version":tool.version,
            "description":clip(&tool.description, MAX_DESCRIPTION_CHARS)})
        })
        .collect();
    Ok(json!({"tools":page, "total":matches.len()}))
}

/// An adapter that searches extension tool names and descriptions.
///
/// A found tool is recorded as loaded in this call's saved result. The worker reads
/// those results to offer the tool from the next request on, so a restart keeps it.
pub struct ToolSearch;

/// A tool a search loaded.
#[derive(Clone, Debug, Deserialize, Eq, PartialEq, serde::Serialize)]
pub struct LoadedTool {
    /// Registered tool name.
    pub name: String,
    /// Pinned adapter version.
    pub version: String,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Input {
    query: String,
    limit: Option<usize>,
}

fn parse(arguments: &Value) -> Result<Input, &'static str> {
    let input: Input =
        serde_json::from_value(arguments.clone()).map_err(|_| "invalid_tool_search")?;
    let words = input.query.trim().chars().count();
    let limit_valid = input
        .limit
        .is_none_or(|limit| (1..=MAX_LIMIT).contains(&limit));
    if words == 0 || words > MAX_QUERY_CHARS || !limit_valid {
        return Err("invalid_tool_search");
    }
    Ok(input)
}

impl TurnTool for ToolSearch {
    fn capability(&self) -> Capability<'_> {
        TOOL_SEARCH
    }

    fn exposure(&self, _store: &Store, _session: &str) -> Exposure {
        Exposure::Discovery
    }

    fn description(&self) -> &'static str {
        "Search the extension tools (MCP servers and plugins) that are not loaded yet. Pass keywords in query and an optional limit (default 5). The result lists each match with its description and argument schema, and loads it: from your next step the tool is offered like any other. A tool you have not loaded cannot be called."
    }

    fn argument_schema(&self) -> Value {
        json!({
            "type":"object","additionalProperties":false,"required":["query"],
            "properties":{
                "query":{"type":"string","minLength":1,"maxLength":MAX_QUERY_CHARS,
                    "description":"Keywords that describe the tool you need."},
                "limit":{"type":"integer","minimum":1,"maximum":MAX_LIMIT,"default":DEFAULT_LIMIT}
            }
        })
    }

    fn validate(&self, arguments: &Value) -> Result<(), &'static str> {
        parse(arguments).map(|_| ())
    }

    fn execute(&mut self, context: &TurnContext<'_>, arguments: &Value) -> Outcome {
        let Ok(input) = parse(arguments) else {
            return Outcome::Failed("invalid_tool_search");
        };
        let Ok(loaded) = loaded_for(context.store(), context.session, context.discovery_source)
        else {
            return Outcome::Failed("tool_search_unavailable");
        };
        let limit = input.limit.unwrap_or(DEFAULT_LIMIT);
        let found = rank(context.extension_tools(), &input.query, limit);
        let mut result = report(&found, &loaded, context.extension_tools().len());
        if let Some(source) = context.discovery_source {
            result["route_source"] = json!(source);
            result["searchable_tools"] = json!(context.extension_tools().len());
            if let Some(fields) = result.as_object_mut() {
                fields.remove("extension_tools");
            }
        }
        Outcome::Succeeded(result)
    }

    fn reconcile(&mut self, _context: &TurnContext<'_>) -> Option<Outcome> {
        Some(Outcome::Failed("tool_search_interrupted"))
    }
}

/// Lists the tools earlier session-scoped searches loaded, in load order.
///
/// # Errors
///
/// Returns an error if the saved results cannot be read.
pub fn loaded_tools(store: &Store, session: &str) -> Result<Vec<LoadedTool>, harness_store::Error> {
    loaded_for(store, session, None)
}

/// Reads only tools loaded for this classified request, in load order.
/// # Errors
/// Returns a database error if the saved results cannot be read.
pub fn loaded_tools_for_route(
    store: &Store,
    session: &str,
    source: i64,
) -> Result<Vec<LoadedTool>, harness_store::Error> {
    loaded_for(store, session, Some(source))
}

fn loaded_for(
    store: &Store,
    session: &str,
    source: Option<i64>,
) -> Result<Vec<LoadedTool>, harness_store::Error> {
    let mut seen = HashSet::new();
    let mut loaded = Vec::new();
    for output in
        store.succeeded_tool_outputs_since(session, TOOL_SEARCH.name, source.unwrap_or_default())?
    {
        let Ok(result) = serde_json::from_slice::<SavedSearch>(&output) else {
            continue;
        };
        if result.route_source != source {
            continue;
        }
        for tool in result.loaded {
            if seen.insert(tool.name.clone()) {
                loaded.push(tool);
            }
        }
    }
    Ok(loaded)
}

#[derive(Deserialize)]
struct SavedSearch {
    #[serde(default)]
    route_source: Option<i64>,
    #[serde(default)]
    loaded: Vec<LoadedTool>,
}

fn report(found: &[&ToolSummary], loaded: &[LoadedTool], total: usize) -> Value {
    let already: HashSet<&str> = loaded.iter().map(|tool| tool.name.as_str()).collect();
    let room = MAX_LOADED_TOOLS.saturating_sub(loaded.len());
    let mut newly = Vec::new();
    let mut matches = Vec::new();
    for tool in found {
        let is_loaded = already.contains(tool.name.as_str());
        let loads_now = !is_loaded && newly.len() < room;
        if loads_now {
            newly.push(LoadedTool {
                name: tool.name.clone(),
                version: tool.version.clone(),
            });
        }
        matches.push(json!({
            "name": tool.name,
            "description": clip(&tool.description, MAX_DESCRIPTION_CHARS),
            "arguments": bounded_schema(&tool.arguments),
            "loaded": is_loaded || loads_now,
        }));
    }
    let skipped = found.len() - matches.iter().filter(|item| item["loaded"] == true).count();
    json!({
        "matches": matches,
        "loaded": newly,
        "extension_tools": total,
        "note": if skipped > 0 {
            format!("The limit of {MAX_LOADED_TOOLS} loaded tools was reached, so {skipped} match(es) stay unloaded.")
        } else if found.is_empty() {
            "No tool matched. Try different keywords.".to_owned()
        } else {
            "Loaded tools are offered from your next step.".to_owned()
        },
    })
}

fn bounded_schema(schema: &Value) -> Value {
    if schema.to_string().len() <= MAX_SCHEMA_BYTES {
        schema.clone()
    } else {
        json!({"type":"object","note":"The schema is large; the loaded tool carries the full schema."})
    }
}

fn clip(text: &str, chars: usize) -> String {
    text.chars().take(chars).collect()
}

/// Orders tools by BM25 relevance to the query and keeps the best `limit`.
///
/// An exact canonical name wins; otherwise a tool's name counts more than its
/// description. Tools with no matching word are
/// not returned.
fn rank<'a>(tools: &'a [ToolSummary], query: &str, limit: usize) -> Vec<&'a ToolSummary> {
    let words = unique_words(query);
    let documents: Vec<Document> = tools.iter().map(Document::of).collect();
    let average = real(documents.iter().map(|doc| doc.length).sum()) / real(documents.len().max(1));
    let mut scored: Vec<(f64, usize)> = documents
        .iter()
        .enumerate()
        .filter_map(|(index, document)| {
            let score: f64 = words
                .iter()
                .map(|word| {
                    let containing = documents
                        .iter()
                        .filter(|other| other.counts.contains_key(word))
                        .count();
                    document.score(word, containing, documents.len(), average)
                })
                .sum();
            (score > 0.0).then_some((score, index))
        })
        .collect();
    let exact = |index: usize| tools[index].name.eq_ignore_ascii_case(query.trim());
    scored.sort_by(|left, right| {
        exact(right.1)
            .cmp(&exact(left.1))
            .then(right.0.total_cmp(&left.0))
            .then(left.1.cmp(&right.1))
    });
    scored
        .into_iter()
        .take(limit)
        .map(|(_, index)| &tools[index])
        .collect()
}

/// Converts a small count for scoring. Counts here stay far below `u32::MAX`.
fn real(count: usize) -> f64 {
    f64::from(u32::try_from(count).unwrap_or(u32::MAX))
}

/// The words of one tool, counted.
struct Document {
    counts: BTreeMap<String, usize>,
    length: usize,
}

impl Document {
    fn of(tool: &ToolSummary) -> Self {
        let mut counts = BTreeMap::new();
        let mut length = 0;
        let name_words = words(&tool.name);
        let text_words = words(&tool.description)
            .into_iter()
            .chain(property_names(&tool.arguments).flat_map(|name| words(&name)));
        for (word, weight) in name_words
            .into_iter()
            .map(|word| (word, NAME_WEIGHT))
            .chain(text_words.map(|word| (word, 1)))
        {
            *counts.entry(word).or_insert(0) += weight;
            length += weight;
        }
        Self { counts, length }
    }

    fn score(&self, word: &str, containing: usize, total: usize, average: f64) -> f64 {
        let Some(count) = self.counts.get(word) else {
            return 0.0;
        };
        let frequency = real(*count);
        let rarity = ((real(total - containing) + 0.5) / (real(containing) + 0.5) + 1.0).ln();
        let norm = 1.0 - BM25_B + BM25_B * real(self.length) / average.max(1.0);
        rarity * frequency * (BM25_K1 + 1.0) / (frequency + BM25_K1 * norm)
    }
}

fn property_names(schema: &Value) -> impl Iterator<Item = String> + '_ {
    schema["properties"]
        .as_object()
        .into_iter()
        .flat_map(|properties| properties.keys().cloned())
}

fn words(text: &str) -> Vec<String> {
    text.split(|ch: char| !ch.is_alphanumeric())
        .filter(|word| !word.is_empty())
        .map(str::to_lowercase)
        .collect()
}

fn unique_words(text: &str) -> Vec<String> {
    let mut seen = HashSet::new();
    words(text)
        .into_iter()
        .filter(|word| seen.insert(word.clone()))
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn tool(name: &str, description: &str) -> ToolSummary {
        ToolSummary {
            name: name.to_owned(),
            version: "1".to_owned(),
            description: description.to_owned(),
            arguments: json!({"type":"object","properties":{"keyword":{"type":"string"}}}),
        }
    }

    #[test]
    fn a_keyword_in_the_name_or_description_finds_the_tool() {
        let tools = [
            tool(
                "mcp.docs.lookup.aaaaaaaaaaaa",
                "Look up a document by title",
            ),
            tool("mcp.mail.send.bbbbbbbbbbbb", "Send an email message"),
            tool(
                "mcp.calendar.agenda.cccccccccccc",
                "List meetings for a day",
            ),
        ];
        let by_description = rank(&tools, "email", 5);
        assert_eq!(by_description.len(), 1);
        assert_eq!(by_description[0].name, "mcp.mail.send.bbbbbbbbbbbb");
        let by_name = rank(&tools, "calendar meetings", 5);
        assert_eq!(by_name[0].name, "mcp.calendar.agenda.cccccccccccc");
        assert!(rank(&tools, "zebra", 5).is_empty());
    }

    #[test]
    fn the_limit_caps_the_matches_and_the_best_match_comes_first() {
        let tools: Vec<ToolSummary> = (0..8)
            .map(|index| tool(&format!("mcp.x.t{index}.dddddddddddd"), "weather report"))
            .chain([tool("mcp.x.weather.eeeeeeeeeeee", "weather")])
            .collect();
        let found = rank(&tools, "weather", 3);
        assert_eq!(found.len(), 3);
        assert_eq!(found[0].name, "mcp.x.weather.eeeeeeeeeeee");
    }

    #[test]
    fn the_loaded_tool_limit_stops_further_loads_and_says_so() {
        let tools = [tool("mcp.a.one.ffffffffffff", "one")];
        let full: Vec<LoadedTool> = (0..MAX_LOADED_TOOLS)
            .map(|index| LoadedTool {
                name: format!("t{index}"),
                version: "1".to_owned(),
            })
            .collect();
        let found: Vec<&ToolSummary> = tools.iter().collect();
        let result = report(&found, &full, 30);
        assert_eq!(result["loaded"], json!([]));
        assert_eq!(result["matches"][0]["loaded"], false);
    }
}
