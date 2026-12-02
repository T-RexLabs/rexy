use super::{Connection, GRAPH};
use crate::{auth, now, random, Result};
use axum::{extract::Query, http::StatusCode, routing::get, Router};
use base64::{engine::general_purpose::URL_SAFE_NO_PAD, Engine as _};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::{
    fs::File,
    io::{Read, Write},
    path::Path,
    sync::{Arc, Mutex},
    time::Duration,
};
use subtle::ConstantTimeEq as _;
use tokio::sync::oneshot;
use url::Url;

const ISSUER: &str = "https://login.microsoftonline.com";
const SCOPE: &str = "offline_access https://graph.microsoft.com/User.Read https://graph.microsoft.com/Calendars.ReadWrite";
const CALLBACK: &str = "/calendar/callback";
const CREDENTIALS: &str = "microsoft-calendar.credentials.json";

#[derive(Deserialize)]
struct Callback {
    state: String,
    code: Option<String>,
    error: Option<String>,
}

#[derive(Deserialize)]
struct Response {
    access_token: String,
    refresh_token: Option<String>,
    token_type: String,
    expires_in: u64,
    scope: Option<String>,
}

#[derive(Deserialize, Serialize)]
pub(super) struct Credential {
    pub(super) connection: String,
    pub(super) grant: String,
    pub(super) calendar: String,
    pub(super) access: String,
    pub(super) refresh: String,
    pub(super) expires_at: i64,
}

/// Where to reach the Microsoft identity platform and Graph.
#[derive(Clone, Copy)]
pub(super) struct Endpoints<'a> {
    pub(super) issuer: &'a str,
    pub(super) graph: &'a str,
}

impl Endpoints<'static> {
    pub(super) const PRODUCTION: Self = Self {
        issuer: ISSUER,
        graph: GRAPH,
    };
}

pub(crate) async fn sign_in(directory: &Path) -> Result<()> {
    sign_in_with(directory, Endpoints::PRODUCTION, |url| {
        println!("Open this URL to authorize the test calendar:\n{url}");
    })
    .await
}

async fn sign_in_with(
    directory: &Path,
    endpoints: Endpoints<'_>,
    announce: impl FnOnce(&Url),
) -> Result<()> {
    let _lock = crate::operations::state_lock(directory)?;
    auth::require_private_directory(directory)?;
    let connection =
        Connection::load(directory)?.ok_or("Configure microsoft-calendar.json first")?;
    let listener = crate::operations::listener(0).await?;
    let callback = format!(
        "http://localhost:{}{CALLBACK}",
        listener.local_addr()?.port()
    );
    let verifier = random()?;
    let state = random()?;
    let challenge = URL_SAFE_NO_PAD.encode(Sha256::digest(verifier.as_bytes()));
    let mut url = endpoint(endpoints, &connection, "authorize")?;
    url.query_pairs_mut().extend_pairs([
        ("client_id", connection.client.as_str()),
        ("response_type", "code"),
        ("redirect_uri", &callback),
        ("scope", SCOPE),
        ("state", &state),
        ("code_challenge", &challenge),
        ("code_challenge_method", "S256"),
        ("prompt", "select_account"),
    ]);
    let (sender, receiver) = oneshot::channel::<Option<String>>();
    let sender = Arc::new(Mutex::new(Some(sender)));
    let router = Router::new().route(
        CALLBACK,
        get(move |Query(query): Query<Callback>| {
            let state = state.clone();
            let sender = Arc::clone(&sender);
            async move {
                if state.as_bytes().ct_eq(query.state.as_bytes()).unwrap_u8() != 1 {
                    return (
                        StatusCode::BAD_REQUEST,
                        "This is not the pending calendar sign-in.",
                    );
                }
                if let Ok(mut sender) = sender.lock() {
                    if let Some(sender) = sender.take() {
                        let code = if query.error.is_none() {
                            query.code
                        } else {
                            None
                        };
                        let _ = sender.send(code);
                    }
                }
                (
                    StatusCode::OK,
                    "Calendar authorization received. Return to Rexy for the result.",
                )
            }
        }),
    );
    announce(&url);
    let router = router.layer(axum::middleware::map_response(
        |mut response: axum::response::Response| async move {
            response.headers_mut().insert(
                "Cache-Control",
                axum::http::HeaderValue::from_static("no-store"),
            );
            response.headers_mut().insert(
                "Referrer-Policy",
                axum::http::HeaderValue::from_static("no-referrer"),
            );
            response
        },
    ));
    let server = tokio::spawn(async move { axum::serve(listener, router).await });
    let outcome = tokio::time::timeout(Duration::from_secs(180), receiver).await;
    server.abort();
    let code = outcome??.ok_or("Microsoft Calendar authorization was declined")?;
    let directory = directory.to_owned();
    let issuer = endpoints.issuer.to_owned();
    let graph = endpoints.graph.to_owned();
    tokio::task::spawn_blocking(move || {
        let endpoints = Endpoints {
            issuer: &issuer,
            graph: &graph,
        };
        let response = exchange(
            endpoints,
            &connection,
            &[
                ("grant_type", "authorization_code"),
                ("code", &code),
                ("code_verifier", &verifier),
                ("redirect_uri", &callback),
            ],
            None,
        )?;
        let credential = qualify(endpoints, &connection, response, None, None)?;
        credential.save(&directory)?;
        println!("Microsoft Calendar authorized for the configured Personal account.");
        Ok(())
    })
    .await?
}

impl Credential {
    pub(super) fn load(directory: &Path, connection: &Connection) -> Result<Self> {
        auth::require_private_directory(directory)?;
        let path = directory.join(CREDENTIALS);
        let metadata = path.symlink_metadata().map_err(|error| {
            if error.kind() == std::io::ErrorKind::NotFound {
                "Microsoft Calendar is configured but not signed in. Run `rexy-platform --state PATH sign-in-microsoft-calendar`".into()
            } else {
                Box::<dyn std::error::Error + Send + Sync>::from(error)
            }
        })?;
        if !metadata.is_file() || metadata.len() > 262_144 {
            return Err("Microsoft Calendar credentials must be a private regular file".into());
        }
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt as _;
            if metadata.permissions().mode() & 0o077 != 0 {
                return Err(
                    "Microsoft Calendar credentials must be readable only by the owner".into(),
                );
            }
        }
        let credential: Self = serde_json::from_reader(File::open(path)?.take(262_144))
            .map_err(|_| "Invalid Microsoft Calendar credentials")?;
        if credential.connection != connection.revision()?
            || credential.grant.is_empty()
            || credential.refresh.is_empty()
        {
            return Err("Sign in again for the configured Microsoft Calendar grant".into());
        }
        Ok(credential)
    }

    pub(super) fn save(&self, directory: &Path) -> Result<()> {
        auth::require_private_directory(directory)?;
        let mut file = tempfile::NamedTempFile::new_in(directory)?;
        serde_json::to_writer(&mut file, self)?;
        file.flush()?;
        file.as_file().sync_all()?;
        file.persist(directory.join(CREDENTIALS))?;
        #[cfg(unix)]
        File::open(directory)?.sync_all()?;
        Ok(())
    }

    pub(super) fn renew(
        &self,
        endpoints: Endpoints<'_>,
        connection: &Connection,
        deadline_ms: Option<i64>,
    ) -> Result<Self> {
        // A refresh can rotate the token. Allow time for the exchange, account check, and
        // calendar check before starting it on a deadline-bound worker.
        let renewal_budget = super::HTTP_TIMEOUT * 3;
        if super::super::request_timeout(deadline_ms, renewal_budget)? < renewal_budget {
            return Err(super::SourceError::Unavailable.into());
        }
        let response = exchange(
            endpoints,
            connection,
            &[
                ("grant_type", "refresh_token"),
                ("refresh_token", &self.refresh),
            ],
            deadline_ms,
        )?;
        qualify(endpoints, connection, response, Some(self), deadline_ms)
    }
}

fn endpoint(endpoints: Endpoints<'_>, connection: &Connection, action: &str) -> Result<Url> {
    Ok(Url::parse(&format!(
        "{}/{}/oauth2/v2.0/{action}",
        endpoints.issuer, connection.tenant
    ))?)
}

fn exchange(
    endpoints: Endpoints<'_>,
    connection: &Connection,
    parameters: &[(&str, &str)],
    deadline_ms: Option<i64>,
) -> Result<Response> {
    let mut form = parameters.to_vec();
    form.extend([("client_id", connection.client.as_str()), ("scope", SCOPE)]);
    let response: Response = super::request(
        super::agent()
            .post(endpoint(endpoints, connection, "token")?.as_str())
            .timeout(super::super::request_timeout(
                deadline_ms,
                super::HTTP_TIMEOUT,
            )?)
            .send_form(&form),
    )?;
    if !response.token_type.eq_ignore_ascii_case("bearer")
        || response.access_token.is_empty()
        || response.expires_in == 0
        || response.scope.as_deref().is_some_and(|scope| {
            ["Calendars.ReadWrite", "offline_access"]
                .iter()
                .any(|required| !granted(scope, required))
        })
    {
        return Err("Microsoft did not authorize the requested calendar access".into());
    }
    Ok(response)
}

/// Whether a space-separated scope list grants `name`, with or without a resource prefix.
fn granted(scope: &str, name: &str) -> bool {
    scope.split_ascii_whitespace().any(|value| {
        value
            .rsplit('/')
            .next()
            .is_some_and(|candidate| candidate.eq_ignore_ascii_case(name))
    })
}

#[derive(Deserialize)]
struct Identity {
    id: String,
    mail: Option<String>,
    #[serde(rename = "userPrincipalName")]
    principal: Option<String>,
}

#[derive(Deserialize)]
struct Calendar {
    id: String,
}

fn qualify(
    endpoints: Endpoints<'_>,
    connection: &Connection,
    response: Response,
    previous: Option<&Credential>,
    deadline_ms: Option<i64>,
) -> Result<Credential> {
    let client = super::agent();
    let bearer = format!("Bearer {}", response.access_token);
    let account: Identity = super::request(
        client
            .get(&format!("{}/me", endpoints.graph))
            .timeout(super::super::request_timeout(
                deadline_ms,
                super::HTTP_TIMEOUT,
            )?)
            .query("$select", "id,mail,userPrincipalName")
            .set("Authorization", &bearer)
            .call(),
    )?;
    if !account.id.eq_ignore_ascii_case(&connection.account)
        || ![account.mail, account.principal]
            .into_iter()
            .flatten()
            .any(|address| address.eq_ignore_ascii_case(&connection.mailbox))
    {
        return Err("Microsoft returned a different account than the configured mailbox".into());
    }
    let calendar: Calendar = super::request(
        client
            .get(&format!("{}/me/calendar", endpoints.graph))
            .timeout(super::super::request_timeout(
                deadline_ms,
                super::HTTP_TIMEOUT,
            )?)
            .query("$select", "id")
            .set("Prefer", r#"IdType="ImmutableId""#)
            .set("Authorization", &bearer)
            .call(),
    )?;
    if calendar.id.is_empty() || previous.is_some_and(|existing| existing.calendar != calendar.id) {
        return Err("Microsoft returned a different booking calendar".into());
    }
    let refresh = response
        .refresh_token
        .or_else(|| previous.map(|value| value.refresh.clone()))
        .filter(|value| !value.is_empty())
        .ok_or("Microsoft did not grant offline access")?;
    let valid_seconds = i64::try_from(response.expires_in)?;
    let lifetime = valid_seconds
        .checked_mul(1_000)
        .ok_or("Invalid token lifetime")?;
    let grant = previous.map_or_else(random, |value| Ok(value.grant.clone()))?;
    Ok(Credential {
        connection: connection.revision()?,
        grant,
        access: response.access_token,
        refresh,
        calendar: calendar.id,
        expires_at: now()
            .checked_add(lifetime)
            .ok_or("Invalid token lifetime")?,
    })
}

#[cfg(test)]
mod tests;
