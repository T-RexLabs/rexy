use crate::{Error, Store};
use rusqlite::params;
use std::collections::BTreeMap;

impl Store {
    /// Lists tags on sessions owned by this actor.
    ///
    /// # Errors
    /// Returns a database error if the tags cannot be read.
    pub fn session_tags(&self, actor: &str) -> Result<BTreeMap<String, Vec<String>>, Error> {
        let mut statement = self.connection.prepare(
            "SELECT tags.session_id, tags.tag FROM session_tags tags
               JOIN sessions ON sessions.id = tags.session_id AND sessions.owner = ?1
               ORDER BY tags.session_id, tags.tag",
        )?;
        let rows = statement.query_map([actor], |row| {
            Ok((row.get::<_, String>(0)?, row.get::<_, String>(1)?))
        })?;
        let mut tags = BTreeMap::<String, Vec<String>>::new();
        for row in rows {
            let (session, tag) = row?;
            tags.entry(session).or_default().push(tag);
        }
        Ok(tags)
    }

    /// Adds or removes a tag on a session owned by this actor.
    ///
    /// # Errors
    /// Returns an error when the tag is invalid, its limit is reached, the
    /// session is unavailable, or storage rejects the operation.
    pub fn set_session_tag(
        &mut self,
        actor: &str,
        session: &str,
        tag: &str,
        enabled: bool,
    ) -> Result<bool, Error> {
        if tag.is_empty()
            || tag.len() > 48
            || !tag
                .bytes()
                .all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'.' | b'_' | b'-'))
        {
            return Err(Error::InvalidInput("session tag"));
        }
        let transaction = self.write()?;
        let owns: bool = transaction.query_row(
            "SELECT EXISTS(SELECT 1 FROM sessions WHERE id = ?1 AND owner = ?2)",
            params![session, actor],
            |row| row.get(0),
        )?;
        if !owns {
            return Err(Error::GoalUnavailable);
        }
        let changed = if enabled {
            let (count, exists): (u32, bool) = transaction.query_row(
                "SELECT count(*), ifnull(max(tag = ?2), 0) FROM session_tags WHERE session_id = ?1",
                params![session, tag],
                |row| Ok((row.get(0)?, row.get(1)?)),
            )?;
            if exists {
                return Ok(false);
            }
            if count >= 16 {
                return Err(Error::InvalidInput("session tag limit"));
            }
            transaction.execute(
                "INSERT INTO session_tags (session_id, tag) VALUES (?1, ?2)",
                params![session, tag],
            )?
        } else {
            transaction.execute(
                "DELETE FROM session_tags WHERE session_id = ?1 AND tag = ?2",
                params![session, tag],
            )?
        };
        transaction.commit()?;
        Ok(changed == 1)
    }
}
