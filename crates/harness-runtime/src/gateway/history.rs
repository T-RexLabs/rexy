use super::{escaped_prefix, Capability, Outcome, TurnContext, TurnTool};
use harness_store::ToolResultPage;
use serde::Deserialize;
use serde_json::{json, Value};

/// Read-only access to recorded tool results within the current session.
pub const SAVED_TOOL_RESULT: Capability<'static> = Capability {
    name: "session.tool_result",
    version: "1",
};

/// An adapter for retrieving saved tool output without calling its source.
pub struct SavedToolResult;

/// Bytes of saved output in one page, measured as escaped JSON so the result stays within the payload limit.
const PAGE_BYTES: u32 = 16 * 1024;

#[derive(Deserialize)]
#[serde(untagged)]
enum Input {
    BySequence(Sequenced),
    ByArguments(ToolQuery),
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Sequenced {
    sequence: i64,
    #[serde(default)]
    offset: u32,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct ToolQuery {
    tool: String,
    arguments: Value,
    #[serde(default)]
    offset: u32,
}

fn parse(arguments: &Value) -> Result<Input, &'static str> {
    let input =
        serde_json::from_value(arguments.clone()).map_err(|_| "invalid_result_reference")?;
    match &input {
        Input::BySequence(Sequenced { sequence, .. }) if *sequence > 0 => Ok(input),
        Input::ByArguments(ToolQuery { tool, .. }) if !tool.is_empty() => Ok(input),
        _ => Err("invalid_result_reference"),
    }
}

impl TurnTool for SavedToolResult {
    fn capability(&self) -> Capability<'_> {
        SAVED_TOOL_RESULT
    }

    fn description(&self) -> &'static str {
        "Read saved output from this session by result sequence or exact tool name and original arguments. This reads history without running the tool again. Each page holds up to 16 KiB; continue by sequence and next_offset. Use the live tool when current state matters."
    }

    fn argument_schema(&self) -> Value {
        json!({
            "type":"object","additionalProperties":false,
            "oneOf":[{"required":["sequence"]},{"required":["tool","arguments"]}],
            "properties":{
                "sequence":{"type":"integer","minimum":1},
                "tool":{"type":"string","minLength":1},
                "arguments":{},
                "offset":{"type":"integer","minimum":0,"default":0}
            }
        })
    }

    fn validate(&self, arguments: &Value) -> Result<(), &'static str> {
        parse(arguments).map(|_| ())
    }

    fn execute(&mut self, context: &TurnContext<'_>, arguments: &Value) -> Outcome {
        match read(context, arguments) {
            Ok(value) => Outcome::Succeeded(value),
            Err(code) => Outcome::Failed(code),
        }
    }

    fn reconcile(&mut self, _context: &TurnContext<'_>) -> Option<Outcome> {
        Some(Outcome::Failed("saved_tool_result_interrupted"))
    }
}

fn read(context: &TurnContext<'_>, arguments: &Value) -> Result<Value, &'static str> {
    let (sequence, offset) = match parse(arguments)? {
        Input::BySequence(Sequenced { sequence, offset }) => (sequence, offset),
        Input::ByArguments(ToolQuery {
            tool,
            arguments,
            offset,
        }) => {
            let arguments =
                serde_json::to_vec(&arguments).map_err(|_| "invalid_result_reference")?;
            let sequence = context
                .store
                .find_tool_result(context.session, SAVED_TOOL_RESULT.name, &tool, &arguments)
                .map_err(|_| "saved_tool_history_unavailable")?
                .ok_or("saved_tool_result_unavailable")?;
            (sequence, offset)
        }
    };
    let page = context
        .store
        .tool_result_page(
            context.session,
            SAVED_TOOL_RESULT.name,
            sequence,
            offset,
            PAGE_BYTES,
        )
        .map_err(|_| "saved_tool_history_unavailable")?
        .ok_or("saved_tool_result_unavailable")?;
    render(sequence, offset, &page)
}

/// Turns one stored slice into a page whose offsets are resumable.
fn render(sequence: i64, offset: u32, page: &ToolResultPage) -> Result<Value, &'static str> {
    if offset > page.size {
        return Err("invalid_result_offset");
    }
    // A page can end inside a UTF-8 character. Only publish resumable offsets.
    let text = match std::str::from_utf8(&page.bytes) {
        Ok(text) => text,
        Err(error) if error.error_len().is_none() => {
            std::str::from_utf8(&page.bytes[..error.valid_up_to()])
                .map_err(|_| "invalid_result_offset")?
        }
        Err(_) => return Err("invalid_result_offset"),
    };
    let text = &text[..escaped_prefix(text, PAGE_BYTES as usize)];
    let end = offset + u32::try_from(text.len()).map_err(|_| "invalid_result_offset")?;
    if end == offset && offset < page.size {
        return Err("invalid_result_offset");
    }
    let next_offset = (end < page.size).then_some(end);
    Ok(json!({
        "sequence":sequence,"tool":page.tool,"state":page.state,"text":text,
        "offset":offset,"next_offset":next_offset,"historical":true
    }))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn slice(saved: &str, offset: u32, limit: u32) -> ToolResultPage {
        let start = offset as usize;
        let end = saved.len().min(start + limit as usize);
        ToolResultPage {
            tool: "workspace.read".into(),
            state: "succeeded".into(),
            size: u32::try_from(saved.len()).unwrap_or(u32::MAX),
            bytes: saved.as_bytes()[start..end].to_vec(),
        }
    }

    #[test]
    fn a_saved_result_pages_in_sixteen_kibibytes_without_losing_a_byte() -> Result<(), &'static str>
    {
        let saved = format!("{{\"text\":\"{}\"}}", "é\"".repeat(15_000));
        let mut recovered = String::new();
        let mut offset = 0;
        let mut pages = 0;
        loop {
            let value = render(7, offset, &slice(&saved, offset, PAGE_BYTES))?;
            let text = value["text"].as_str().ok_or("missing text")?;
            assert!(text.len() <= PAGE_BYTES as usize);
            recovered.push_str(text);
            pages += 1;
            let Some(next) = value["next_offset"].as_u64() else {
                break;
            };
            offset = u32::try_from(next).map_err(|_| "offset")?;
        }
        assert_eq!(recovered, saved);
        assert_eq!(pages, 4);
        Ok(())
    }
}
