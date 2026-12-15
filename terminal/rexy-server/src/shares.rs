use rexy_protocol::{SessionShare, SharedMessage, SharedTranscript};
use rusqlite::{params, Connection, OptionalExtension};
use sha2::{Digest, Sha256};
use std::{path::Path, time::Duration};

pub(crate) const MAX_TRANSCRIPT_BYTES: usize = 96 * 1024;

pub(crate) struct Shares {
    database: Connection,
}

impl Shares {
    pub(crate) fn open(path: &Path) -> rusqlite::Result<Self> {
        let database = Connection::open(path)?;
        database.busy_timeout(Duration::from_secs(3))?;
        database.execute_batch(
            "CREATE TABLE IF NOT EXISTS transcript_shares (
                actor TEXT NOT NULL,
                source TEXT NOT NULL,
                destination TEXT NOT NULL,
                id TEXT NOT NULL,
                session TEXT NOT NULL,
                workspace TEXT NOT NULL,
                messages TEXT NOT NULL,
                saved_at INTEGER NOT NULL,
                PRIMARY KEY (actor, source, destination, session),
                UNIQUE (actor, destination, id)
            ) STRICT;",
        )?;
        Ok(Self { database })
    }

    pub(crate) fn grant(
        &self,
        source: &str,
        destination: &str,
        workspace: &str,
        session: &str,
        messages: &[SharedMessage],
    ) -> Result<String, crate::Failure> {
        let actor = crate::app::ACTOR;
        let digest = Sha256::digest(serde_json::to_vec(&[actor, source, destination, session])?);
        let id = format!("{digest:x}");
        let id = &id[..24];
        let encoded = serde_json::to_string(messages)?;
        if encoded.len() > MAX_TRANSCRIPT_BYTES {
            return Err("The session exceeds the transcript sharing limit.".into());
        }
        self.database.execute(
            "INSERT INTO transcript_shares
             (actor, source, destination, id, session, workspace, messages, saved_at)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8)
             ON CONFLICT (actor, source, destination, session)
             DO UPDATE SET workspace = excluded.workspace, messages = excluded.messages,
                 saved_at = excluded.saved_at",
            params![
                actor,
                source,
                destination,
                id,
                session,
                workspace,
                encoded,
                crate::now_ms()
            ],
        )?;
        Ok(id.to_owned())
    }

    pub(crate) fn revoke(
        &self,
        source: &str,
        destination: &str,
        session: &str,
    ) -> rusqlite::Result<bool> {
        let changed = self.database.execute(
            "DELETE FROM transcript_shares WHERE actor = ?1 AND source = ?2
             AND destination = ?3 AND session = ?4",
            params![crate::app::ACTOR, source, destination, session],
        )?;
        Ok(changed == 1)
    }

    pub(crate) fn list(&self, destination: &str) -> rusqlite::Result<Vec<SessionShare>> {
        let mut statement = self.database.prepare(
            "SELECT id, session, workspace, saved_at FROM transcript_shares
             WHERE actor = ?1 AND destination = ?2 ORDER BY saved_at DESC, id LIMIT 50",
        )?;
        let rows = statement.query_map(params![crate::app::ACTOR, destination], summary)?;
        rows.collect()
    }

    pub(crate) fn read(
        &self,
        destination: &str,
        id: &str,
    ) -> Result<Option<SharedTranscript>, crate::Failure> {
        let record = self
            .database
            .query_row(
                "SELECT id, session, workspace, saved_at, messages FROM transcript_shares
             WHERE actor = ?1 AND destination = ?2 AND id = ?3",
                params![crate::app::ACTOR, destination, id],
                |row| Ok((summary(row)?, row.get::<_, String>(4)?)),
            )
            .optional()?;
        let Some((share, messages)) = record else {
            return Ok(None);
        };
        Ok(Some(SharedTranscript {
            share,
            messages: serde_json::from_str(&messages)?,
        }))
    }
}

fn summary(row: &rusqlite::Row<'_>) -> rusqlite::Result<SessionShare> {
    Ok(SessionShare {
        id: row.get(0)?,
        session: row.get(1)?,
        workspace: row.get(2)?,
        saved_at_ms: row.get(3)?,
    })
}
