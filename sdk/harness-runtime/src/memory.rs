//! Workspace-scoped context retrieval for workers and other embedding hosts.

use crate::model::{Message, Request};
use harness_store::{Error, MemoryScope, MemoryStore};
use sha2::{Digest, Sha256};
use std::collections::BTreeSet;

/// The memory policy selected by the embedding host for this workspace.
pub struct MemoryContext<'a> {
    /// Authorized memory database, owned by the host.
    pub store: &'a mut MemoryStore,
    /// Stable workspace identity selected by the host.
    pub workspace: &'a str,
    /// Maximum number of retrieved items to include, or zero to disable retrieval.
    pub retrieve: u32,
    /// Save user messages beginning with `Remember:` into this workspace's memory.
    pub capture: bool,
}

impl MemoryContext<'_> {
    pub(crate) fn apply(
        &mut self,
        actor: &str,
        source: i64,
        request: &mut Request,
        now_ms: i64,
    ) -> Result<bool, Error> {
        let scope = MemoryScope {
            actor,
            workspace: self.workspace,
        };
        let Some(message) = request
            .messages
            .iter()
            .find(|message| message.kind == "message" && message.sequence == source)
        else {
            return Ok(false);
        };
        let saved = self.capture && capture(self.store, scope, &request.session, message, now_ms)?;
        let limit = self.retrieve.min(8);
        if limit == 0 {
            return Ok(saved);
        }
        let mut seen = BTreeSet::new();
        for token in message
            .text
            .split(|character: char| !character.is_alphanumeric())
            .filter(|token| token.len() >= 3)
            .map(str::to_lowercase)
            .filter(|token| seen.insert(token.clone()))
            .take(8)
        {
            for item in self.store.search(scope, &token, limit)? {
                if !request
                    .memory
                    .iter()
                    .any(|prior| prior.workspace == item.workspace && prior.key == item.key)
                {
                    request.memory.push(item);
                    if request.memory.len() == limit as usize {
                        return Ok(saved);
                    }
                }
            }
        }
        Ok(saved)
    }
}

fn capture(
    store: &mut MemoryStore,
    scope: MemoryScope<'_>,
    session: &str,
    message: &Message,
    now_ms: i64,
) -> Result<bool, Error> {
    let Some(text) = message
        .text
        .strip_prefix("Remember:")
        .map(str::trim)
        .filter(|text| !text.is_empty())
    else {
        return Ok(false);
    };
    if message.truncated {
        return Ok(false);
    }
    let mut hash = Sha256::new();
    hash.update(session.as_bytes());
    hash.update([0]);
    hash.update(message.sequence.to_be_bytes());
    let origin = format!("message-{:x}", hash.finalize());
    store.save(scope, &origin, text, &origin, now_ms)?;
    Ok(true)
}
