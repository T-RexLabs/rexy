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
async fn scoped_calendar_reads_keep_graph_and_reject_an_expired_deadline() -> Result<()> {
    let reads = Arc::new(AtomicUsize::new(0));
    let counter = Arc::clone(&reads);
    let router = Router::new().route(
        "/v1.0/me/calendars/test-calendar/calendarView",
        get(move || async move {
            counter.fetch_add(1, Ordering::SeqCst);
            Json(json!({ "value": [] }))
        }),
    );
    let listener = crate::operations::listener(0).await?;
    let api = Url::parse(&format!("http://{}/v1.0", listener.local_addr()?))?;
    let server = tokio::spawn(async move { axum::serve(listener, router).await });
    let outcome = tokio::task::spawn_blocking(move || -> Result<()> {
        let state = crate::operations::demo_state()?;
        let mut sources = super::super::Sources::new("unused".to_owned(), "unused".to_owned());
        sources.select_microsoft_calendar(backend(api, &state)?);

        assert!(sources
            .before(now() + 5_000)
            .calendar
            .events(week(), "UTC")?
            .is_empty());
        assert!(sources
            .before(now() - 1)
            .calendar
            .events(week(), "UTC")
            .is_err());
        assert_eq!(reads.load(Ordering::SeqCst), 1);
        Ok(())
    })
    .await;
    server.abort();
    outcome?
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

/// A Monday in January 2090: always in the future for the booking-time check and outside any
/// daylight-saving transition, so the first Stockholm slot is 09:00 CET (08:00 UTC).
fn week() -> jiff::civil::Date {
    jiff::civil::date(2090, 1, 9)
}

fn backend(api: Url, state: &tempfile::TempDir) -> Result<MicrosoftCalendar> {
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
    Ok(MicrosoftCalendar::new(Account {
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
    }))
}

fn exercise(api: Url, fixture: &Fixture) -> Result<()> {
    let state = crate::operations::demo_state()?;
    let mut sources = super::super::Sources::new("unused".to_owned(), "unused".to_owned());
    sources.select_microsoft_calendar(backend(api, &state)?);
    let zone = "Europe/Stockholm";
    let person = "test-attendee";
    let week = week();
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

async fn serve(
    fixture: &Arc<Fixture>,
) -> Result<(Url, tokio::task::JoinHandle<std::io::Result<()>>)> {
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
        .with_state(Arc::clone(fixture));
    let listener = crate::operations::listener(0).await?;
    let api = Url::parse(&format!("http://{}/v1.0", listener.local_addr()?))?;
    Ok((
        api,
        tokio::spawn(async move { axum::serve(listener, router).await }),
    ))
}

fn existing_event(start: &str, end: &str) -> Value {
    json!({
        "id": "someone-elses-event", "subject": "Private", "isCancelled": false,
        "isAllDay": false, "attendees": [],
        "start": {"dateTime": start, "timeZone": "UTC"},
        "end": {"dateTime": end, "timeZone": "UTC"}
    })
}

#[tokio::test(flavor = "multi_thread")]
async fn an_event_on_the_owner_calendar_blocks_a_booking_that_free_busy_reports_as_free(
) -> Result<()> {
    let fixture = Arc::new(Fixture::default());
    let (api, server) = serve(&fixture).await?;
    let probe = Arc::clone(&fixture);
    let outcome = tokio::task::spawn_blocking(move || -> Result<()> {
        let state = crate::operations::demo_state()?;
        let backend = backend(api, &state)?;
        let slots = backend.availability(&Availability {
            week: week(),
            person: Some("test-attendee"),
            time_zone: "Europe/Stockholm",
            interval: None,
        })?;
        let first = slots.first().ok_or("Missing Graph availability")?;
        let input = Apply {
            id: "original-request".to_owned(),
            effect: Effect::BookEvent {
                person: "test-attendee".to_owned(),
                slots: vec![first.id.clone()],
                time_zone: "Europe/Stockholm".to_owned(),
                kind: None,
            },
        };
        // The slot is 08:00-08:30 UTC. getSchedule reports it free, but the calendar already
        // has an event overlapping it.
        *probe.event.lock().map_err(|_| "poisoned")? = Some(existing_event(
            "2090-01-09T08:15:00.0000000",
            "2090-01-09T08:45:00.0000000",
        ));
        assert!(matches!(
            backend.apply(&input),
            Err(SourceError::Rejected(409))
        ));
        assert_eq!(probe.writes.load(Ordering::SeqCst), 0);

        // An event that only touches the slot's edge does not block it.
        *probe.event.lock().map_err(|_| "poisoned")? = Some(existing_event(
            "2090-01-09T08:30:00.0000000",
            "2090-01-09T09:00:00.0000000",
        ));
        let _ = backend.apply(&input);
        assert_eq!(probe.writes.load(Ordering::SeqCst), 1);
        Ok(())
    })
    .await;
    server.abort();
    outcome?
}

#[test]
fn an_availability_interval_that_ends_before_it_starts_is_a_client_error() -> Result<()> {
    let state = crate::operations::demo_state()?;
    // Nothing listens here: a valid request would fail as unavailable, so a rejection proves
    // the interval was checked before any Graph call.
    let backend = backend(Url::parse("http://127.0.0.1:9/v1.0")?, &state)?;
    for (start, end) in [("10:00", "09:00"), ("10:00", "10:00")] {
        let interval = crate::sources::CalendarInterval {
            start: start.to_owned(),
            end: end.to_owned(),
        };
        let error = backend
            .availability(&Availability {
                week: week(),
                person: None,
                time_zone: "Europe/Stockholm",
                interval: Some(&interval),
            })
            .err()
            .ok_or("Accepted an empty interval")?;
        assert!(
            matches!(
                error.downcast_ref::<SourceError>(),
                Some(SourceError::Rejected(422))
            ),
            "{error}"
        );
    }
    Ok(())
}
