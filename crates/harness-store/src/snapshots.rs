//! Store unchanged parts of large model inputs and checkpoints once. Boundaries
//! affect reuse only. Concatenation always reproduces the original wire bytes.

use crate::Error;
use rusqlite::{params, OptionalExtension, Transaction};
use sha2::{Digest, Sha256};

pub(super) const MIN_SNAPSHOT: usize = 16 * 1024;
const MIN_GROUP: usize = 4096;

/// Split on serialized message boundaries so a change to the work state or
/// a cleared result does not shift every later chunk. Put the tools in their
/// own chunk because the definitions can outlive the entire message history.
pub(super) fn parts(bytes: &[u8]) -> Option<Vec<&[u8]>> {
    if bytes.len() < MIN_SNAPSHOT {
        return None;
    }
    let text = std::str::from_utf8(bytes).ok()?;
    let (history, _) = text.split_once("],\"tools\":").unwrap_or((text, ""));
    let mut parts = Vec::new();
    let mut start = 0;
    for (offset, _) in history.match_indices("{\"sequence\":") {
        if start == 0 || offset - start >= MIN_GROUP {
            if offset > start {
                parts.push(&bytes[start..offset]);
            }
            start = offset;
        }
    }
    if history.len() > start {
        parts.push(&bytes[start..history.len()]);
    }
    if history.len() < bytes.len() {
        parts.push(&bytes[history.len()..]);
    }
    (parts.len() > 1).then_some(parts)
}

/// Chunk IDs and their referencing record are committed in the event transaction.
pub(super) fn manifest(transaction: &Transaction<'_>, parts: &[&[u8]]) -> Result<Vec<u8>, Error> {
    let mut lookup = transaction
        .prepare_cached("SELECT id, bytes = ?2 FROM snapshot_chunks WHERE digest = ?1")?;
    let mut insert = transaction
        .prepare_cached("INSERT INTO snapshot_chunks (digest,bytes) VALUES (?1,?2) RETURNING id")?;
    let mut ids = Vec::with_capacity(parts.len());
    for part in parts {
        let hash = Sha256::digest(part);
        let args = params![&hash[..], part];
        let existing: Option<(i64, bool)> = lookup
            .query_row(args, |row| Ok((row.get(0)?, row.get(1)?)))
            .optional()?;
        let id = match existing {
            Some((id, true)) => id,
            Some((_, false)) => return Err(Error::InvalidInput("snapshot chunk digest")),
            None => insert.query_row(args, |row| row.get(0))?,
        };
        ids.push(id);
    }
    serde_json::to_vec(&ids).map_err(|_| Error::InvalidInput("snapshot manifest"))
}
