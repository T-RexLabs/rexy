use super::{rpc_error, store_error, Server, ACTOR};
use harness_runtime::{memory, model};
use harness_store::{MemoryItem, MemoryScope};
use rexy_protocol::{FactAction, RemoteError};
use serde_json::{json, Value};

impl Server {
    pub(super) fn desktop_facts(
        &mut self,
        session: &str,
        action: FactAction,
    ) -> Result<Value, RemoteError> {
        self.require_review_session(session)?;
        let policy = self
            .workspace
            .desktop_memory
            .ok_or_else(|| rpc_error(-32601, "Desktop memory unavailable"))?;
        let scope = MemoryScope {
            actor: ACTOR,
            workspace: &self.workspace.identity,
        };
        let mut more = false;
        let mut request = None;
        let items = match action {
            FactAction::List { query, offset } => {
                let mut page = self
                    .workspace
                    .memory
                    .search_page(scope, &query, 33, offset)
                    .map_err(|error| store_error(&error))?;
                more = page.len() > 32;
                page.truncate(32);
                page
            }
            FactAction::Preview { text } => {
                memory::preview(&self.workspace.memory, scope, &text, policy.retrieve)
                    .map_err(|error| store_error(&error))?
            }
            FactAction::Last => {
                // Inspect historical input, never a new lookup against today's facts.
                if let Some(turn) = self
                    .store
                    .latest_model_turn(session)
                    .map_err(|error| store_error(&error))?
                {
                    request = Some(turn.input_sequence);
                    let saved = self
                        .store
                        .event_payload(session, turn.input_sequence)
                        .map_err(|error| store_error(&error))?;
                    let input: model::Request = serde_json::from_slice(&saved)
                        .map_err(|_| rpc_error(-32603, "Invalid stored model request"))?;
                    input.memory
                } else {
                    Vec::new()
                }
            }
            FactAction::Add { key, text } => return self.change_fact(&key, None, Some(&text)),
            FactAction::Edit { previous, text } => {
                let current = reviewed(previous);
                return self.change_fact(&current.key, Some(&current), Some(&text));
            }
            FactAction::Forget { previous } => {
                let current = reviewed(previous);
                return self.change_fact(&current.key, Some(&current), None);
            }
        };
        Ok(
            json!({"items":items, "owner":scope.workspace, "more":more, "request":request,
                  "retrieve":policy.retrieve, "capture":policy.capture}),
        )
    }

    fn change_fact(
        &mut self,
        key: &str,
        previous: Option<&MemoryItem>,
        text: Option<&str>,
    ) -> Result<Value, RemoteError> {
        let scope = MemoryScope {
            actor: ACTOR,
            workspace: &self.workspace.identity,
        };
        let changed = self
            .workspace
            .memory
            .change_reviewed(scope, key, previous, text, crate::now_ms())
            .map_err(|error| store_error(&error))?;
        if !changed {
            return Err(rpc_error(
                -32006,
                "This fact changed or is unavailable. Refresh and review the current version.",
            ));
        }
        Ok(json!({"changed":true}))
    }
}

fn reviewed(item: rexy_protocol::MemoryItem) -> MemoryItem {
    MemoryItem {
        workspace: item.workspace,
        key: item.key,
        revision: item.revision,
        text: item.text,
        origin: item.origin,
        updated_at_ms: item.updated_at_ms,
    }
}
