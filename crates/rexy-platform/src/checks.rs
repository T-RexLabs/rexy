use crate::{
    connections::{self, AccessDenied, Identity, ReadGrant, Repository},
    now, random, Result,
};
use rusqlite::{params, Connection, OptionalExtension as _, TransactionBehavior};
use serde::{Deserialize, Serialize};
use std::{
    collections::{BTreeMap, BTreeSet},
    fs,
    path::{Path, PathBuf},
};

mod github;

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Request {
    pub repository: String,
    pub branch: Option<String>,
    #[serde(default)]
    pub connection: Option<String>,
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
    #[serde(default, skip_serializing_if = "Option::is_none")]
    connection: Option<String>,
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

/// Recognizes the CI operation in normalized draft or workflow request text.
pub fn mentions_failed_checks(text: &str) -> bool {
    [
        "failed checks",
        "failing checks",
        "failed ci",
        "failing ci",
        "ci failures",
        "failed builds",
        "failed workflow runs",
    ]
    .iter()
    .any(|phrase| text.contains(phrase))
}

pub trait CheckSource: Send + Sync {
    fn available(&self) -> bool {
        true
    }
    fn has_connection(&self, _: &str) -> bool {
        self.available()
    }
    fn authorize(&self, grant: &ReadGrant) -> Result<()>;
    fn failures(&self, grant: &ReadGrant, branch: Option<&str>) -> Result<Vec<Check>>;
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum GitHubMode {
    Fixtures,
    HostConfigured,
    Degraded,
}

impl GitHubMode {
    pub fn label(self) -> &'static str {
        match self {
            Self::Fixtures => "fixtures",
            Self::HostConfigured => "host-configured (not probed)",
            Self::Degraded => "degraded (check connection configuration)",
        }
    }
}

pub fn configure(
    directory: &Path,
    db: &mut Connection,
    workspace: &str,
    seed: u64,
) -> Result<(Box<dyn CheckSource>, GitHubMode)> {
    let accounts = account_files(directory)?;
    let legacy = directory.join("github-connection.json");
    let has_primary = legacy.try_exists()?;
    let mut sources = BTreeMap::<String, Box<dyn CheckSource>>::new();
    let mut mode = GitHubMode::HostConfigured;
    if let Some(source) = configured_account(db, workspace, connections::PRIMARY, &legacy)? {
        sources.insert(connections::PRIMARY.into(), Box::new(source));
    } else if accounts.is_empty() && !has_primary && !connections::was_live(db)? {
        connections::initialize(db, workspace)?;
        sources.insert(connections::PRIMARY.into(), Box::new(FixtureChecks));
        if !matches!(seed, 42 | 43) {
            for (id, repository) in [
                (
                    "github:simulation-observability",
                    "observability-lab/metrics",
                ),
                ("github:simulation-payments", "payments-lab/ledger"),
            ] {
                connections::initialize_simulation(db, workspace, id, id, repository)?;
                sources.insert(
                    id.into(),
                    Box::new(SimulatedCi {
                        account: id,
                        repository,
                        identity: connections::identity_for(workspace),
                        seed,
                    }),
                );
            }
        }
        mode = GitHubMode::Fixtures;
    } else {
        connections::disconnect_live(db, workspace)?;
        if has_primary || accounts.is_empty() {
            mode = GitHubMode::Degraded;
        }
    }
    for (id, path) in accounts {
        if let Some(source) = configured_account(db, workspace, &id, &path)? {
            sources.insert(id, Box::new(source));
        } else {
            mode = GitHubMode::Degraded;
        }
    }
    connections::revoke_unconfigured(db, &sources.keys().cloned().collect::<BTreeSet<_>>())?;
    Ok((Box::new(Accounts(sources)), mode))
}

fn configured_account(
    db: &mut Connection,
    workspace: &str,
    id: &str,
    path: &Path,
) -> Result<Option<github::GitHubChecks>> {
    match github::GitHubChecks::load(path, workspace) {
        Ok(Some(account)) => {
            connections::initialize_account(
                db,
                workspace,
                id,
                account.account_reference(),
                account.resources(),
            )?;
            Ok(Some(account))
        }
        Ok(None) => Ok(None),
        Err(_) => {
            eprintln!("GitHub connection {id} needs attention in workspace {workspace}.");
            Ok(None)
        }
    }
}

fn account_files(directory: &Path) -> Result<BTreeMap<String, PathBuf>> {
    let path = directory.join("github-connections");
    let files = match fs::read_dir(path) {
        Ok(files) => files,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(BTreeMap::new()),
        Err(error) => return Err(error.into()),
    };
    let mut accounts = BTreeMap::new();
    for file in files {
        let file = file?;
        let path = file.path();
        if !file.file_type()?.is_file() || path.extension().is_none_or(|ext| ext != "json") {
            continue;
        }
        let name = path
            .file_stem()
            .and_then(|name| name.to_str())
            .ok_or("Invalid GitHub connection name")?;
        if name.is_empty()
            || name.len() > 48
            || !name
                .bytes()
                .all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'-' | b'_'))
        {
            return Err("Invalid GitHub connection name".into());
        }
        accounts.insert(format!("github:{name}"), path);
    }
    Ok(accounts)
}

pub fn inspect(directory: &Path, workspace: &str) -> Result<Option<GitHubMode>> {
    let mut files = account_files(directory)?;
    let primary = directory.join("github-connection.json");
    if primary.try_exists()? {
        files.insert(connections::PRIMARY.into(), primary);
    }
    let mut mode = None;
    for path in files.values() {
        if !matches!(github::GitHubChecks::load(path, workspace), Ok(Some(_))) {
            return Ok(Some(GitHubMode::Degraded));
        }
        mode = Some(GitHubMode::HostConfigured);
    }
    Ok(mode)
}

pub fn requires_operator(directory: &Path) -> Result<bool> {
    let db = crate::data::open(&directory.join("connected.sqlite"))?;
    Ok(directory.join("github-connection.json").try_exists()?
        || !account_files(directory)?.is_empty()
        || connections::was_live(&db)?)
}

struct Accounts(BTreeMap<String, Box<dyn CheckSource>>);

impl Accounts {
    fn source(&self, grant: &ReadGrant) -> Result<&dyn CheckSource> {
        Ok(self
            .0
            .get(&grant.connection)
            .map(Box::as_ref)
            .ok_or(crate::sources::SourceError::Unavailable)?)
    }
}

impl CheckSource for Accounts {
    fn available(&self) -> bool {
        self.0.values().any(|source| source.available())
    }

    fn has_connection(&self, id: &str) -> bool {
        self.0.get(id).is_some_and(|source| source.available())
    }

    fn authorize(&self, grant: &ReadGrant) -> Result<()> {
        self.source(grant)?.authorize(grant)
    }

    fn failures(&self, grant: &ReadGrant, branch: Option<&str>) -> Result<Vec<Check>> {
        self.source(grant)?.failures(grant, branch)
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

struct SimulatedCi {
    account: &'static str,
    repository: &'static str,
    identity: Identity,
    seed: u64,
}

impl CheckSource for SimulatedCi {
    fn authorize(&self, grant: &ReadGrant) -> Result<()> {
        if grant.connection != self.account
            || grant.account_reference() != self.account
            || grant.identity != self.identity
            || grant.repository.name() != self.repository
        {
            return Err(AccessDenied.into());
        }
        Ok(())
    }

    fn failures(&self, grant: &ReadGrant, branch: Option<&str>) -> Result<Vec<Check>> {
        self.authorize(grant)?;
        Ok(crate::simulation::pipeline(self.seed, self.repository)
            .into_iter()
            .filter(|run| {
                run.conclusion == "failure" && branch.is_none_or(|name| run.branch == name)
            })
            .map(|run| Check {
                name: run.name,
                branch: run.branch,
                status: run.conclusion.into(),
                url: None,
            })
            .collect())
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
    let grant = connections::grant_for(db, &repository, request.connection.as_deref(), revision)?
        .ok_or(AccessDenied)?;
    let checks = source.failures(&grant, request.branch.as_deref())?;
    let result = View {
        id: random()?,
        repository: repository.name().to_owned(),
        identity: grant.identity,
        connection: Some(grant.connection.clone()),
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
         WHERE r.id=?1 AND g.operation=?2
           AND g.active=1 AND g.allowed=1 AND g.revision=r.grant_revision",
        params![id, connections::READ_FAILED_CHECKS],
        |row| Ok((row.get(0)?, row.get(1)?)),
    ).optional()?;
    let Some((result, revision)) = result else {
        return Ok(None);
    };
    let view: View = serde_json::from_str(&result)?;
    let repository = Repository::parse(&view.repository)?;
    let connection = view.connection.as_deref().unwrap_or(connections::PRIMARY);
    let grant = connections::grant_for(db, &repository, Some(connection), Some(revision))?;
    let Some(grant) = grant else {
        return Ok(None);
    };
    source.authorize(&grant)?;
    Ok(grant.remains_active(db)?.then_some(view))
}

#[cfg(test)]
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
