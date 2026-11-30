use crate::{
    connections::{self, AccessDenied, Identity, ReadGrant, Repository},
    now, random, Result,
};
use rusqlite::{params, Connection, OptionalExtension as _, TransactionBehavior};
use serde::{Deserialize, Serialize};
use std::path::Path;

mod github;

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Request {
    pub repository: String,
    pub branch: Option<String>,
}

#[derive(Deserialize, Serialize)]
pub struct Check {
    name: String,
    branch: String,
    status: String,
    url: Option<String>,
}

#[derive(Deserialize, Serialize)]
pub struct View {
    id: String,
    repository: String,
    branch: Option<String>,
    identity: Identity,
    checked_at: i64,
    checks: Vec<Check>,
}

impl View {
    pub fn id(&self) -> &str {
        &self.id
    }
    pub fn has_failures(&self) -> bool {
        !self.checks.is_empty()
    }

    pub fn summary(&self) -> String {
        format!("{}: {} failed checks.", self.repository, self.checks.len())
    }
}

pub trait CheckSource: Send + Sync {
    fn available(&self) -> bool {
        true
    }
    fn authorize(&self, grant: &ReadGrant) -> Result<()>;
    fn failures(&self, grant: &ReadGrant, branch: Option<&str>) -> Result<Vec<Check>>;
}

pub fn configure(
    directory: &Path,
    db: &mut Connection,
    workspace: &str,
) -> Result<Box<dyn CheckSource>> {
    match github::GitHubChecks::load(directory, workspace) {
        Ok(Some(source)) => {
            connections::initialize_live(
                db,
                workspace,
                source.account_reference(),
                source.resources(),
            )?;
            Ok(Box::new(source))
        }
        Ok(None) if !connections::was_live(db)? => {
            connections::initialize(db, workspace)?;
            Ok(Box::new(FixtureChecks))
        }
        _ => {
            connections::disconnect_live(db, workspace)?;
            eprintln!("GitHub connection needs attention in workspace {workspace}.");
            Ok(Box::new(Disconnected))
        }
    }
}

pub fn requires_operator(directory: &Path) -> Result<bool> {
    let db = crate::data::open(&directory.join("connected.sqlite"))?;
    Ok(directory.join("github-connection.json").try_exists()? || connections::was_live(&db)?)
}

struct Disconnected;

impl CheckSource for Disconnected {
    fn available(&self) -> bool {
        false
    }

    fn authorize(&self, _: &ReadGrant) -> Result<()> {
        Err(crate::sources::SourceError::Unavailable.into())
    }

    fn failures(&self, grant: &ReadGrant, _: Option<&str>) -> Result<Vec<Check>> {
        self.authorize(grant)?;
        Ok(Vec::new())
    }
}

pub struct FixtureChecks;

impl CheckSource for FixtureChecks {
    fn authorize(&self, grant: &ReadGrant) -> Result<()> {
        match (
            grant.identity,
            grant.account_reference(),
            grant.repository.name(),
        ) {
            (Identity::DelegatedUser, "fixture-user", "personal-lab/rexy")
            | (Identity::Installation, "fixture-checkout", "checkout/api") => Ok(()),
            _ => Err(AccessDenied.into()),
        }
    }

    fn failures(&self, grant: &ReadGrant, branch: Option<&str>) -> Result<Vec<Check>> {
        self.authorize(grant)?;
        let (name, run_branch) = match (grant.identity, grant.account_reference()) {
            (Identity::DelegatedUser, "fixture-user") => ("Rust tests", "main"),
            (Identity::Installation, "fixture-checkout") => ("Checkout API tests", "release"),
            _ => return Err(AccessDenied.into()),
        };
        if branch.is_some_and(|selected| selected != run_branch) {
            return Ok(Vec::new());
        }
        Ok(vec![Check {
            name: name.to_owned(),
            branch: run_branch.to_owned(),
            status: "failure".to_owned(),
            url: None,
        }])
    }
}

pub fn read(db: &mut Connection, request: Request, source: &dyn CheckSource) -> Result<View> {
    read_pinned(db, request, source, None)
}

pub fn read_pinned(
    db: &mut Connection,
    request: Request,
    source: &dyn CheckSource,
    revision: Option<u32>,
) -> Result<View> {
    let repository = Repository::parse(&request.repository)?;
    let grant = connections::authorize_read(db, &repository)?;
    if revision.is_some_and(|expected| expected != grant.revision) {
        return Err(AccessDenied.into());
    }
    let checks = source.failures(&grant, request.branch.as_deref())?;
    let result = View {
        id: random()?,
        repository: repository.name().to_owned(),
        identity: grant.identity,
        branch: request.branch,
        checked_at: now(),
        checks,
    };
    let tx = db.transaction_with_behavior(TransactionBehavior::Immediate)?;
    if !grant.remains_active(&tx)? {
        return Err(AccessDenied.into());
    }
    tx.execute(
        "INSERT INTO failed_check_results(id,resource,grant_revision,result) VALUES (?1,?2,?3,?4)",
        params![
            result.id,
            result.repository,
            grant.revision,
            serde_json::to_string(&result)?
        ],
    )?;
    tx.commit()?;
    Ok(result)
}

pub fn saved(db: &Connection, id: &str, source: &dyn CheckSource) -> Result<Option<View>> {
    let result: Option<(String, u32)> = db.query_row(
        "SELECT r.result,r.grant_revision FROM failed_check_results r JOIN connection_grants g ON g.resource=r.resource
         WHERE r.id=?1 AND g.connection='github' AND g.operation=?2
           AND g.active=1 AND g.allowed=1 AND g.revision=r.grant_revision",
        params![id, connections::READ_FAILED_CHECKS],
        |row| Ok((row.get(0)?, row.get(1)?)),
    ).optional()?;
    let Some((result, revision)) = result else {
        return Ok(None);
    };
    let view: View = serde_json::from_str(&result)?;
    let repository = Repository::parse(&view.repository)?;
    let grant = connections::read_grant(db, &repository)?;
    let grant = grant.filter(|grant| same_grant(revision, Some(grant.revision)));
    let Some(grant) = grant else {
        return Ok(None);
    };
    source.authorize(&grant)?;
    Ok(grant.remains_active(db)?.then_some(view))
}

fn same_grant(pinned: u32, current: Option<u32>) -> bool {
    current == Some(pinned)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn saved_result_requires_its_current_grant_revision() -> Result<()> {
        for (current, expected) in [(None, false), (Some(7), true), (Some(8), false)] {
            assert_eq!(same_grant(7, current), expected);
            if let Some(oracle) = std::env::var_os("REXY_GRANT_ORACLE") {
                let value =
                    current.map_or_else(|| "revoked".to_owned(), |revision| revision.to_string());
                let output = std::process::Command::new(oracle)
                    .args(["7", &value])
                    .output()?;
                assert!(output.status.success());
                assert_eq!(
                    std::str::from_utf8(&output.stdout)?.trim(),
                    expected.to_string()
                );
            }
        }
        Ok(())
    }
}
