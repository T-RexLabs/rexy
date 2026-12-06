//! Reversible-by-table mapping from harness tool names to provider-safe names.

use sha2::{Digest, Sha256};
use std::collections::{BTreeMap, HashSet};

const MAX_NAME: usize = 64;
const HASH_CHARS: usize = 8;

/// Replaces every character a provider rejects in a function name.
pub(super) fn sanitize(name: &str) -> String {
    name.chars()
        .map(|ch| {
            if ch.is_ascii_alphanumeric() || ch == '_' || ch == '-' {
                ch
            } else {
                '_'
            }
        })
        .collect()
}

/// Returns the first `chars` hexadecimal characters of the SHA-256 of `text`.
pub(super) fn digest(text: &str, chars: usize) -> String {
    let hash = Sha256::digest(text.as_bytes());
    let mut hex = format!("{hash:x}");
    hex.truncate(chars);
    hex
}

/// Gives each key a distinct native name that avoids the reserved names.
///
/// A key keeps its sanitized form unless that form is empty, too long or
/// already taken. Then it gets a shortened prefix and a hash of the key, so the
/// name stays deterministic for the same key set.
pub(super) fn assign(keys: &[String], reserved: &[&str]) -> BTreeMap<String, String> {
    let mut taken: HashSet<String> = reserved.iter().map(|name| (*name).to_owned()).collect();
    let mut sorted: Vec<&String> = keys.iter().collect();
    sorted.sort();
    sorted.dedup();
    let mut names = BTreeMap::new();
    for key in sorted {
        let plain = sanitize(key);
        let name = if !plain.is_empty() && plain.len() <= MAX_NAME && !taken.contains(&plain) {
            plain
        } else {
            hashed(key, &plain, &taken)
        };
        taken.insert(name.clone());
        names.insert(key.clone(), name);
    }
    names
}

fn hashed(key: &str, plain: &str, taken: &HashSet<String>) -> String {
    let keep = MAX_NAME - HASH_CHARS - 1;
    let prefix = &plain[..plain.len().min(keep)];
    let mut salt = 0_u32;
    loop {
        let source = if salt == 0 {
            key.to_owned()
        } else {
            format!("{key}\0{salt}")
        };
        let candidate = format!("{prefix}_{}", digest(&source, HASH_CHARS));
        if !taken.contains(&candidate) {
            return candidate;
        }
        salt += 1;
    }
}

/// Derives a call identifier from a durable action ID.
///
/// Identifiers that already fit stay readable; others become a fixed-length
/// hash. Both forms are deterministic, so an unchanged history renders the same.
pub(super) fn call_id(action_id: &str) -> String {
    let plain = sanitize(action_id);
    if !plain.is_empty() && plain.len() <= 40 && plain == action_id {
        plain
    } else {
        format!("call_{}", digest(action_id, 24))
    }
}
