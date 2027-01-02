//! Persistent context shared only by sessions with an authorized memory scope.

use crate::Error;
use rusqlite::{params, Connection, OptionalExtension, TransactionBehavior};
use serde::{Deserialize, Serialize};
use std::{path::Path, time::Duration};

const MAX_KEY: usize = 128;
const MAX_SCOPE: usize = 256;
const MAX_TEXT: usize = 4096;
const MAX_RESULTS: u32 = 64;

/// The actor and workspace authorized by an embedding host.
#[derive(Clone, Copy)]
pub struct MemoryScope<'a> {
    /// Authenticated owner of the memory.
    pub actor: &'a str,
    /// Stable workspace identity selected by the host.
    pub workspace: &'a str,
}

/// A current memory item with immutable identity and an incrementing revision.
#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
pub struct MemoryItem {
    /// Workspace that owns the item, including when the reader has a grant.
    pub workspace: String,
    /// Key assigned by the host or the user.
    pub key: String,
    /// Current revision of the item's text and provenance.
    pub revision: i64,
    /// Context a worker may retrieve.
    pub text: String,
    /// Source description supplied by the host.
    pub origin: String,
    /// Time of the most recent change in Unix milliseconds.
    pub updated_at_ms: i64,
}

/// A host-owned `SQLite` database for scoped memory and sharing grants.
///
/// Open a separate connection in each process that uses it. Keep the file under
/// the same access rules as session state. The host authenticates each scope.
pub struct MemoryStore {
    connection: Connection,
}

impl MemoryStore {
    /// Opens a memory database and applies its schema if empty.
    /// # Errors
    /// Returns an error for unavailable storage or an unsupported schema.
    pub fn open(path: &Path) -> Result<Self, Error> {
        let mut connection = Connection::open(path)?;
        connection.busy_timeout(Duration::from_secs(5))?;
        connection.pragma_update(None, "foreign_keys", true)?;
        let transaction = connection.transaction_with_behavior(TransactionBehavior::Immediate)?;
        let version: i64 =
            transaction.pragma_query_value(None, "user_version", |row| row.get(0))?;
        match version {
            0 => transaction.execute_batch(include_str!("../memory/001_memory.sql"))?,
            1 => {}
            version => return Err(Error::SchemaVersion(version)),
        }
        transaction.commit()?;
        Ok(Self { connection })
    }

    /// Creates or updates an item owned by the authorized scope.
    /// Identical writes reuse the existing revision.
    /// # Errors
    /// Rejects invalid fields or storage errors.
    pub fn save(
        &mut self,
        scope: MemoryScope<'_>,
        key: &str,
        text: &str,
        origin: &str,
        now_ms: i64,
    ) -> Result<MemoryItem, Error> {
        validate_scope(scope)?;
        validate(key, MAX_KEY, "memory key")?;
        validate(text, MAX_TEXT, "memory text")?;
        validate(origin, MAX_SCOPE, "memory origin")?;
        let transaction = self
            .connection
            .transaction_with_behavior(TransactionBehavior::Immediate)?;
        write(&transaction, scope, key, text, origin, now_ms)?;
        let item = transaction.query_row(
            "SELECT workspace, key, revision, text, origin, updated_at_ms FROM memory
             WHERE actor = ?1 AND workspace = ?2 AND key = ?3",
            params![scope.actor, scope.workspace, key],
            memory_item,
        )?;
        transaction.commit()?;
        Ok(item)
    }

    /// Apply a reviewed user change only if the owned row still matches the preview.
    /// No previous item means create only. No replacement means forget.
    /// # Errors
    /// Rejects invalid fields or storage failures. A stale preview returns false.
    pub fn change_reviewed(
        &mut self,
        scope: MemoryScope<'_>,
        key: &str,
        previous: Option<&MemoryItem>,
        replacement: Option<&str>,
        now_ms: i64,
    ) -> Result<bool, Error> {
        validate_scope(scope)?;
        validate(key, MAX_KEY, "memory key")?;
        if let Some(text) = replacement {
            validate(text, MAX_TEXT, "memory text")?;
        } else if previous.is_none() {
            return Err(Error::InvalidInput("memory change"));
        }

        // Hold the writer reservation across comparison and change. A forgotten
        // and recreated key may have the same revision as an earlier preview.
        let transaction = self
            .connection
            .transaction_with_behavior(TransactionBehavior::Immediate)?;
        let current = transaction
            .query_row(
                "SELECT workspace, key, revision, text, origin, updated_at_ms FROM memory
             WHERE actor = ?1 AND workspace = ?2 AND key = ?3",
                params![scope.actor, scope.workspace, key],
                memory_item,
            )
            .optional()?;
        if current.as_ref() != previous {
            return Ok(false);
        }
        if let Some(text) = replacement {
            write(&transaction, scope, key, text, "user", now_ms)?;
        } else {
            transaction.execute(
                "DELETE FROM memory WHERE actor = ?1 AND workspace = ?2 AND key = ?3",
                params![scope.actor, scope.workspace, key],
            )?;
        }
        transaction.commit()?;
        Ok(true)
    }

    /// Searches the authorized workspace and items explicitly shared with it.
    /// An empty query lists recent items. Terms are matched as text.
    /// # Errors
    /// Rejects an invalid scope, limit, or query.
    pub fn search(
        &self,
        scope: MemoryScope<'_>,
        query: &str,
        limit: u32,
    ) -> Result<Vec<MemoryItem>, Error> {
        self.search_page(scope, query, limit, 0)
    }

    /// Return a bounded page in the same order as search.
    /// # Errors
    /// Rejects invalid scopes, limits, queries or storage failures.
    pub fn search_page(
        &self,
        scope: MemoryScope<'_>,
        query: &str,
        limit: u32,
        offset: u32,
    ) -> Result<Vec<MemoryItem>, Error> {
        validate_scope(scope)?;
        if limit == 0 || limit > MAX_RESULTS || query.len() > MAX_TEXT || query.contains('\0') {
            return Err(Error::InvalidInput("memory search"));
        }
        let mut statement = self.connection.prepare_cached(
            "SELECT m.workspace, m.key, m.revision, m.text, m.origin, m.updated_at_ms FROM memory m
             WHERE m.actor = ?1 AND (m.workspace = ?2 OR EXISTS (
                SELECT 1 FROM memory_grants g WHERE g.actor = m.actor AND g.workspace = m.workspace
                  AND g.key = m.key AND g.recipient = ?2
             )) AND (?3 = '' OR instr(lower(m.key), lower(?3)) > 0 OR instr(lower(m.text), lower(?3)) > 0)
             ORDER BY m.updated_at_ms DESC, m.workspace, m.key LIMIT ?4 OFFSET ?5",
        )?;
        let rows = statement.query_map(
            params![scope.actor, scope.workspace, query, limit, offset],
            memory_item,
        )?;
        rows.collect::<Result<_, _>>().map_err(Error::from)
    }

    /// Deletes an owned item and its grants.
    /// # Errors
    /// Rejects an invalid scope or storage failure.
    pub fn forget(&mut self, scope: MemoryScope<'_>, key: &str) -> Result<bool, Error> {
        validate_scope(scope)?;
        validate(key, MAX_KEY, "memory key")?;
        Ok(self.connection.execute(
            "DELETE FROM memory WHERE actor = ?1 AND workspace = ?2 AND key = ?3",
            params![scope.actor, scope.workspace, key],
        )? == 1)
    }

    /// Grants another workspace of the same actor read access to one owned item.
    /// # Errors
    /// Rejects invalid identities and storage errors.
    pub fn share(
        &mut self,
        scope: MemoryScope<'_>,
        key: &str,
        recipient: &str,
    ) -> Result<bool, Error> {
        validate_share(scope, key, recipient)?;
        Ok(self.connection.execute(
            "INSERT INTO memory_grants (actor, workspace, key, recipient)
             SELECT actor, workspace, key, ?4 FROM memory WHERE actor = ?1 AND workspace = ?2 AND key = ?3
             ON CONFLICT DO NOTHING",
            params![scope.actor, scope.workspace, key, recipient],
        )? == 1)
    }

    /// Revokes a grant previously given by the owner.
    /// # Errors
    /// Rejects invalid identities and storage errors.
    pub fn unshare(
        &mut self,
        scope: MemoryScope<'_>,
        key: &str,
        recipient: &str,
    ) -> Result<bool, Error> {
        validate_share(scope, key, recipient)?;
        Ok(self.connection.execute(
            "DELETE FROM memory_grants WHERE actor = ?1 AND workspace = ?2 AND key = ?3 AND recipient = ?4",
            params![scope.actor, scope.workspace, key, recipient],
        )? == 1)
    }
}

fn write(
    connection: &Connection,
    scope: MemoryScope<'_>,
    key: &str,
    text: &str,
    origin: &str,
    now_ms: i64,
) -> Result<(), Error> {
    connection.execute(
            "INSERT INTO memory (actor, workspace, key, text, origin, updated_at_ms)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6)
             ON CONFLICT (actor, workspace, key) DO UPDATE SET
                text = EXCLUDED.text, origin = EXCLUDED.origin, updated_at_ms = EXCLUDED.updated_at_ms,
                revision = memory.revision + 1
             WHERE memory.text <> EXCLUDED.text OR memory.origin <> EXCLUDED.origin",
            params![scope.actor, scope.workspace, key, text, origin, now_ms],
        )?;
    Ok(())
}

fn memory_item(row: &rusqlite::Row<'_>) -> rusqlite::Result<MemoryItem> {
    Ok(MemoryItem {
        workspace: row.get(0)?,
        key: row.get(1)?,
        revision: row.get(2)?,
        text: row.get(3)?,
        origin: row.get(4)?,
        updated_at_ms: row.get(5)?,
    })
}

fn validate(value: &str, limit: usize, field: &'static str) -> Result<(), Error> {
    if value.trim().is_empty() || value.len() > limit || value.contains('\0') {
        return Err(Error::InvalidInput(field));
    }
    Ok(())
}

fn validate_scope(scope: MemoryScope<'_>) -> Result<(), Error> {
    validate(scope.actor, MAX_SCOPE, "memory actor")?;
    validate(scope.workspace, MAX_SCOPE, "memory workspace")
}

fn validate_share(scope: MemoryScope<'_>, key: &str, recipient: &str) -> Result<(), Error> {
    validate_scope(scope)?;
    validate(key, MAX_KEY, "memory key")?;
    validate(recipient, MAX_SCOPE, "memory recipient")?;
    if recipient == scope.workspace {
        return Err(Error::InvalidInput("memory recipient"));
    }
    Ok(())
}
