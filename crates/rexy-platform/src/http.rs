use crate::{
    auth::{self, Credentials},
    capabilities::{self, Card, Draft, DRAFTS, EVENTS},
    checks,
    connections::{self, AccessDenied, InvalidRepository, Repository},
    data::{self, Input, Investigation, Job, Plan, Policy},
    decision::{Decider, Prediction},
    digest, discussions, feedback, improvements, now,
    sources::{Delivery, Effect, Event, Sources},
    work, worker, workflows, Result,
};
use axum::{
    body::Bytes,
    extract::{DefaultBodyLimit, Path, Request, State},
    http::{header, HeaderMap, HeaderValue, StatusCode},
    middleware::{self, Next},
    response::{
        sse::{Event as SseEvent, KeepAlive, Sse},
        Html, IntoResponse, Response,
    },
    routing::{get, post, put, MethodRouter},
    Json, Router,
};
use rusqlite::{params, Connection};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::{convert::Infallible, net::SocketAddr, path::PathBuf, sync::Arc, time::Duration};

pub struct App {
    pub state: PathBuf,
    pub membership_db: PathBuf,
    pub workspace: &'static str,
    pub seed: u64,
    pub operator: Option<Arc<auth::Operator>>,
    pub address: SocketAddr,
    pub sources: Sources,
    pub checks: Box<dyn checks::CheckSource>,
    pub github: checks::GitHubMode,
    pub credentials: Credentials,
    pub decider: Option<Decider>,
    pub responses: bool,
    pub worker: worker::Lifecycle,
    pub drafts: Arc<tokio::sync::Semaphore>,
}

impl App {
    fn db(&self) -> Result<Connection> {
        data::open(&self.state.join("connected.sqlite"))
    }
    fn origin(&self) -> String {
        format!("http://{}", self.address)
    }
    fn can_access(&self) -> Result<bool> {
        auth::workspace_member(
            &data::open(&self.membership_db)?,
            self.workspace,
            auth::OWNER,
        )
    }
    fn operator_session(&self, headers: &HeaderMap) -> bool {
        self.operator
            .as_ref()
            .is_none_or(|operator| operator.valid_session(field(headers, auth::OPERATOR_HEADER)))
    }
}

type Shared = Arc<App>;
type Api<T> = std::result::Result<T, ApiError>;

fn asset(content_type: &'static str, bytes: &'static [u8]) -> MethodRouter<Shared> {
    get(move || async move { ([(header::CONTENT_TYPE, content_type)], bytes) })
}

/// Static files the browser loads, served without a session so the sign-in page renders.
const ASSETS: &[(&str, &str, &[u8])] = &[
    (
        "/sign-in.js",
        "text/javascript",
        include_bytes!("../web/sign-in.js"),
    ),
    (
        "/appearance.js",
        "text/javascript",
        include_bytes!("../web/appearance.js"),
    ),
    (
        "/app.js",
        "text/javascript",
        include_bytes!("../web/app.js"),
    ),
    (
        "/navigation.js",
        "text/javascript",
        include_bytes!("../web/navigation.js"),
    ),
    ("/ui.js", "text/javascript", include_bytes!("../web/ui.js")),
    (
        "/calendar-card.js",
        "text/javascript",
        include_bytes!("../web/calendar-card.js"),
    ),
    (
        "/workspace-pages.js",
        "text/javascript",
        include_bytes!("../web/workspace-pages.js"),
    ),
    (
        "/source-explorer.js",
        "text/javascript",
        include_bytes!("../web/source-explorer.js"),
    ),
    (
        "/workflow-builder.js",
        "text/javascript",
        include_bytes!("../web/workflow-builder.js"),
    ),
    ("/style.css", "text/css", include_bytes!("../web/style.css")),
    (
        "/t-rex-white.svg",
        "image/svg+xml",
        include_bytes!("../web/t-rex-white.svg"),
    ),
    (
        "/t-rex-mark.svg",
        "image/svg+xml",
        include_bytes!("../web/t-rex-mark.svg"),
    ),
    (
        "/field-chart.webp",
        "image/webp",
        include_bytes!("../web/field-chart.webp"),
    ),
    (
        "/rexy-chart-desk.webp",
        "image/webp",
        include_bytes!("../web/rexy-chart-desk.webp"),
    ),
    (
        "/fonts/instrument-serif.ttf",
        "font/ttf",
        include_bytes!("../web/fonts/instrument-serif.ttf"),
    ),
    (
        "/fonts/dm-sans.ttf",
        "font/ttf",
        include_bytes!("../web/fonts/dm-sans.ttf"),
    ),
];

/// Pages reachable without an operator session.
const PUBLIC_PAGES: &[&str] = &["/", "/operator", "/operator/login"];

fn login_surface(path: &str) -> bool {
    PUBLIC_PAGES.contains(&path) || ASSETS.iter().any(|(asset, _, _)| *asset == path)
}

fn browser_routes() -> Router<Shared> {
    ASSETS.iter().fold(
        Router::new()
            .route(
                "/",
                get(|| async { Html(include_str!("../web/index.html")) }),
            )
            .route(
                "/operator",
                get(|| async { Html(include_str!("../web/sign-in.html")) }),
            ),
        |router, (path, content_type, bytes)| router.route(path, asset(content_type, bytes)),
    )
}

pub fn router(app: Shared) -> Router {
    browser_routes()
        .route("/operator/login", post(login))
        .route("/operator/logout", post(logout))
        .route("/draft", post(draft))
        .route("/chat", post(chat))
        .route("/meeting-brief", post(meeting_brief))
        .route("/book", post(book))
        .route("/investigate", post(investigate))
        .route("/workspaces", get(workspaces))
        .route("/discussions", get(recent_discussions))
        .route("/connections", get(workspace_connections))
        .route("/connections/github/grant", put(change_github_grant))
        .route("/checks/failed", post(failed_checks))
        .route("/checks/failed/{id}", get(saved_failed_checks))
        .route("/workflows", get(list_workflows))
        .route("/workflows/propose", post(propose_workflow))
        .route("/workflows/{id}", get(get_workflow).put(save_workflow))
        .route("/workflows/{id}/publish", post(publish_workflow))
        .route(
            "/workflows/{id}/runs",
            get(workflow_runs).post(start_workflow),
        )
        .route("/workflow-runs/{id}", get(workflow_run))
        .route("/workflow-runs/{id}/approve", post(approve_workflow))
        .route("/hooks/workflow/{id}", post(workflow_webhook))
        .route("/work/{key}", get(work_view))
        .route("/work/{key}/messages", post(follow_up))
        .route("/activity", get(activity))
        .route(
            "/improvements",
            get(improvement_review).post(improvement_action),
        )
        .route("/evaluation", get(evaluation_history))
        .route("/activity/{key}", get(receipt))
        .route("/activity/{key}/{action}", post(action))
        .route("/updates", get(updates))
        .route("/settings", get(settings).put(change_settings))
        .route("/events", post(event_api))
        .route("/hooks/fixture", post(webhook))
        .route("/demo/{name}", post(demo))
        .route("/schedules/{key}", put(schedule).delete(remove_schedule))
        .route("/feedback", post(feedback))
        .route("/preferences/{key}", put(preference))
        .layer(DefaultBodyLimit::max(16_384))
        .layer(middleware::from_fn_with_state(Arc::clone(&app), local_host))
        .layer(middleware::map_response(headers))
        .with_state(app)
}

pub fn readiness(workspaces: [Shared; 2]) -> Router {
    Router::new()
        .route("/readyz", get(ready))
        .layer(middleware::map_response(headers))
        .with_state(workspaces)
}

async fn ready(State([personal, shared]): State<[Shared; 2]>, headers: HeaderMap) -> Api<Response> {
    check_host(personal.address, &headers)?;
    let workers_ready = [personal.worker.is_ready(), shared.worker.is_ready()];
    let github_degraded =
        [personal.github, shared.github].map(|mode| mode == checks::GitHubMode::Degraded);
    Ok(readiness_response(workers_ready, github_degraded))
}

fn readiness_response(workers_ready: [bool; 2], github_degraded: [bool; 2]) -> Response {
    let (code, status) = if workers_ready.contains(&false) {
        (StatusCode::SERVICE_UNAVAILABLE, "not_ready")
    } else if github_degraded.contains(&true) {
        (StatusCode::OK, "degraded")
    } else {
        (StatusCode::OK, "ready")
    };
    (
        code,
        Json(json!({
            "status": status,
            "workers_ready": {"personal":workers_ready[0], "checkout":workers_ready[1]},
            "github_ci_degraded": {"personal":github_degraded[0], "checkout":github_degraded[1]}
        })),
    )
        .into_response()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn both_workers_are_required_but_github_is_optional() {
        for workers in [[false, true], [true, false], [false, false]] {
            assert_eq!(
                readiness_response(workers, [true, false]).status(),
                StatusCode::SERVICE_UNAVAILABLE
            );
        }
        assert_eq!(
            readiness_response([true, true], [true, false]).status(),
            StatusCode::OK
        );
    }
}

#[derive(Debug)]
struct ApiError(StatusCode, &'static str);
const INVALID: ApiError = ApiError(StatusCode::BAD_REQUEST, "Check the request fields.");
const DENIED: ApiError = ApiError(
    StatusCode::FORBIDDEN,
    "Request authority could not be confirmed.",
);
const SIGN_IN: ApiError = ApiError(StatusCode::UNAUTHORIZED, "Sign in to Rexy.");
const MISSING: ApiError = ApiError(StatusCode::NOT_FOUND, "This item is unavailable.");
const CONFLICT: ApiError = ApiError(
    StatusCode::CONFLICT,
    "This request has changed. Refresh and try again.",
);
const UNAVAILABLE: ApiError = ApiError(
    StatusCode::SERVICE_UNAVAILABLE,
    "Connected sources are unavailable. Try again.",
);

impl From<Box<dyn std::error::Error + Send + Sync>> for ApiError {
    fn from(error: Box<dyn std::error::Error + Send + Sync>) -> Self {
        if error.is::<data::Collision>() {
            return CONFLICT;
        }
        if error.is::<workflows::Conflict>() {
            return CONFLICT;
        }
        if error.is::<workflows::Missing>() {
            return MISSING;
        }
        if let Some(error) = error.downcast_ref::<workflows::Invalid>() {
            return Self(StatusCode::BAD_REQUEST, error.0);
        }
        if error.is::<AccessDenied>() {
            return DENIED;
        }
        if error.is::<InvalidRepository>() {
            return INVALID;
        }
        if error.is::<crate::sources::SourceError>() {
            return UNAVAILABLE;
        }
        eprintln!("Platform request: {error}");
        Self(
            StatusCode::INTERNAL_SERVER_ERROR,
            "The request could not be saved or read.",
        )
    }
}

impl From<rusqlite::Error> for ApiError {
    fn from(value: rusqlite::Error) -> Self {
        Self::from(Box::new(value) as Box<dyn std::error::Error + Send + Sync>)
    }
}

impl IntoResponse for ApiError {
    fn into_response(self) -> Response {
        (self.0, Json(json!({"error":self.1}))).into_response()
    }
}

fn check_host(address: SocketAddr, headers: &HeaderMap) -> Api<()> {
    let local = format!("localhost:{}", address.port());
    let address = address.to_string();
    let host = field(headers, header::HOST);
    if host != Some(address.as_str()) && host != Some(local.as_str()) {
        return Err(DENIED);
    }
    Ok(())
}

async fn local_host(State(app): State<Shared>, request: Request, next: Next) -> Api<Response> {
    check_host(app.address, request.headers())?;
    if !app.can_access()? {
        return Err(DENIED);
    }
    let path = request.uri().path();
    let public = login_surface(path);
    let machine_route = matches!(path, "/events" | "/hooks/fixture")
        || path.starts_with("/schedules/")
        || path.starts_with("/hooks/workflow/");
    if !public && !machine_route && !app.operator_session(request.headers()) {
        return Err(SIGN_IN);
    }
    Ok(next.run(request).await)
}

#[derive(Deserialize)]
struct SignIn {
    key: String,
}

async fn login(
    State(app): State<Shared>,
    headers: HeaderMap,
    Json(input): Json<SignIn>,
) -> Api<Json<Value>> {
    local_write(&headers)?;
    let operator = app.operator.as_ref().ok_or(DENIED)?;
    let session = operator.sign_in(&input.key)?.ok_or(DENIED)?;
    Ok(Json(json!({"session":session})))
}

async fn logout(State(app): State<Shared>, headers: HeaderMap) -> Api<StatusCode> {
    local_write(&headers)?;
    if let Some(operator) = &app.operator {
        operator.sign_out(field(&headers, auth::OPERATOR_HEADER));
    }
    Ok(StatusCode::NO_CONTENT)
}

async fn headers(mut response: Response) -> Response {
    let headers = response.headers_mut();
    headers.insert(header::CACHE_CONTROL, HeaderValue::from_static("no-store"));
    headers.insert(
        header::X_CONTENT_TYPE_OPTIONS,
        HeaderValue::from_static("nosniff"),
    );
    headers.insert(
        header::REFERRER_POLICY,
        HeaderValue::from_static("no-referrer"),
    );
    headers.insert(header::CONTENT_SECURITY_POLICY,HeaderValue::from_static(
        "default-src 'self'; script-src 'self'; style-src 'self'; object-src 'none'; frame-ancestors 'none'; base-uri 'none'; form-action 'self'"
    ));
    response
}

fn field(headers: &HeaderMap, name: impl axum::http::header::AsHeaderName) -> Option<&str> {
    headers.get(name)?.to_str().ok()
}

fn local_write(headers: &HeaderMap) -> Api<()> {
    let host = field(headers, header::HOST);
    let origin = field(headers, header::ORIGIN).and_then(|origin| origin.strip_prefix("http://"));
    if host.is_some() && host == origin && !headers.contains_key(header::AUTHORIZATION) {
        Ok(())
    } else {
        Err(DENIED)
    }
}

fn machine(headers: &HeaderMap, app: &App) -> Api<()> {
    let token =
        field(headers, header::AUTHORIZATION).and_then(|value| value.strip_prefix("Bearer "));
    if token.is_some_and(|token| app.credentials.api_allowed(token)) {
        Ok(())
    } else {
        Err(DENIED)
    }
}

fn key(value: &str) -> bool {
    !value.is_empty()
        && value.len() <= 100
        && value
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || b"-_".contains(&byte))
}

async fn blocking<T: Send + 'static>(run: impl FnOnce() -> Api<T> + Send + 'static) -> Api<T> {
    tokio::task::spawn_blocking(run)
        .await
        .map_err(|_| ApiError(StatusCode::INTERNAL_SERVER_ERROR, "Request interrupted."))?
}

#[derive(Serialize)]
struct Preview {
    revision: u32,
    card: Option<Card>,
    capability: Option<&'static str>,
    candidates: Vec<&'static str>,
    decision: Option<Prediction>,
    refine: bool,
}

async fn draft(
    State(app): State<Shared>,
    headers: HeaderMap,
    Json(input): Json<Draft>,
) -> Api<Json<Preview>> {
    local_write(&headers)?;
    if !key(&input.id)
        || input.text.len() > 2000
        || input
            .capability
            .as_ref()
            .is_some_and(|id| !DRAFTS.iter().any(|cap| cap.id == id))
    {
        return Err(INVALID);
    }
    let permit = Arc::clone(&app.drafts)
        .try_acquire_owned()
        .map_err(|_| ApiError(StatusCode::TOO_MANY_REQUESTS, "Draft preview is busy."))?;
    blocking(move || {
        let _permit = permit;
        preview(&app, &input).map(Json)
    })
    .await
}

fn preview(app: &App, input: &Draft) -> Api<Preview> {
    let db = app.db()?;
    let revision = db.query_row("INSERT INTO draft_heads VALUES (?1,?2)
        ON CONFLICT(draft) DO UPDATE SET revision=max(revision,excluded.revision) RETURNING revision",
        params![input.id,input.revision],|row| row.get::<_,u32>(0))?;
    if input.revision < revision {
        return Err(CONFLICT);
    }
    let ranked = feedback::accepted(&db)?;
    let context = capabilities::DraftContext {
        sources: &app.sources,
        db: &db,
        checks_available: app.checks.available(),
    };
    let (_, active) = improvements::active(&db)?;
    let routing = capabilities::Routing::from_revision(&active);
    let workflow_draft = input.capability.is_none() && workflows::asks_for_draft(&input.text);
    let route = if workflow_draft {
        capabilities::DraftRoute::default()
    } else {
        capabilities::route_draft(input, &context, app.decider.as_ref(), &ranked, routing)?
    };
    let mut db = db;
    let tx = db.transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)?;
    let head = tx.query_row(
        "SELECT revision FROM draft_heads WHERE draft=?1",
        [&input.id],
        |row| row.get::<_, u32>(0),
    )?;
    if input.revision != head {
        return Err(CONFLICT);
    }
    feedback::show(&tx, &input.id, input.revision, &route)?;
    let refine = !workflow_draft
        && !input.refine
        && (input.capability.is_none() || route.chosen == Some("calendar.availability"))
        && !input.text.trim().is_empty()
        && app.decider.as_ref().is_some_and(Decider::accepts_drafts);
    tx.commit()?;
    Ok(Preview::from_route(input.revision, route, refine))
}

impl Preview {
    fn from_route(revision: u32, route: capabilities::DraftRoute, refine: bool) -> Self {
        Self {
            revision,
            card: route.card,
            capability: route.chosen,
            candidates: route.candidates,
            decision: route.prediction,
            refine,
        }
    }
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Chat {
    id: String,
    text: String,
    attendee: Option<String>,
    calendar: Option<crate::calendar::CalendarContext>,
    #[serde(default)]
    revision: u32,
    #[serde(default)]
    workflow: bool,
}

impl Chat {
    fn validate(&self) -> Api<()> {
        if !key(&self.id) || self.text.trim().is_empty() || self.text.len() > 2000 {
            return Err(INVALID);
        }
        Ok(())
    }

    fn route(&self, app: &App, db: &Connection) -> Api<capabilities::DraftRoute> {
        let context = capabilities::DraftContext {
            sources: &app.sources,
            db,
            checks_available: app.checks.available(),
        };
        let draft = Draft {
            id: self.id.clone(),
            revision: self.revision,
            text: self.text.clone(),
            attendee: self.attendee.clone(),
            capability: None,
            refine: false,
            calendar: self.calendar.clone(),
        };
        let result = capabilities::route_message(&draft, &context, app.decider.as_ref())?;
        if !app.can_access()? {
            return Err(DENIED);
        }
        Ok(result)
    }
}

fn accepted(job: Job) -> Response {
    (StatusCode::ACCEPTED, Json(job)).into_response()
}

async fn chat(
    State(app): State<Shared>,
    headers: HeaderMap,
    Json(input): Json<Chat>,
) -> Api<Response> {
    local_write(&headers)?;
    input.validate()?;
    blocking(move || submit_chat(&app, &input)).await
}

fn submit_chat(app: &App, input: &Chat) -> Api<Response> {
    let db = app.db()?;
    // Existing clients that explicitly request a proposal use the proposal namespace.
    // Inferred routes share the chat request ID so a replay cannot change jobs.
    let prefix = if input.workflow { "workflow" } else { "chat" };
    let key = format!("{prefix}-{}", input.id);
    let enqueue = |capability: &str, title: &str| {
        data::enqueue(&db, &key, capability, title, Input::Chat(&input.text))
            .map(accepted)
            .map_err(ApiError::from)
    };
    if let Some(saved) = data::job(&db, &key)? {
        if let Some(plan) = saved.plan.as_ref().filter(|_| saved.is_investigation()) {
            return if plan.request.as_deref() == Some(input.text.as_str()) {
                Ok(accepted(saved))
            } else {
                Err(CONFLICT)
            };
        }
        return enqueue(&saved.capability, &saved.title);
    }
    if input.workflow || workflows::asks_for_draft(&input.text) {
        if !input.workflow && app.workspace == auth::PERSONAL_WORKSPACE {
            return Ok(Json(json!({"choose_workflow_workspace": true})).into_response());
        }
        return enqueue(workflows::PROPOSE, "Workflow draft");
    }
    let route = input.route(app, &db)?;
    if route.card.is_none() {
        return enqueue("chat.respond", "Chat");
    }
    if let Some(Card::Investigation {
        scope: Some(scope),
        sources,
    }) = &route.card
    {
        let policy = data::policy(&db)?;
        if policy.auto_investigate
            && !sources.is_empty()
            && sources.iter().all(|source| source.fresh)
        {
            if !capabilities::authorize_scope(&app.sources, scope)? {
                return Err(DENIED);
            }
            return queue_investigation(&db, &input.id, scope, &policy, true, Some(&input.text))
                .map(accepted);
        }
    }
    Ok(Json(Preview::from_route(input.revision, route, false)).into_response())
}

async fn meeting_brief(
    State(app): State<Shared>,
    headers: HeaderMap,
    Json(input): Json<crate::brief::Request>,
) -> Api<(StatusCode, Json<Job>)> {
    local_write(&headers)?;
    if !key(&input.id)
        || !key(&input.event)
        || input.text.trim().is_empty()
        || input.text.len() > 2000
        || crate::calendar::date(&input.date).is_none()
        || !crate::calendar::valid_zone(&input.time_zone)
    {
        return Err(INVALID);
    }
    let job = data::enqueue(
        &app.db()?,
        &format!("brief-{}", input.id),
        crate::brief::PREPARE,
        "Meeting brief",
        Input::MeetingBrief(&input),
    )?;
    Ok((StatusCode::ACCEPTED, Json(job)))
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Booking {
    id: String,
    person: Option<String>,
    slot: Option<String>,
    slots: Option<Vec<String>>,
    time_zone: Option<String>,
    kind: Option<crate::sources::CalendarKind>,
    receipt: Option<crate::calendar::BookingReceipt>,
}

impl Booking {
    fn effect(self) -> Api<(String, Effect)> {
        if !key(&self.id) || self.person.as_deref().is_some_and(|person| !key(person)) {
            return Err(INVALID);
        }
        let effect = match (self.slot, self.slots, self.time_zone) {
            (Some(slot), None, None) if key(&slot) && self.kind.is_none() => Effect::Book {
                person: self.person.ok_or(INVALID)?,
                slot,
            },
            (None, Some(mut slots), Some(time_zone))
                if !slots.is_empty()
                    && slots.len() <= crate::calendar::MAX_DAYS
                    && slots.iter().all(|slot| key(slot))
                    && crate::calendar::valid_zone(&time_zone) =>
            {
                slots.sort_unstable();
                if slots.windows(2).any(|pair| pair[0] == pair[1]) {
                    return Err(INVALID);
                }
                Effect::BookEvent {
                    person: self
                        .person
                        .unwrap_or_else(|| crate::sources::CALENDAR_OWNER.to_owned()),
                    slots,
                    time_zone,
                    kind: self.kind,
                }
            }
            _ => return Err(INVALID),
        };
        Ok((self.id, effect))
    }
}

async fn book(
    State(app): State<Shared>,
    headers: HeaderMap,
    Json(mut input): Json<Booking>,
) -> Api<(StatusCode, Json<Job>)> {
    local_write(&headers)?;
    let mut receipt = input.receipt.take();
    let (id, effect) = input.effect()?;
    if receipt
        .as_mut()
        .is_some_and(|receipt| !receipt.matches(&effect))
    {
        return Err(INVALID);
    }
    let db = app.db()?;
    let mut plan = Plan::new(
        "confirmed",
        &data::policy(&db)?,
        "Book the selected dates and times.",
    )?;
    let capability = effect.capability();
    plan.effects.push(effect);
    plan.booking = receipt;
    let job = data::enqueue(
        &db,
        &format!("booking-{id}"),
        capability,
        "Meeting booking",
        Input::Plan(&plan),
    )?;
    Ok((StatusCode::ACCEPTED, Json(job)))
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Start {
    id: String,
    scope: Investigation,
    request: Option<String>,
}

async fn investigate(
    State(app): State<Shared>,
    headers: HeaderMap,
    Json(input): Json<Start>,
) -> Api<(StatusCode, Json<Job>)> {
    local_write(&headers)?;
    if !key(&input.id)
        || input.scope.services.len() > 8
        || input
            .request
            .as_ref()
            .is_some_and(|request| request.len() > 2000)
    {
        return Err(INVALID);
    }
    blocking(move || {
        if !capabilities::authorize_scope(&app.sources, &input.scope)? {
            return Err(DENIED);
        }
        let db = app.db()?;
        let job = queue_investigation(
            &db,
            &input.id,
            &input.scope,
            &data::policy(&db)?,
            false,
            input.request.as_deref(),
        )?;
        Ok((StatusCode::ACCEPTED, Json(job)))
    })
    .await
}

fn queue_investigation(
    db: &Connection,
    id: &str,
    scope: &Investigation,
    policy: &Policy,
    automatic: bool,
    request: Option<&str>,
) -> Api<Job> {
    let identity = digest(&serde_json::to_vec(&(id, scope)).map_err(|error| {
        ApiError::from(Box::new(error) as Box<dyn std::error::Error + Send + Sync>)
    })?);
    let job_key = if automatic {
        format!("chat-{id}")
    } else {
        format!("investigation-{identity}")
    };
    if let Some(saved) = data::job(db, &job_key)? {
        return if !automatic
            || saved.plan.as_ref().and_then(|plan| plan.request.as_deref()) == request
        {
            Ok(saved)
        } else {
            Err(CONFLICT)
        };
    }
    let mut plan = Plan::new(
        if automatic { "automatic" } else { "confirmed" },
        policy,
        "Read current telemetry for this team only.",
    )?;
    plan.investigation = Some(scope.clone());
    plan.request = request
        .filter(|text| !text.trim().is_empty())
        .map(str::to_owned);
    let job = data::enqueue(
        db,
        &job_key,
        "telemetry.investigate",
        "Rexy investigation",
        Input::Plan(&plan),
    )?;
    if automatic && job.plan.as_ref().and_then(|plan| plan.request.as_deref()) != request {
        return Err(CONFLICT);
    }
    Ok(job)
}

async fn work_view(State(app): State<Shared>, Path(id): Path<String>) -> Api<Json<work::View>> {
    blocking(move || {
        let db = app.db()?;
        let job = data::job(&db, &id)?.ok_or(MISSING)?;
        if !job.is_discussion() {
            return Err(MISSING);
        }
        let store = discussion_store(&app)?;
        Ok(Json(work::view(&db, &store, &job)?))
    })
    .await
}

async fn workspaces(State(app): State<Shared>) -> Api<Json<Value>> {
    let db = data::open(&app.membership_db)?;
    let mut workspaces = Vec::new();
    for (id, name, path) in [
        (auth::PERSONAL_WORKSPACE, "Personal", "/"),
        (
            auth::SHARED_WORKSPACE,
            "Checkout Engineering",
            auth::SHARED_PATH,
        ),
    ] {
        if auth::workspace_member(&db, id, auth::OWNER)? {
            workspaces.push(json!({"name":name,"path":path}));
        }
    }
    Ok(Json(
        json!({"profile":"Local operator","workspaces":workspaces,"can_sign_out":app.operator.is_some()}),
    ))
}

fn discussion_store(app: &App) -> Api<harness_store::Store> {
    harness_store::Store::open(app.state.join("connected-harness.sqlite")).map_err(|error| {
        ApiError::from(Box::new(error) as Box<dyn std::error::Error + Send + Sync>)
    })
}

async fn recent_discussions(State(app): State<Shared>) -> Api<Json<Vec<discussions::Discussion>>> {
    blocking(move || {
        let db = app.db()?;
        let store = discussion_store(&app)?;
        Ok(Json(discussions::recent(&db, &store, 80)?))
    })
    .await
}

async fn workspace_connections(State(app): State<Shared>) -> Api<Json<connections::View>> {
    Ok(Json(connection_view(&app, &app.db()?)?))
}

fn connection_view(app: &App, db: &Connection) -> Result<connections::View> {
    let mut view = connections::view(db)?;
    view.available = app.checks.available();
    for grant in &mut view.resources {
        grant.available = app.checks.has_connection(&grant.connection);
    }
    Ok(view)
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct GitHubGrant {
    repository: String,
    #[serde(default)]
    connection: Option<String>,
    active: bool,
}

async fn change_github_grant(
    State(app): State<Shared>,
    headers: HeaderMap,
    Json(input): Json<GitHubGrant>,
) -> Api<Json<connections::View>> {
    local_write(&headers)?;
    let repository = Repository::parse(&input.repository).map_err(|_| INVALID)?;
    let db = app.db()?;
    connections::change_account_grant(
        &db,
        input.connection.as_deref().unwrap_or(connections::PRIMARY),
        &repository,
        input.active,
    )?;
    Ok(Json(connection_view(&app, &db)?))
}

async fn failed_checks(
    State(app): State<Shared>,
    headers: HeaderMap,
    Json(input): Json<checks::Request>,
) -> Api<Json<checks::View>> {
    local_write(&headers)?;
    if input.branch.as_ref().is_some_and(|branch| {
        branch.is_empty() || branch.len() > 255 || branch.chars().any(char::is_control)
    }) {
        return Err(INVALID);
    }
    blocking(move || {
        let value = checks::read(&mut app.db()?, input, app.checks.as_ref())?;
        if !app.operator_session(&headers) {
            return Err(SIGN_IN);
        }
        if !app.can_access()? {
            return Err(DENIED);
        }
        Ok(Json(value))
    })
    .await
}

async fn saved_failed_checks(
    State(app): State<Shared>,
    headers: HeaderMap,
    Path(id): Path<String>,
) -> Api<Json<checks::View>> {
    blocking(move || {
        let result = checks::saved(&app.db()?, &id, app.checks.as_ref())?.ok_or(MISSING)?;
        if !app.operator_session(&headers) {
            return Err(SIGN_IN);
        }
        if !app.can_access()? {
            return Err(DENIED);
        }
        Ok(Json(result))
    })
    .await
}

async fn list_workflows(State(app): State<Shared>) -> Api<Json<Vec<workflows::Workflow>>> {
    Ok(Json(workflows::list(&app.db()?)?))
}

async fn propose_workflow(
    State(app): State<Shared>,
    headers: HeaderMap,
    Json(input): Json<Chat>,
) -> Api<(StatusCode, Json<Job>)> {
    local_write(&headers)?;
    let text = input.text.trim();
    if !key(&input.id) || text.is_empty() || text.len() > 2000 {
        return Err(INVALID);
    }
    let job = data::enqueue(
        &app.db()?,
        &format!("workflow-{}", input.id),
        workflows::PROPOSE,
        "Workflow draft",
        Input::Chat(text),
    )?;
    Ok((StatusCode::ACCEPTED, Json(job)))
}

async fn get_workflow(
    State(app): State<Shared>,
    Path(id): Path<String>,
) -> Api<Json<workflows::Workflow>> {
    Ok(Json(workflows::get(&app.db()?, &id)?.ok_or(MISSING)?))
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct EditWorkflow {
    revision: u32,
    definition: workflows::Definition,
}

async fn save_workflow(
    State(app): State<Shared>,
    headers: HeaderMap,
    Path(id): Path<String>,
    Json(input): Json<EditWorkflow>,
) -> Api<Json<workflows::Workflow>> {
    local_write(&headers)?;
    Ok(Json(workflows::edit(
        &mut app.db()?,
        &id,
        input.revision,
        &input.definition,
    )?))
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct PublishWorkflow {
    revision: u32,
}

async fn publish_workflow(
    State(app): State<Shared>,
    headers: HeaderMap,
    Path(id): Path<String>,
    Json(input): Json<PublishWorkflow>,
) -> Api<Json<workflows::Workflow>> {
    local_write(&headers)?;
    if !app.checks.available() {
        return Err(UNAVAILABLE);
    }
    blocking(move || {
        let result = workflows::publish(
            &mut app.db()?,
            &id,
            input.revision,
            app.workspace,
            app.checks.as_ref(),
            || Ok(app.operator_session(&headers) && app.can_access()?),
        )?;
        Ok(Json(result))
    })
    .await
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct StartWorkflow {
    mode: workflows::RunMode,
    revision: u32,
}

async fn start_workflow(
    State(app): State<Shared>,
    headers: HeaderMap,
    Path(id): Path<String>,
    Json(input): Json<StartWorkflow>,
) -> Api<(StatusCode, Json<workflows::Run>)> {
    local_write(&headers)?;
    if !app.checks.available() {
        return Err(UNAVAILABLE);
    }
    Ok((
        StatusCode::ACCEPTED,
        Json(workflows::begin(
            &mut app.db()?,
            &id,
            app.workspace,
            input.mode,
            input.revision,
        )?),
    ))
}

async fn workflow_runs(
    State(app): State<Shared>,
    Path(id): Path<String>,
) -> Api<Json<Vec<workflows::RunReceipt>>> {
    Ok(Json(workflows::recent_runs(&app.db()?, &id)?))
}

async fn workflow_run(
    State(app): State<Shared>,
    headers: HeaderMap,
    Path(id): Path<String>,
) -> Api<Json<workflows::Run>> {
    blocking(move || {
        let result = workflows::inspect(&app.db()?, &id, app.checks.as_ref())?.ok_or(MISSING)?;
        if !app.operator_session(&headers) {
            return Err(SIGN_IN);
        }
        if !app.can_access()? {
            return Err(DENIED);
        }
        Ok(Json(result))
    })
    .await
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct ApproveWorkflow {
    step: String,
}

async fn approve_workflow(
    State(app): State<Shared>,
    headers: HeaderMap,
    Path(id): Path<String>,
    Json(input): Json<ApproveWorkflow>,
) -> Api<StatusCode> {
    local_write(&headers)?;
    blocking(move || {
        workflows::approve(
            &mut app.db()?,
            &id,
            &input.step,
            app.checks.as_ref(),
            || Ok(app.operator_session(&headers) && app.can_access()?),
        )?;
        Ok(StatusCode::NO_CONTENT)
    })
    .await
}

async fn workflow_webhook(
    State(app): State<Shared>,
    headers: HeaderMap,
    Path(id): Path<String>,
    body: Bytes,
) -> Api<(StatusCode, Json<workflows::WebhookAccepted>)> {
    if body.len() > 8192 {
        return Err(INVALID);
    }
    let signature = field(&headers, "x-rexy-signature").ok_or(DENIED)?;
    if !auth::verifies(app.credentials.webhook(), signature, &body) {
        return Err(DENIED);
    }
    let input: workflows::WorkflowEvent = serde_json::from_slice(&body).map_err(|_| INVALID)?;
    if input.workflow != id {
        return Err(DENIED);
    }
    let accepted =
        workflows::webhook(&mut app.db()?, app.workspace, &input, &crate::digest(&body))?;
    Ok((StatusCode::ACCEPTED, Json(accepted)))
}

async fn follow_up(
    State(app): State<Shared>,
    headers: HeaderMap,
    Path(id): Path<String>,
    Json(input): Json<Chat>,
) -> Api<Response> {
    local_write(&headers)?;
    input.validate()?;
    blocking(move || {
        let mut db = app.db()?;
        let job = data::job(&db, &id)?.ok_or(MISSING)?;
        if work::submitted(&db, &id, &input.id)?.is_none() {
            if !work::can_submit(&db, &job)? {
                return Err(CONFLICT);
            }
            let route = input.route(&app, &db)?;
            if route.card.is_some() && work::submitted(&db, &id, &input.id)?.is_none() {
                let current = data::job(&db, &id)?.ok_or(MISSING)?;
                if !work::can_submit(&db, &current)? {
                    return Err(CONFLICT);
                }
                return Ok(Json(Preview::from_route(input.revision, route, false)).into_response());
            }
        }
        if !work::submit(&mut db, &job, &input.id, &input.text)? {
            return Err(CONFLICT);
        }
        Ok(accepted(data::job(&db, &id)?.ok_or(MISSING)?))
    })
    .await
}

#[derive(Serialize)]
struct ActivityItem {
    #[serde(flatten)]
    job: Job,
    #[serde(skip_serializing_if = "Option::is_none")]
    detail_html: Option<String>,
}

impl From<Job> for ActivityItem {
    fn from(job: Job) -> Self {
        let detail_html = (job.capability == "chat.respond" && job.status == "completed")
            .then(|| crate::markdown::render(&job.detail));
        Self { job, detail_html }
    }
}

fn activity_items(db: &Connection) -> Result<Vec<ActivityItem>> {
    Ok(data::jobs(db)?
        .into_iter()
        .map(ActivityItem::from)
        .collect())
}

async fn activity(State(app): State<Shared>) -> Api<Json<Vec<ActivityItem>>> {
    Ok(Json(activity_items(&app.db()?)?))
}

async fn receipt(State(app): State<Shared>, Path(id): Path<String>) -> Api<Json<ActivityItem>> {
    Ok(Json(data::job(&app.db()?, &id)?.ok_or(MISSING)?.into()))
}

async fn action(
    State(app): State<Shared>,
    headers: HeaderMap,
    Path((id, action)): Path<(String, String)>,
) -> Api<Json<Job>> {
    local_write(&headers)?;
    let result = change_action(&app, &id, &action)?;
    if result.status == "stopping" {
        let directory = app.state.clone();
        let job_key = result.key.clone();
        blocking(move || {
            let mut store = harness_store::Store::open(directory.join("connected-harness.sqlite"))
                .map_err(|error| {
                    ApiError::from(Box::new(error) as Box<dyn std::error::Error + Send + Sync>)
                })?;
            store
                .request_worker_pause(&job_key, now())
                .map_err(|error| {
                    ApiError::from(Box::new(error) as Box<dyn std::error::Error + Send + Sync>)
                })?;
            Ok(())
        })
        .await?;
    }
    Ok(Json(result))
}

fn change_action(app: &App, id: &str, action: &str) -> Api<Job> {
    let mut db = app.db()?;
    let tx = db.transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)?;
    let job = data::job(&tx, id)?.ok_or(MISSING)?;
    let changed = match action {
        "confirm" => data::transition(&tx, id, "needs_confirmation", "confirmed")?,
        "stop" if matches!(job.status.as_str(), "running" | "starting") => {
            data::transition(&tx, id, &job.status, "stopping")?
        }
        "stop"
            if job
                .plan
                .as_ref()
                .is_some_and(|plan| plan.investigation.is_some())
                && matches!(job.status.as_str(), "queued" | "confirmed") =>
        {
            work::stop(&tx, &job)?
        }
        "retry" if job.status == "needs_review" => {
            let count = tx.execute(
                "UPDATE effect_results SET state='checking' WHERE job=?1 AND state='unconfirmed'",
                [id],
            )?;
            count > 0 && data::transition(&tx, id, "needs_review", "confirmed")?
        }
        _ => false,
    };
    if !changed {
        return Err(CONFLICT);
    }
    let result = data::job(&tx, id)?.ok_or(MISSING)?;
    tx.commit()?;
    Ok(result)
}

async fn updates(
    State(app): State<Shared>,
    headers: HeaderMap,
) -> Sse<impl futures_util::Stream<Item = std::result::Result<SseEvent, Infallible>>> {
    let stream = futures_util::stream::unfold(
        (app, headers, String::new()),
        |(app, headers, mut previous)| async move {
            while !app.worker.is_stopping() {
                if !app.operator_session(&headers) || !matches!(app.can_access(), Ok(true)) {
                    return None;
                }
                let values = app
                    .db()
                    .and_then(|db| activity_items(&db))
                    .and_then(|jobs| Ok(serde_json::to_string(&jobs)?));
                if let Ok(current) = values {
                    if current != previous {
                        previous.clone_from(&current);
                        return Some((
                            Ok(SseEvent::default().data(current)),
                            (app, headers, previous),
                        ));
                    }
                }
                tokio::time::sleep(Duration::from_millis(300)).await;
            }
            None
        },
    );
    Sse::new(stream).keep_alive(KeepAlive::default())
}

fn accept(app: &App, source: &str, input: &Delivery) -> Api<(StatusCode, Json<Job>)> {
    if !key(&input.id) {
        return Err(INVALID);
    }
    let route = EVENTS
        .iter()
        .find(|route| route.event == input.event.kind())
        .ok_or(INVALID)?;
    let job = data::enqueue(
        &app.db()?,
        &format!("{source}-{}", input.id),
        route.id,
        route.title,
        Input::Event(&input.event),
    )?;
    Ok((StatusCode::ACCEPTED, Json(job)))
}

async fn webhook(
    State(app): State<Shared>,
    headers: HeaderMap,
    body: Bytes,
) -> Api<(StatusCode, Json<Job>)> {
    let signature = field(&headers, "x-rexy-signature").ok_or(DENIED)?;
    if !auth::verifies(app.credentials.webhook(), signature, &body) {
        return Err(DENIED);
    }
    let input = serde_json::from_slice(&body).map_err(|_| INVALID)?;
    accept(&app, "fixture", &input)
}

async fn event_api(
    State(app): State<Shared>,
    headers: HeaderMap,
    Json(input): Json<Delivery>,
) -> Api<(StatusCode, Json<Job>)> {
    machine(&headers, &app)?;
    accept(&app, "api", &input)
}

async fn demo(
    State(app): State<Shared>,
    headers: HeaderMap,
    Path(name): Path<String>,
) -> Api<(StatusCode, Json<Job>)> {
    local_write(&headers)?;
    blocking(move || {
        let event = app.sources.scenario(&name)?;
        let body = serde_json::to_string(&event).map_err(|_| INVALID)?;
        let signature = auth::sign(app.credentials.webhook(), body.as_bytes())?;
        let response = ureq::post(&format!("{}/hooks/fixture", app.origin()))
            .timeout(Duration::from_secs(2))
            .set("X-Rexy-Signature", &signature)
            .set("Content-Type", "application/json")
            .send_string(&body)
            .map_err(|_| UNAVAILABLE)?;
        let job: Value =
            serde_json::from_reader(response.into_reader()).map_err(|_| UNAVAILABLE)?;
        let id = job.get("key").and_then(Value::as_str).ok_or(UNAVAILABLE)?;
        Ok((
            StatusCode::ACCEPTED,
            Json(data::job(&app.db()?, id)?.ok_or(MISSING)?),
        ))
    })
    .await
}

async fn settings(State(app): State<Shared>) -> Api<Json<Value>> {
    let db = app.db()?;
    Ok(Json(
        json!({"policy":data::policy(&db)?,"preferences":feedback::preferences(&db)?,
        "responses":app.responses,"decisions":app.decider.is_some(),
        "remote_drafts":app.decider.as_ref().is_some_and(Decider::accepts_drafts)}),
    ))
}

async fn change_settings(
    State(app): State<Shared>,
    headers: HeaderMap,
    Json(policy): Json<Policy>,
) -> Api<Json<Policy>> {
    local_write(&headers)?;
    data::set_policy(&app.db()?, &policy)?;
    Ok(Json(policy))
}

async fn improvement_review(State(app): State<Shared>) -> Api<Json<improvements::Review>> {
    if app.workspace == auth::PERSONAL_WORKSPACE {
        return Err(DENIED);
    }
    Ok(Json(improvements::review(&app.db()?, app.seed)?))
}

async fn evaluation_history(State(app): State<Shared>) -> Api<Json<Value>> {
    let directory = app.membership_db.parent().ok_or(INVALID)?;
    Ok(Json(crate::evaluation::history(directory)?))
}

async fn improvement_action(
    State(app): State<Shared>,
    headers: HeaderMap,
    Json(input): Json<improvements::Action>,
) -> Api<Json<improvements::Review>> {
    local_write(&headers)?;
    if app.workspace == auth::PERSONAL_WORKSPACE {
        return Err(DENIED);
    }
    let mut db = app.db()?;
    if !improvements::act(&mut db, app.seed, input)? {
        return Err(ApiError(
            StatusCode::CONFLICT,
            "Review the current revision and compare it again.",
        ));
    }
    Ok(Json(improvements::review(&db, app.seed)?))
}

async fn feedback(
    State(app): State<Shared>,
    headers: HeaderMap,
    Json(input): Json<feedback::Signal>,
) -> Api<StatusCode> {
    local_write(&headers)?;
    if !feedback::signal(&mut app.db()?, &input)? {
        return Err(INVALID);
    }
    Ok(StatusCode::NO_CONTENT)
}

async fn preference(
    State(app): State<Shared>,
    headers: HeaderMap,
    Path(id): Path<String>,
    Json(edit): Json<feedback::Edit>,
) -> Api<StatusCode> {
    local_write(&headers)?;
    if !feedback::edit(&app.db()?, &id, &edit)? {
        return Err(CONFLICT);
    }
    Ok(StatusCode::NO_CONTENT)
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Schedule {
    event: Event,
    interval_seconds: u32,
}

async fn schedule(
    State(app): State<Shared>,
    headers: HeaderMap,
    Path(id): Path<String>,
    Json(input): Json<Schedule>,
) -> Api<StatusCode> {
    machine(&headers, &app)?;
    if !key(&id) || !(5..=86_400).contains(&input.interval_seconds) {
        return Err(INVALID);
    }
    let db = app.db()?;
    let next_due = now() + i64::from(input.interval_seconds) * 1000;
    let event = serde_json::to_string(&input.event).map_err(|_| INVALID)?;
    db.execute("INSERT INTO schedules VALUES (?1,?2,?3,?4)
        ON CONFLICT(key) DO UPDATE SET event=excluded.event,interval_seconds=excluded.interval_seconds,next_due=excluded.next_due",
        params![id,event,input.interval_seconds,next_due])?;
    Ok(StatusCode::NO_CONTENT)
}

async fn remove_schedule(
    State(app): State<Shared>,
    headers: HeaderMap,
    Path(id): Path<String>,
) -> Api<StatusCode> {
    machine(&headers, &app)?;
    app.db()?
        .execute("DELETE FROM schedules WHERE key=?1", [&id])?;
    Ok(StatusCode::NO_CONTENT)
}
