use crate::{auth, Result};
use rusqlite::{params, Connection, OptionalExtension as _, TransactionBehavior};
use serde::{Deserialize, Serialize};

pub const PRIMARY: &str = "github";
pub const READ_FAILED_CHECKS: &str = "ci.failed_checks";

#[derive(Clone, Copy, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Identity {
    DelegatedUser,
    Installation,
}

impl Identity {
    fn label(self) -> &'static str {
        match self {
            Self::DelegatedUser => "delegated_user",
            Self::Installation => "installation",
        }
    }

    fn parse(value: &str) -> Result<Self> {
        match value {
            "delegated_user" => Ok(Self::DelegatedUser),
            "installation" => Ok(Self::Installation),
            _ => Err("Unknown connection identity".into()),
        }
    }
}

#[derive(Debug, thiserror::Error)]
#[error("The connection does not permit access to that resource")]
pub struct AccessDenied;

#[derive(Debug, thiserror::Error)]
#[error("The repository must have the form owner/name")]
pub struct InvalidRepository;

#[derive(Clone, Debug, Eq, Ord, PartialEq, PartialOrd)]
pub struct Repository(String);

impl Repository {
    pub fn parse(value: &str) -> std::result::Result<Self, InvalidRepository> {
        let (owner, repo) = value.split_once('/').ok_or(InvalidRepository)?;
        if !valid_part(owner) || !valid_part(repo) {
            return Err(InvalidRepository);
        }
        Ok(Self(value.to_ascii_lowercase()))
    }

    pub fn name(&self) -> &str {
        &self.0
    }
}

fn valid_part(value: &str) -> bool {
    !value.is_empty()
        && value != "."
        && value != ".."
        && value.len() <= 100
        && value
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || b"._-".contains(&byte))
}

#[derive(Debug, Serialize)]
pub struct ResourceGrant {
    pub connection: String,
    pub simulation: bool,
    pub available: bool,
    pub repository: String,
    pub active: bool,
}

#[derive(Serialize)]
pub struct View {
    pub connection: &'static str,
    pub identity: Identity,
    pub operation: &'static str,
    pub fixture: bool,
    pub available: bool,
    pub resources: Vec<ResourceGrant>,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct ReadGrant {
    pub connection: String,
    pub identity: Identity,
    pub repository: Repository,
    pub revision: u32,
    credential: String,
}

impl ReadGrant {
    pub fn account_reference(&self) -> &str {
        &self.credential
    }

    pub fn remains_active(&self, db: &Connection) -> Result<bool> {
        Ok(grant_for(
            db,
            &self.repository,
            Some(&self.connection),
            Some(self.revision),
        )?
        .as_ref()
            == Some(self))
    }
}

pub fn initialize(db: &Connection, workspace: &str) -> Result<()> {
    db.execute_batch(include_str!("connections.sql"))?;
    let (credential, repository) = if workspace == auth::PERSONAL_WORKSPACE {
        ("fixture-user", "personal-lab/rexy")
    } else {
        ("fixture-checkout", "checkout/api")
    };
    initialize_simulation(db, workspace, PRIMARY, credential, repository)
}

pub fn initialize_simulation(
    db: &Connection,
    workspace: &str,
    connection: &str,
    credential: &str,
    repository: &str,
) -> Result<()> {
    db.execute(
        "INSERT OR IGNORE INTO connections(id,identity,credential,fixture) VALUES (?1,?2,?3,1)",
        params![connection, identity_for(workspace).label(), credential],
    )?;
    db.execute(
        "INSERT OR IGNORE INTO connection_grants(connection,operation,resource,active,allowed,revision)
         VALUES (?1,?2,?3,1,1,(SELECT COALESCE(MAX(revision),0)+1 FROM connection_grants
                 WHERE operation=?2 AND resource=?3))",
        params![connection, READ_FAILED_CHECKS, repository],
    )?;
    Ok(())
}

pub fn was_live(db: &Connection) -> Result<bool> {
    db.execute_batch(include_str!("connections.sql"))?;
    Ok(db.query_row(
        "SELECT EXISTS(SELECT 1 FROM connections WHERE fixture=0)",
        [],
        |row| row.get(0),
    )?)
}

pub fn disconnect_live(db: &mut Connection, workspace: &str) -> Result<()> {
    db.execute_batch(include_str!("connections.sql"))?;
    let tx = db.transaction_with_behavior(TransactionBehavior::Immediate)?;
    tx.execute(
        "INSERT INTO connections(id,identity,credential,fixture) VALUES ('github',?1,'unavailable',0)
         ON CONFLICT(id) DO UPDATE SET identity=excluded.identity,credential=excluded.credential,fixture=0
         WHERE connections.credential<>'unavailable'", [identity_for(workspace).label()],
    )?;
    let repositories = {
        let mut query = tx.prepare(
            "SELECT resource FROM connection_grants WHERE connection=?1 AND operation=?2 AND allowed=1",
        )?;
        let rows = query.query_map(params![PRIMARY, READ_FAILED_CHECKS], |row| {
            row.get::<_, String>(0)
        })?;
        rows.collect::<rusqlite::Result<Vec<_>>>()?
    };
    for repository in repositories {
        update_grant(&tx, PRIMARY, &repository, false, false)?;
    }
    tx.commit()?;
    Ok(())
}

#[cfg(test)]
pub fn initialize_live<'a>(
    db: &mut Connection,
    workspace: &str,
    credential: &str,
    resources: impl IntoIterator<Item = &'a Repository>,
) -> Result<()> {
    initialize_account(db, workspace, PRIMARY, credential, resources)
}

pub fn initialize_account<'a>(
    db: &mut Connection,
    workspace: &str,
    connection: &str,
    credential: &str,
    resources: impl IntoIterator<Item = &'a Repository>,
) -> Result<()> {
    db.execute_batch(include_str!("connections.sql"))?;
    let tx = db.transaction_with_behavior(TransactionBehavior::Immediate)?;
    let current: Option<String> = tx
        .query_row(
            "SELECT credential FROM connections WHERE id=?1",
            [connection],
            |row| row.get(0),
        )
        .optional()?;
    if current.as_deref() == Some(credential) {
        return Ok(());
    }
    let resources: std::collections::BTreeSet<_> =
        resources.into_iter().map(Repository::name).collect();
    tx.execute(
        "INSERT INTO connections(id,identity,credential,fixture) VALUES (?1,?2,?3,0)
         ON CONFLICT(id) DO UPDATE SET identity=excluded.identity,credential=excluded.credential,fixture=0",
        params![connection, identity_for(workspace).label(), credential],
    )?;
    let previous = {
        let mut query = tx.prepare(
            "SELECT resource FROM connection_grants WHERE connection=?1 AND allowed=1 AND operation=?2",
        )?;
        let rows = query.query_map(params![connection, READ_FAILED_CHECKS], |row| {
            row.get::<_, String>(0)
        })?;
        rows.collect::<rusqlite::Result<Vec<_>>>()?
    };
    for repository in previous
        .iter()
        .filter(|value| !resources.contains(value.as_str()))
    {
        update_grant(&tx, connection, repository, false, false)?;
    }
    for repository in resources {
        tx.execute(
            "INSERT INTO connection_grants(connection,operation,resource,active,allowed,revision)
             VALUES (?1,?2,?3,1,1,(SELECT COALESCE(MAX(revision),0)+1 FROM connection_grants
                 WHERE operation=?2 AND resource=?3))
             ON CONFLICT(connection,operation,resource) DO UPDATE SET
             active=CASE WHEN allowed=0 THEN 1 ELSE active END,allowed=1,revision=excluded.revision",
            params![connection, READ_FAILED_CHECKS, repository],
        )?;
    }
    tx.commit()?;
    Ok(())
}

pub fn revoke_unconfigured(
    db: &mut Connection,
    active: &std::collections::BTreeSet<String>,
) -> Result<()> {
    let tx = db.transaction_with_behavior(TransactionBehavior::Immediate)?;
    let rows = {
        let mut query = tx.prepare(
            "SELECT connection,resource FROM connection_grants
             WHERE connection<>'github' AND operation=?1 AND allowed=1",
        )?;
        let rows = query.query_map([READ_FAILED_CHECKS], |row| {
            Ok((row.get::<_, String>(0)?, row.get::<_, String>(1)?))
        })?;
        rows.collect::<rusqlite::Result<Vec<_>>>()?
    };
    for (connection, repository) in rows {
        if !active.contains(&connection) {
            update_grant(&tx, &connection, &repository, false, false)?;
            tx.execute(
                "UPDATE connections SET credential='unavailable' WHERE id=?1",
                [&connection],
            )?;
        }
    }
    tx.commit()?;
    Ok(())
}

pub fn identity_for(workspace: &str) -> Identity {
    if workspace == auth::PERSONAL_WORKSPACE {
        Identity::DelegatedUser
    } else {
        Identity::Installation
    }
}

pub fn view(db: &Connection) -> Result<View> {
    let (identity, fixture): (String, bool) = db.query_row(
        "SELECT identity,fixture FROM connections WHERE id='github'",
        [],
        |row| Ok((row.get(0)?, row.get(1)?)),
    )?;
    let mut statement = db.prepare(
        "SELECT g.resource,g.active,g.connection,c.fixture FROM connection_grants g
         JOIN connections c ON c.id=g.connection
         WHERE g.operation=?1 AND g.allowed=1 ORDER BY g.resource,g.connection",
    )?;
    let resources = statement
        .query_map([READ_FAILED_CHECKS], |row| {
            Ok(ResourceGrant {
                repository: row.get(0)?,
                active: row.get(1)?,
                connection: row.get(2)?,
                simulation: row.get(3)?,
                available: true,
            })
        })?
        .collect::<rusqlite::Result<_>>()?;
    Ok(View {
        connection: "github",
        identity: Identity::parse(&identity)?,
        operation: READ_FAILED_CHECKS,
        fixture,
        available: true,
        resources,
    })
}

#[cfg(test)]
pub fn change_grant(db: &Connection, repository: &Repository, active: bool) -> Result<()> {
    change_account_grant(db, PRIMARY, repository, active)
}

pub fn change_account_grant(
    db: &Connection,
    connection: &str,
    repository: &Repository,
    active: bool,
) -> Result<()> {
    if update_grant(db, connection, repository.name(), active, true)? == 0 {
        return Err(AccessDenied.into());
    }
    Ok(())
}

fn update_grant(
    db: &Connection,
    connection: &str,
    repository: &str,
    active: bool,
    allowed: bool,
) -> Result<usize> {
    Ok(db.execute(
        "UPDATE connection_grants SET
         revision=CASE WHEN active<>?4 OR allowed<>?5 THEN
           (SELECT MAX(revision)+1 FROM connection_grants WHERE operation=?2 AND resource=?3)
           ELSE revision END,active=?4,allowed=?5
         WHERE connection=?1 AND operation=?2 AND resource=?3 AND allowed=1",
        params![connection, READ_FAILED_CHECKS, repository, active, allowed],
    )?)
}

pub fn authorize_read(db: &Connection, repository: &Repository) -> Result<ReadGrant> {
    Ok(read_grant(db, repository)?.ok_or(AccessDenied)?)
}

pub fn read_grant(db: &Connection, repository: &Repository) -> Result<Option<ReadGrant>> {
    grant_for(db, repository, None, None)
}

pub fn grant_for(
    db: &Connection,
    repository: &Repository,
    connection: Option<&str>,
    revision: Option<u32>,
) -> Result<Option<ReadGrant>> {
    // Revisions are allocated across all grants for one repository. A stored revision binds
    // old jobs and receipts to their original source, even if another account adds the same repo.
    let row: Option<(String, String, String, u32)> = db
        .query_row(
            "SELECT g.connection,c.identity,c.credential,g.revision FROM connection_grants g
         JOIN connections c ON c.id=g.connection
         WHERE g.operation=?1 AND g.resource=?2 AND g.active=1 AND g.allowed=1
           AND (?3 IS NULL OR g.connection=?3) AND (?4 IS NULL OR g.revision=?4)
         ORDER BY g.connection LIMIT 1",
            params![READ_FAILED_CHECKS, repository.name(), connection, revision],
            |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?, row.get(3)?)),
        )
        .optional()?;
    row.map(|(connection, identity, credential, revision)| {
        Ok(ReadGrant {
            connection,
            identity: Identity::parse(&identity)?,
            repository: repository.clone(),
            revision,
            credential,
        })
    })
    .transpose()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn repository_references_reject_path_and_query_injection() {
        for value in [
            "../repo",
            "org/..",
            "org/repo?branch=main",
            "org/path/repo",
            "org/%2e%2e",
        ] {
            assert!(Repository::parse(value).is_err(), "{value}");
        }
    }

    #[test]
    fn captured_grant_cannot_resume_after_revocation_and_reactivation() -> Result<()> {
        let db = Connection::open_in_memory()?;
        initialize(&db, auth::SHARED_WORKSPACE)?;
        let repository = Repository::parse("Checkout/API")?;
        let started = authorize_read(&db, &repository)?;
        assert_eq!(started.identity, Identity::Installation);
        assert_eq!(started.account_reference(), "fixture-checkout");
        assert!(started.remains_active(&db)?);
        assert!(authorize_read(&db, &Repository::parse("personal-lab/rexy")?).is_err());
        change_grant(&db, &repository, false)?;
        assert!(authorize_read(&db, &repository).is_err());
        initialize(&db, auth::SHARED_WORKSPACE)?;
        assert!(authorize_read(&db, &repository).is_err());
        change_grant(&db, &repository, true)?;
        assert!(!started.remains_active(&db)?);
        assert!(authorize_read(&db, &repository)?.remains_active(&db)?);
        Ok(())
    }
    #[test]
    fn another_account_cannot_inherit_a_pinned_revision_for_the_same_repository() -> Result<()> {
        let mut db = Connection::open_in_memory()?;
        initialize(&db, auth::SHARED_WORKSPACE)?;
        let repo = Repository::parse("checkout/api")?;
        let original = authorize_read(&db, &repo)?;
        initialize_account(
            &mut db,
            auth::SHARED_WORKSPACE,
            "github:second",
            "second-token-ref",
            [&repo],
        )?;
        let second =
            grant_for(&db, &repo, Some("github:second"), None)?.ok_or("Missing second account")?;
        assert_ne!(original.revision, second.revision);
        change_account_grant(&db, PRIMARY, &repo, false)?;
        assert_eq!(authorize_read(&db, &repo)?, second);
        assert!(grant_for(&db, &repo, None, Some(original.revision))?.is_none());
        assert!(!original.remains_active(&db)?);
        change_account_grant(&db, PRIMARY, &repo, true)?;
        assert!(!original.remains_active(&db)?);
        Ok(())
    }
}
