//! Provider-neutral native tool calling.
//!
//! An adapter renders a [`Request`](super::Request) into a stable system prompt,
//! sorted native tool definitions and a conversation of native messages, then
//! parses the provider's native reply (text plus tool calls) back into
//! [`Content`](super::Content). Adapters only serialize these shapes for their
//! own wire format.

mod catalog;
mod code_intent;
mod controls;
mod history;
pub(super) mod legacy;
mod names;
pub(super) mod prompt;
mod schema;

pub(super) use catalog::Catalog;
pub(super) use history::conversation;

use serde_json::Value;

/// Keep plan updates and requests for prerequisites available during recovery.
/// The worker still reviews replies from providers that ignore tool choice.
pub(super) fn requires_action(request: &super::Request) -> bool {
    !request.turn_tools.is_empty()
        && !prompt::is_summary(request)
        && super::wire::work_state(request).is_some_and(|state| {
            state["host"]["workspace_mode"] == "work" && state["continuation"].is_object()
        })
}

/// A function the model may call, under a name valid on every provider.
#[derive(Clone, Debug, Eq, PartialEq)]
pub(super) struct NativeTool {
    /// Native name, matching `^[a-zA-Z0-9_-]{1,64}$`.
    pub(super) name: String,
    /// What the tool does and when to use it.
    pub(super) description: String,
    /// JSON schema of the arguments, always an object schema.
    pub(super) parameters: Value,
}

/// One tool call in a conversation or in a reply.
#[derive(Clone, Debug, Eq, PartialEq)]
pub(super) struct NativeCall {
    /// Identifier that pairs the call with its result.
    pub(super) id: String,
    /// Native tool name.
    pub(super) name: String,
    /// Arguments as a JSON text.
    pub(super) arguments: String,
}

/// One message of the rendered conversation.
#[derive(Clone, Debug, Eq, PartialEq)]
pub(super) enum NativeMessage {
    /// Text from the user or the host. Consecutive user messages are not merged here;
    /// a provider that requires alternating roles merges them when it serializes.
    User(String),
    /// An earlier assistant reply, or the tool calls it made.
    Assistant {
        /// Reply text, when the assistant wrote any.
        text: Option<String>,
        /// Calls whose results follow immediately.
        calls: Vec<NativeCall>,
        /// Original items from a compatible Responses call, when safely paired.
        response_items: Option<Vec<Value>>,
    },
    /// The saved result of one earlier call.
    ToolResult {
        /// Identifier of the call this answers.
        call_id: String,
        /// Result text.
        text: String,
    },
}

/// A rendered conversation, split where caching stops paying off.
#[derive(Clone, Debug, Default, Eq, PartialEq)]
pub(super) struct Conversation {
    /// Append-only messages. Two renderings of one session share a prefix.
    pub(super) stable: Vec<NativeMessage>,
    /// Per-turn text (work state, notes, memory) to send after the stable messages.
    pub(super) tail: Vec<String>,
}

/// The model's reply before it is mapped to the harness vocabulary.
#[derive(Clone, Debug, Default, Eq, PartialEq)]
pub(super) struct NativeReply {
    /// Text the model wrote.
    pub(super) text: String,
    /// Tool calls, in the order the model made them.
    pub(super) calls: Vec<NativeCall>,
}

#[cfg(test)]
mod tests;
