use super::*;
use crate::sources::microsoft::{Account, CONFIGURATION};
use axum::{extract::State, routing::post, Json};
use serde_json::{json, Value};
use std::collections::BTreeMap;

const TENANT: &str = "11111111-1111-1111-1111-111111111111";
const ACCOUNT: &str = "33333333-3333-3333-3333-333333333333";
const FULL_SCOPE: &str = "offline_access https://graph.microsoft.com/User.Read https://graph.microsoft.com/Calendars.ReadWrite";

/// A local stand-in for the identity platform token endpoint and the Graph identity reads.
struct Idp {
    token: Mutex<Value>,
    account: Mutex<Value>,
    calendar: Mutex<String>,
    forms: Mutex<Vec<BTreeMap<String, String>>>,
}

impl Idp {
    fn new() -> Arc<Self> {
        Arc::new(Self {
            token: Mutex::new(token("new-access", Some("rotated-refresh"), FULL_SCOPE)),
            account: Mutex::new(json!({
                "id": ACCOUNT,
                "mail": "owner@example.test",
                "userPrincipalName": "owner@example.test"
            })),
            calendar: Mutex::new("test-calendar".to_owned()),
            forms: Mutex::default(),
        })
    }

    fn respond(&self, token: Value) -> Result<()> {
        *self.token.lock().map_err(|_| "poisoned")? = token;
        Ok(())
    }

    fn requests(&self) -> Result<Vec<BTreeMap<String, String>>> {
        Ok(self.forms.lock().map_err(|_| "poisoned")?.clone())
    }
}

fn token(access: &str, refresh: Option<&str>, scope: &str) -> Value {
    let mut value = json!({
        "access_token": access, "token_type": "Bearer", "expires_in": 3600, "scope": scope
    });
    if let Some(refresh) = refresh {
        value["refresh_token"] = json!(refresh);
    }
    value
}

struct Stub {
    issuer: String,
    graph: String,
    task: tokio::task::JoinHandle<std::io::Result<()>>,
}

impl Stub {
    fn endpoints(&self) -> Endpoints<'_> {
        Endpoints {
            issuer: &self.issuer,
            graph: &self.graph,
        }
    }
}

impl Drop for Stub {
    fn drop(&mut self) {
        self.task.abort();
    }
}

async fn serve(idp: &Arc<Idp>) -> Result<Stub> {
    let router = Router::new()
        .route("/{tenant}/oauth2/v2.0/token", post(issue))
        .route("/v1.0/me", get(me))
        .route("/v1.0/me/calendar", get(calendar))
        .with_state(Arc::clone(idp));
    let listener = crate::operations::listener(0).await?;
    let base = format!("http://{}", listener.local_addr()?);
    let task = tokio::spawn(async move { axum::serve(listener, router).await });
    Ok(Stub {
        graph: format!("{base}/v1.0"),
        issuer: base,
        task,
    })
}

async fn issue(
    State(idp): State<Arc<Idp>>,
    body: String,
) -> std::result::Result<Json<Value>, StatusCode> {
    let form = url::form_urlencoded::parse(body.as_bytes())
        .into_owned()
        .collect();
    idp.forms
        .lock()
        .map_err(|_| StatusCode::INTERNAL_SERVER_ERROR)?
        .push(form);
    let token = idp
        .token
        .lock()
        .map_err(|_| StatusCode::INTERNAL_SERVER_ERROR)?
        .clone();
    Ok(Json(token))
}

async fn me(State(idp): State<Arc<Idp>>) -> std::result::Result<Json<Value>, StatusCode> {
    Ok(Json(
        idp.account
            .lock()
            .map_err(|_| StatusCode::INTERNAL_SERVER_ERROR)?
            .clone(),
    ))
}

async fn calendar(State(idp): State<Arc<Idp>>) -> std::result::Result<Json<Value>, StatusCode> {
    let id = idp
        .calendar
        .lock()
        .map_err(|_| StatusCode::INTERNAL_SERVER_ERROR)?
        .clone();
    Ok(Json(json!({ "id": id })))
}

fn connection() -> Connection {
    Connection {
        tenant: TENANT.to_owned(),
        client: "22222222-2222-2222-2222-222222222222".to_owned(),
        account: ACCOUNT.to_owned(),
        mailbox: "owner@example.test".to_owned(),
        contacts: BTreeMap::new(),
    }
}

fn configured() -> Result<(tempfile::TempDir, Connection)> {
    let state = crate::operations::demo_state()?;
    let connection = connection();
    std::fs::write(
        state.path().join(CONFIGURATION),
        serde_json::to_vec(&connection)?,
    )?;
    Ok((state, connection))
}

fn signed_in(connection: &Connection, expires_at: i64) -> Result<Credential> {
    Ok(Credential {
        connection: connection.revision()?,
        grant: "test-grant".to_owned(),
        calendar: "test-calendar".to_owned(),
        access: "old-access".to_owned(),
        refresh: "old-refresh".to_owned(),
        expires_at,
    })
}

async fn status(url: String) -> Result<u16> {
    tokio::task::spawn_blocking(
        move || match crate::sources::microsoft::agent().get(&url).call() {
            Ok(response) => Ok(response.status()),
            Err(ureq::Error::Status(status, _)) => Ok(status),
            Err(error) => Err(error.into()),
        },
    )
    .await?
}

fn parameter(url: &Url, name: &str) -> Result<String> {
    Ok(url
        .query_pairs()
        .find(|(key, _)| key == name)
        .ok_or("Missing authorization parameter")?
        .1
        .into_owned())
}

/// Runs the sign-in flow and sends each callback query in order. Returns the sign-in result and
/// the status of each callback.
async fn sign_in_through(
    stub: &Stub,
    directory: &Path,
    callbacks: &[&[(&str, &str)]],
) -> (Result<()>, Result<Vec<u16>>) {
    let (announce, announced) = oneshot::channel::<Url>();
    let flow = sign_in_with(directory, stub.endpoints(), |url| {
        let _ = announce.send(url.clone());
    });
    let driver = async {
        let url = announced.await?;
        let redirect = parameter(&url, "redirect_uri")?;
        let state = parameter(&url, "state")?;
        let port = Url::parse(&redirect)?
            .port()
            .ok_or("Missing callback port")?;
        let mut statuses = Vec::new();
        for query in callbacks {
            let mut target = Url::parse(&format!("http://127.0.0.1:{port}{CALLBACK}"))?;
            target
                .query_pairs_mut()
                .extend_pairs(query.iter().map(|&(key, value)| {
                    (
                        key,
                        if value == "{state}" {
                            state.as_str()
                        } else {
                            value
                        },
                    )
                }));
            statuses.push(status(target.to_string()).await?);
        }
        Ok(statuses)
    };
    tokio::join!(flow, driver)
}

#[tokio::test(flavor = "multi_thread")]
async fn a_callback_with_the_wrong_state_is_rejected_without_consuming_the_sign_in() -> Result<()> {
    let idp = Idp::new();
    let stub = serve(&idp).await?;
    let (state, _) = configured()?;
    let (outcome, statuses) = sign_in_through(
        &stub,
        state.path(),
        &[
            &[("state", "forged"), ("code", "attacker-code")],
            &[("state", "{state}"), ("code", "real-code")],
        ],
    )
    .await;
    assert_eq!(statuses?, [400, 200]);
    outcome?;
    let requests = idp.requests()?;
    assert_eq!(requests.len(), 1);
    assert_eq!(requests[0]["code"], "real-code");
    assert!(state.path().join(CREDENTIALS).is_file());
    Ok(())
}

#[tokio::test(flavor = "multi_thread")]
async fn declined_consent_stores_nothing_and_never_calls_the_token_endpoint() -> Result<()> {
    let idp = Idp::new();
    let stub = serve(&idp).await?;
    let (state, _) = configured()?;
    let (outcome, statuses) = sign_in_through(
        &stub,
        state.path(),
        &[&[("state", "{state}"), ("error", "access_denied")]],
    )
    .await;
    assert_eq!(statuses?, [200]);
    let error = outcome.err().ok_or("Declined consent was accepted")?;
    assert!(error.to_string().contains("declined"), "{error}");
    assert!(idp.requests()?.is_empty());
    assert!(!state.path().join(CREDENTIALS).exists());
    Ok(())
}

#[tokio::test(flavor = "multi_thread")]
async fn a_token_without_the_calendar_or_offline_scope_is_rejected() -> Result<()> {
    let idp = Idp::new();
    let stub = serve(&idp).await?;
    let (_state, connection) = configured()?;
    let previous = signed_in(&connection, 0)?;
    for scope in [
        "offline_access https://graph.microsoft.com/User.Read",
        "offline_access https://graph.microsoft.com/Calendars.Read",
        "https://graph.microsoft.com/User.Read https://graph.microsoft.com/Calendars.ReadWrite",
    ] {
        idp.respond(token("new-access", Some("rotated-refresh"), scope))?;
        let (previous, connection) = (&previous, &connection);
        let endpoints = stub.endpoints();
        let outcome = tokio::task::block_in_place(|| previous.renew(endpoints, connection, None));
        assert!(outcome.is_err(), "accepted scope {scope:?}");
    }
    idp.respond(token("new-access", Some("rotated-refresh"), FULL_SCOPE))?;
    let renewed =
        tokio::task::block_in_place(|| previous.renew(stub.endpoints(), &connection, None))?;
    assert_eq!(renewed.refresh, "rotated-refresh");
    Ok(())
}

#[tokio::test(flavor = "multi_thread")]
async fn a_refresh_for_a_different_account_mailbox_or_calendar_is_rejected() -> Result<()> {
    let idp = Idp::new();
    let stub = serve(&idp).await?;
    let (_state, connection) = configured()?;
    let previous = signed_in(&connection, 0)?;
    let cases = [
        json!({"id": "44444444-4444-4444-4444-444444444444",
               "mail": "owner@example.test", "userPrincipalName": "owner@example.test"}),
        json!({"id": ACCOUNT, "mail": "other@example.test",
               "userPrincipalName": "other@example.test"}),
    ];
    for account in cases {
        *idp.account.lock().map_err(|_| "poisoned")? = account;
        let outcome =
            tokio::task::block_in_place(|| previous.renew(stub.endpoints(), &connection, None));
        assert!(outcome.is_err());
    }
    *idp.account.lock().map_err(|_| "poisoned")? =
        json!({"id": ACCOUNT, "mail": "OWNER@example.test"});
    "other-calendar".clone_into(&mut *idp.calendar.lock().map_err(|_| "poisoned")?);
    assert!(
        tokio::task::block_in_place(|| previous.renew(stub.endpoints(), &connection, None))
            .is_err()
    );
    "test-calendar".clone_into(&mut *idp.calendar.lock().map_err(|_| "poisoned")?);
    assert!(
        tokio::task::block_in_place(|| previous.renew(stub.endpoints(), &connection, None)).is_ok()
    );
    Ok(())
}

fn account(
    stub: &Stub,
    state: &tempfile::TempDir,
    connection: Connection,
    credential: Credential,
) -> Result<Account> {
    Ok(Account {
        connection_revision: connection.revision()?,
        connection,
        directory: state.path().to_owned(),
        credential: Mutex::new(credential),
        client: crate::sources::microsoft::agent(),
        api: Url::parse(&stub.graph)?,
        issuer: stub.issuer.clone(),
        signing_key: "test-signing-key".to_owned(),
        calendar: "test-calendar".to_owned(),
        grant: "test-grant".to_owned(),
        unsaved: std::sync::atomic::AtomicBool::new(false),
    })
}

#[tokio::test(flavor = "multi_thread")]
async fn a_rotated_refresh_token_replaces_the_stored_one() -> Result<()> {
    let idp = Idp::new();
    let stub = serve(&idp).await?;
    let (state, connection) = configured()?;
    let credential = signed_in(&connection, 0)?;
    credential.save(state.path())?;
    let account = account(&stub, &state, connection, credential)?;
    let bearer =
        tokio::task::block_in_place(|| account.bearer(None)).map_err(|_| "Refresh failed")?;
    assert_eq!(bearer, "Bearer new-access");
    let stored = Credential::load(state.path(), &account.connection)?;
    assert_eq!(stored.refresh, "rotated-refresh");
    assert_eq!(stored.grant, "test-grant");
    assert_eq!(idp.requests()?[0]["refresh_token"], "old-refresh");
    Ok(())
}

#[tokio::test(flavor = "multi_thread")]
async fn a_rotated_token_survives_a_failed_save_and_is_saved_on_the_next_use() -> Result<()> {
    let idp = Idp::new();
    let stub = serve(&idp).await?;
    let (state, connection) = configured()?;
    let credential = signed_in(&connection, 0)?;
    credential.save(state.path())?;
    let account = account(&stub, &state, connection, credential)?;

    // A directory in the way makes the save fail after Microsoft has rotated the token.
    let path = state.path().join(CREDENTIALS);
    std::fs::remove_file(&path)?;
    std::fs::create_dir(&path)?;
    let bearer = tokio::task::block_in_place(|| account.bearer(None))
        .map_err(|_| "A valid renewed access token was discarded")?;
    assert_eq!(bearer, "Bearer new-access");
    assert_eq!(
        account.credential.lock().map_err(|_| "poisoned")?.refresh,
        "rotated-refresh"
    );

    std::fs::remove_dir(&path)?;
    tokio::task::block_in_place(|| account.bearer(None)).map_err(|_| "Second use failed")?;
    assert_eq!(idp.requests()?.len(), 1, "the token was exchanged twice");
    let stored = Credential::load(state.path(), &account.connection)?;
    assert_eq!(stored.refresh, "rotated-refresh");
    Ok(())
}

#[test]
fn a_configured_but_unsigned_connection_tells_the_operator_to_sign_in() -> Result<()> {
    let (state, connection) = configured()?;
    let error = Credential::load(state.path(), &connection)
        .err()
        .ok_or("Loaded credentials that do not exist")?;
    assert!(
        error.to_string().contains("sign-in-microsoft-calendar"),
        "{error}"
    );
    Ok(())
}
