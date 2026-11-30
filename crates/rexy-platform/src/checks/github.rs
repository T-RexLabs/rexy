use super::{Check, CheckSource};
use crate::{
    connections::{self, AccessDenied, Identity, ReadGrant, Repository},
    digest,
    sources::SourceError,
    Result,
};
use serde::{de::DeserializeOwned, Deserialize};
use std::{collections::BTreeMap, fs, io::Read as _, path::Path, time::Duration};

const API: &str = "https://api.github.com";
const MAX_RESPONSE: u64 = 1024 * 1024;

pub struct GitHubChecks {
    origin: String,
    client: ureq::Agent,
    token: String,
    identity: Identity,
    user_id: Option<u64>,
    account_reference: String,
    repositories: BTreeMap<Repository, u64>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Config {
    token_env: String,
    user_id: Option<u64>,
    repositories: BTreeMap<String, u64>,
}

#[derive(Deserialize)]
struct GitHubIdentity {
    id: u64,
}

#[derive(Deserialize)]
struct GitHubUser {
    id: u64,
    login: String,
}

#[derive(Deserialize)]
struct InstallRepositories {
    repositories: Vec<GitHubIdentity>,
}

#[derive(Deserialize)]
struct Runs {
    workflow_runs: Vec<Run>,
}

#[derive(Deserialize)]
struct Run {
    id: u64,
    name: Option<String>,
    display_title: String,
    #[serde(default)]
    head_branch: Option<String>,
    conclusion: Option<String>,
    repository: GitHubIdentity,
    actor: Option<GitHubIdentity>,
}

impl GitHubChecks {
    pub fn load(directory: &Path, workspace: &str) -> Result<Option<Self>> {
        let bytes = match fs::read(directory.join("github-connection.json")) {
            Ok(bytes) => bytes,
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(None),
            Err(error) => return Err(error.into()),
        };
        let config: Config = serde_json::from_slice(&bytes)?;
        let token = std::env::var(&config.token_env)
            .map_err(|_| "The configured GitHub token environment variable is unavailable")?;
        let identity = connections::identity_for(workspace);
        Ok(Some(Self::new(
            API.to_owned(),
            config,
            token,
            identity,
            &bytes,
        )?))
    }

    fn new(
        origin: String,
        config: Config,
        token: String,
        identity: Identity,
        configuration: &[u8],
    ) -> Result<Self> {
        let prefix = match identity {
            Identity::DelegatedUser => "ghu_",
            Identity::Installation => "ghs_",
        };
        if token.strip_prefix(prefix).is_none_or(str::is_empty)
            || !token
                .bytes()
                .all(|byte| byte.is_ascii_alphanumeric() || b"_.-".contains(&byte))
        {
            return Err("The configured GitHub token is invalid".into());
        }
        if config.repositories.is_empty()
            || config.repositories.len() > 100
            || config.repositories.values().any(|id| *id == 0)
            || (identity == Identity::DelegatedUser) != config.user_id.is_some_and(|id| id > 0)
        {
            return Err("Check the GitHub connection identity and repositories".into());
        }
        let mut repositories = BTreeMap::new();
        for (name, id) in config.repositories {
            if repositories.insert(Repository::parse(&name)?, id).is_some() {
                return Err("Duplicate repository in GitHub connection".into());
            }
        }
        let account_reference = digest(&serde_json::to_vec(&(
            digest(configuration),
            digest(token.as_bytes()),
        ))?);
        Ok(Self {
            origin,
            client: ureq::AgentBuilder::new()
                .redirects(0)
                .timeout(Duration::from_secs(5))
                .build(),
            token,
            identity,
            user_id: config.user_id,
            account_reference,
            repositories,
        })
    }

    pub fn account_reference(&self) -> &str {
        &self.account_reference
    }

    pub fn resources(&self) -> impl Iterator<Item = &Repository> {
        self.repositories.keys()
    }

    fn get<T: DeserializeOwned>(&self, path: &str, query: &[(&str, &str)]) -> Result<T> {
        let mut request = self
            .client
            .get(&format!("{}{path}", self.origin))
            .set("Authorization", &format!("Bearer {}", self.token))
            .set("Accept", "application/vnd.github+json")
            .set("User-Agent", "Rexy")
            .set("X-GitHub-Api-Version", "2022-11-28");
        for (key, value) in query {
            request = request.query(key, value);
        }
        let response = match request.call() {
            Ok(response) if response.status() == 200 => response,
            Err(ureq::Error::Status(401 | 403 | 404, _)) => return Err(AccessDenied.into()),
            _ => return Err(SourceError::Unavailable.into()),
        };
        let mut bytes = Vec::new();
        response
            .into_reader()
            .take(MAX_RESPONSE + 1)
            .read_to_end(&mut bytes)
            .map_err(|_| SourceError::Unavailable)?;
        if u64::try_from(bytes.len())? > MAX_RESPONSE {
            return Err(SourceError::Invalid.into());
        }
        Ok(serde_json::from_slice(&bytes).map_err(|_| SourceError::Invalid)?)
    }

    fn verify_account(&self, repository_id: u64) -> Result<Option<String>> {
        match self.identity {
            Identity::DelegatedUser => {
                let user: GitHubUser = self.get("/user", &[])?;
                if Some(user.id) != self.user_id {
                    return Err(AccessDenied.into());
                }
                Ok(Some(user.login))
            }
            Identity::Installation => {
                for page in 1..=10 {
                    let accessible: InstallRepositories = self.get(
                        "/installation/repositories",
                        &[("per_page", "100"), ("page", &page.to_string())],
                    )?;
                    if accessible
                        .repositories
                        .iter()
                        .any(|repository| repository.id == repository_id)
                    {
                        return Ok(None);
                    }
                    if accessible.repositories.len() < 100 {
                        break;
                    }
                }
                Err(AccessDenied.into())
            }
        }
    }

    fn scoped_repository(&self, grant: &ReadGrant) -> Result<(u64, Option<String>)> {
        if grant.identity != self.identity || grant.account_reference() != self.account_reference {
            return Err(AccessDenied.into());
        }
        let id = *self
            .repositories
            .get(&grant.repository)
            .ok_or(AccessDenied)?;
        let actor = self.verify_account(id)?;
        let repository = grant.repository.name();
        let observed: GitHubIdentity = self.get(&format!("/repos/{repository}"), &[])?;
        if observed.id != id {
            return Err(AccessDenied.into());
        }
        Ok((id, actor))
    }
}

impl CheckSource for GitHubChecks {
    fn authorize(&self, grant: &ReadGrant) -> Result<()> {
        self.scoped_repository(grant)?;
        let repository = grant.repository.name();
        // Repository metadata can remain readable after Actions access is revoked.
        let _: Runs = self.get(
            &format!("/repos/{repository}/actions/runs"),
            &[("per_page", "1")],
        )?;
        Ok(())
    }

    fn failures(&self, grant: &ReadGrant, branch: Option<&str>) -> Result<Vec<Check>> {
        let (id, actor) = self.scoped_repository(grant)?;
        let repository = grant.repository.name();
        let mut query = vec![("status", "failure"), ("per_page", "25")];
        if let Some(branch) = branch {
            query.push(("branch", branch));
        }
        if let Some(login) = actor.as_deref() {
            query.push(("actor", login));
        }
        let runs: Runs = self.get(&format!("/repos/{repository}/actions/runs"), &query)?;
        let mut failures = Vec::new();
        for run in runs.workflow_runs {
            if run.repository.id != id {
                return Err(AccessDenied.into());
            }
            if run.conclusion.as_deref() != Some("failure")
                || self
                    .user_id
                    .is_some_and(|id| run.actor.as_ref().is_none_or(|actor| actor.id != id))
            {
                continue;
            }
            failures.push(Check {
                name: run.name.unwrap_or(run.display_title),
                branch: run.head_branch.unwrap_or_default(),
                status: "failure".to_owned(),
                url: Some(format!(
                    "https://github.com/{repository}/actions/runs/{}",
                    run.id
                )),
            });
        }
        Ok(failures)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use axum::{extract::Query, http::HeaderMap, routing::get, Json, Router};
    use rusqlite::Connection;
    use serde_json::json;
    use std::sync::{
        atomic::{AtomicBool, Ordering},
        Arc,
    };

    #[tokio::test(flavor = "multi_thread")]
    async fn delegated_reads_verify_identity_and_only_include_that_users_runs() -> Result<()> {
        let app = Router::new()
            .route("/user", get(|headers: HeaderMap| async move {
                assert_eq!(headers["authorization"], "Bearer ghu_fixture-delegated");
                Json(json!({"id":7,"login":"local-fixture"}))
            }))
            .route("/repos/checkout/api", get(|| async { Json(json!({"id":10})) }))
            .route("/repos/checkout/api/actions/runs", get(|Query(query): Query<BTreeMap<String,String>>| async move {
                assert_eq!(query["actor"], "local-fixture");
                assert_eq!(query["branch"], "release/train");
                assert_eq!(query["status"], "failure");
                Json(json!({"workflow_runs":[
                    {"id":42,"name":"CI","display_title":"Build","head_branch":"release/train","conclusion":"failure","repository":{"id":10},"actor":{"id":7}},
                    {"id":43,"name":"Other user","display_title":"Build","head_branch":"release/train","conclusion":"failure","repository":{"id":10},"actor":{"id":8}}
                ]}))
            }));
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await?;
        let origin = format!("http://{}", listener.local_addr()?);
        let server = tokio::spawn(async move { axum::serve(listener, app).await });
        let checks = tokio::task::spawn_blocking(move || {
            let source = GitHubChecks::new(
                origin,
                Config {
                    token_env: String::new(),
                    user_id: Some(7),
                    repositories: BTreeMap::from([("checkout/api".to_owned(), 10)]),
                },
                "ghu_fixture-delegated".to_owned(),
                Identity::DelegatedUser,
                b"fixture",
            )?;
            let mut db = Connection::open_in_memory()?;
            connections::initialize_live(
                &mut db,
                crate::auth::PERSONAL_WORKSPACE,
                source.account_reference(),
                source.resources(),
            )?;
            let grant = connections::authorize_read(&db, &Repository::parse("checkout/api")?)?;
            source.failures(&grant, Some("release/train"))
        })
        .await?;
        server.abort();
        let checks = checks?;
        assert_eq!(checks.len(), 1);
        assert_eq!(
            checks[0].url.as_deref(),
            Some("https://github.com/checkout/api/actions/runs/42")
        );
        Ok(())
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn installation_reads_require_upstream_scope_even_to_reopen_saved_results() -> Result<()>
    {
        let allowed = Arc::new(AtomicBool::new(true));
        let actions_allowed = Arc::clone(&allowed);
        let app = Router::new()
            .route(
                "/installation/repositories",
                get(|headers: HeaderMap| async move {
                    assert_eq!(headers["authorization"], "Bearer ghs_fixture-installation");
                    Json(json!({"repositories":[{"id":10}]}))
                }),
            )
            .route(
                "/repos/checkout/api",
                get(|| async { Json(json!({"id":10})) }),
            )
            .route(
                "/repos/checkout/api/actions/runs",
                get(move || {
                    let actions_allowed = Arc::clone(&actions_allowed);
                    async move {
                        if actions_allowed.load(Ordering::SeqCst) {
                            (
                                axum::http::StatusCode::OK,
                                Json(json!({"workflow_runs":[]})),
                            )
                        } else {
                            (axum::http::StatusCode::FORBIDDEN, Json(json!({})))
                        }
                    }
                }),
            );
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await?;
        let origin = format!("http://{}", listener.local_addr()?);
        let server = tokio::spawn(async move { axum::serve(listener, app).await });
        let result = tokio::task::spawn_blocking(move || {
            let source = GitHubChecks::new(
                origin,
                Config {
                    token_env: String::new(),
                    user_id: None,
                    repositories: BTreeMap::from([
                        ("checkout/api".to_owned(), 10),
                        ("other/private".to_owned(), 11),
                    ]),
                },
                "ghs_fixture-installation".to_owned(),
                Identity::Installation,
                b"fixture",
            )?;
            let mut db = Connection::open_in_memory()?;
            connections::initialize_live(
                &mut db,
                crate::auth::SHARED_WORKSPACE,
                source.account_reference(),
                source.resources(),
            )?;
            let request = |repository: &str| crate::checks::Request {
                repository: repository.to_owned(),
                branch: None,
            };
            assert!(crate::checks::read(&mut db, request("other/private"), &source).is_err());
            let report = crate::checks::read(&mut db, request("checkout/api"), &source)?;
            assert!(crate::checks::saved(&db, &report.id, &source)?.is_some());
            allowed.store(false, Ordering::SeqCst);
            assert!(crate::checks::saved(&db, &report.id, &source).is_err());
            Ok(())
        })
        .await?;
        server.abort();
        result
    }
}
