use super::*;
use axum::{
    extract::{Query, State},
    http::{HeaderMap, StatusCode},
    routing::{get, post},
    Json, Router,
};
use serde_json::{json, Value};
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};

#[derive(Default)]
struct Fixture {
    writes: AtomicUsize,
    wrong_time: AtomicBool,
    event: Mutex<Option<Value>>,
}

#[tokio::test(flavor = "multi_thread")]
async fn a_lost_graph_response_reconciles_the_original_event_and_checks_the_scope() -> Result<()> {
    let fixture = Arc::new(Fixture::default());
    let router = Router::new()
        .route("/v1.0/me/calendar/getSchedule", post(get_schedule))
        .route(
            "/v1.0/me/calendars/test-calendar/calendarView",
            get(read_event),
        )
        .route(
            "/v1.0/me/calendars/test-calendar/events",
            post(create_event),
        )
        .with_state(Arc::clone(&fixture));
    let listener = crate::operations::listener(0).await?;
    let api = Url::parse(&format!("http://{}/v1.0", listener.local_addr()?))?;
    let server = tokio::spawn(async move { axum::serve(listener, router).await });
    let outcome = tokio::task::spawn_blocking(move || exercise(api, &fixture)).await;
    server.abort();
    outcome?
}

fn exercise(api: Url, fixture: &Fixture) -> Result<()> {
    let state = crate::operations::demo_state()?;
    let grant = "test-grant";
    let calendar = "test-calendar";
    let connection = Connection {
        tenant: "11111111-1111-1111-1111-111111111111".to_owned(),
        client: "22222222-2222-2222-2222-222222222222".to_owned(),
        account: "33333333-3333-3333-3333-333333333333".to_owned(),
        mailbox: "owner@example.test".to_owned(),
        contacts: BTreeMap::from([(
            "test-attendee".into(),
            Contact {
                name: "Test attendee".into(),
                address: "guest@example.test".into(),
                team: "Test".into(),
            },
        )]),
    };
    fs::write(
        state.path().join(CONFIGURATION),
        serde_json::to_vec(&connection)?,
    )?;
    let connection_revision = connection.revision()?;
    let backend = MicrosoftCalendar(Arc::new(Account {
        connection,
        connection_revision: connection_revision.clone(),
        api,
        issuer: "unused".to_owned(),
        client: agent(),
        directory: state.path().to_owned(),
        signing_key: "test-signing-key".to_owned(),
        calendar: calendar.to_owned(),
        grant: grant.to_owned(),
        unsaved: AtomicBool::new(false),
        credential: Mutex::new(oauth::Credential {
            connection: connection_revision,
            grant: grant.to_owned(),
            calendar: calendar.to_owned(),
            access: "test-access".to_owned(),
            refresh: "test-refresh".to_owned(),
            expires_at: i64::MAX,
        }),
    }));
    let mut sources = super::super::Sources::new("unused".to_owned(), "unused".to_owned());
    sources.select_microsoft_calendar(backend);
    let zone = "Europe/Stockholm";
    let person = "test-attendee";
    let today = jiff::Zoned::now().date();
    let week = today - today.weekday().to_monday_zero_offset().days() + 14.days();
    let slots = sources.calendar.availability(&Availability {
        week,
        person: Some(person),
        time_zone: zone,
        interval: None,
    })?;
    let first = slots.first().ok_or("Missing Graph availability")?;
    assert_eq!(first.date, week.to_string());
    assert_eq!(first.time, "09:00");
    let input = Apply {
        id: "original-request".to_owned(),
        effect: Effect::BookEvent {
            person: person.to_owned(),
            slots: vec![first.id.clone()],
            time_zone: zone.to_owned(),
            kind: None,
        },
    };

    let mut wrong_scope = input.clone();
    if let Effect::BookEvent { time_zone, .. } = &mut wrong_scope.effect {
        "UTC".clone_into(time_zone);
    }
    assert!(matches!(
        crate::worker::reconcile(&sources, &wrong_scope),
        Err(SourceError::Rejected(409))
    ));
    assert_eq!(fixture.writes.load(Ordering::SeqCst), 0);

    let proof = crate::worker::reconcile(&sources, &input)?;
    assert_eq!(proof.action_id, input.id);
    assert_eq!(proof.target, "provider-event-id");
    assert_eq!(proof.effect, input.effect);
    assert_eq!(crate::worker::reconcile(&sources, &input)?, proof);
    assert_eq!(fixture.writes.load(Ordering::SeqCst), 1);

    fixture.wrong_time.store(true, Ordering::SeqCst);
    assert!(matches!(
        crate::worker::reconcile(&sources, &input),
        Err(SourceError::Invalid)
    ));
    assert_eq!(fixture.writes.load(Ordering::SeqCst), 1);

    fs::remove_file(state.path().join(CONFIGURATION))?;
    assert!(matches!(
        crate::worker::reconcile(&sources, &input),
        Err(SourceError::Rejected(403))
    ));
    assert_eq!(fixture.writes.load(Ordering::SeqCst), 1);
    Ok(())
}

async fn get_schedule(
    headers: HeaderMap,
    Json(request): Json<Value>,
) -> std::result::Result<Json<Value>, StatusCode> {
    authorize(&headers)?;
    let invalid = |_| StatusCode::BAD_REQUEST;
    let start: DateTimeZone =
        serde_json::from_value(request["startTime"].clone()).map_err(invalid)?;
    let end: DateTimeZone = serde_json::from_value(request["endTime"].clone()).map_err(invalid)?;
    let start = start.instant().map_err(|_| StatusCode::BAD_REQUEST)?;
    let end = end.instant().map_err(|_| StatusCode::BAD_REQUEST)?;
    let count = usize::try_from((end.as_second() - start.as_second() + 1799) / 1800)
        .map_err(|_| StatusCode::BAD_REQUEST)?;
    assert_eq!(request["availabilityViewInterval"], 30);
    assert_eq!(
        request["schedules"],
        json!(["owner@example.test", "guest@example.test"])
    );
    let view = "0".repeat(count);
    Ok(Json(json!({"value":[
        {"scheduleId":"owner@example.test","availabilityView":view},
        {"scheduleId":"guest@example.test","availabilityView":view}
    ]})))
}

async fn read_event(
    State(fixture): State<Arc<Fixture>>,
    headers: HeaderMap,
    Query(query): Query<BTreeMap<String, String>>,
) -> std::result::Result<Json<Value>, StatusCode> {
    authorize(&headers)?;
    assert!(query
        .get("$select")
        .is_some_and(|value| value.contains("transactionId")));
    assert!(query
        .get("startDateTime")
        .is_some_and(|value| value.ends_with('Z')));
    let mut event = fixture
        .event
        .lock()
        .map_err(|_| StatusCode::INTERNAL_SERVER_ERROR)?
        .clone();
    if fixture.wrong_time.load(Ordering::SeqCst) {
        if let Some(event) = &mut event {
            event["end"]["dateTime"] = event["start"]["dateTime"].clone();
        }
    }
    Ok(Json(json!({"value":event.into_iter().collect::<Vec<_>>()})))
}

async fn create_event(
    State(fixture): State<Arc<Fixture>>,
    headers: HeaderMap,
    Json(mut event): Json<Value>,
) -> std::result::Result<StatusCode, StatusCode> {
    authorize(&headers)?;
    assert_eq!(event["transactionId"], "original-request");
    assert_eq!(event["start"]["timeZone"], "UTC");
    assert_eq!(
        event["attendees"][0]["emailAddress"]["address"],
        "guest@example.test"
    );
    fixture.writes.fetch_add(1, Ordering::SeqCst);
    event["id"] = json!("provider-event-id");
    event["changeKey"] = json!("provider-change-key");
    event["webLink"] = json!("https://outlook.office.com/calendar/item/provider-event-id");
    event["isCancelled"] = json!(false);
    event["isAllDay"] = json!(false);
    *fixture
        .event
        .lock()
        .map_err(|_| StatusCode::INTERNAL_SERVER_ERROR)? = Some(event);
    Ok(StatusCode::BAD_GATEWAY)
}

fn authorize(headers: &HeaderMap) -> std::result::Result<(), StatusCode> {
    if headers
        .get("Authorization")
        .is_some_and(|value| value == "Bearer test-access")
    {
        Ok(())
    } else {
        Err(StatusCode::UNAUTHORIZED)
    }
}
