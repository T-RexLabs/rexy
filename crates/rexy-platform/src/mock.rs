use crate::{
    calendar::{self, MAX_DAYS},
    sources::{
        Apply, Delivery, Effect, Event, Invite, Person, Presentation, Proof, Query, Scenario,
        Scope, Signal, Slot,
    },
    Result,
};
use axum::{
    extract::{Path, Request, State},
    http::StatusCode,
    middleware::{self, Next},
    response::Response,
    routing::{get, post},
    Json, Router,
};
use chrono::{Datelike as _, Days, NaiveDate, Weekday};
use fake::{
    faker::name::en::Name,
    rand::{rngs::StdRng, SeedableRng},
    Fake,
};
use rusqlite::{params, Connection, OptionalExtension as _, TransactionBehavior};
use serde_json::{json, Value};
use std::{
    path::{Path as FsPath, PathBuf},
    sync::Arc,
    time::Duration,
};

pub struct Mock {
    database: PathBuf,
    seed: u64,
    token: String,
    people: Vec<Person>,
    presentations: Vec<Presentation>,
}

pub fn router(database: PathBuf, seed: u64, token: String) -> Result<Router> {
    let db = open(&database)?;
    db.execute_batch("CREATE TABLE IF NOT EXISTS effects (
        id TEXT PRIMARY KEY, body TEXT NOT NULL, proof TEXT NOT NULL);
        CREATE TABLE IF NOT EXISTS slots (id TEXT PRIMARY KEY, person TEXT NOT NULL, action TEXT NOT NULL);
        CREATE TABLE IF NOT EXISTS notifications (action TEXT PRIMARY KEY, destination TEXT NOT NULL, message TEXT NOT NULL);
        CREATE TABLE IF NOT EXISTS invite_responses (id TEXT PRIMARY KEY, revision INTEGER NOT NULL, response TEXT NOT NULL);
        CREATE TABLE IF NOT EXISTS scenarios (id INTEGER PRIMARY KEY);
        CREATE TABLE IF NOT EXISTS faults (target TEXT PRIMARY KEY, mode TEXT NOT NULL);
        CREATE TABLE IF NOT EXISTS settings (seed TEXT NOT NULL UNIQUE);")?;
    db.execute(
        "INSERT OR IGNORE INTO settings(seed) SELECT ?1 WHERE NOT EXISTS (SELECT 1 FROM settings)",
        [seed.to_string()],
    )?;
    let saved: String = db.query_row("SELECT seed FROM settings", [], |row| row.get(0))?;
    if saved != seed.to_string() {
        return Err("The development state has a different seed. Run the dev reset or choose another state directory.".into());
    }
    let mock = Arc::new(Mock::new(database, seed, token));
    Ok(Router::new()
        .route("/v1/query", post(query))
        .route("/v1/actions", post(apply))
        .route("/v1/actions/{id}", get(proof))
        .route("/v1/scenario", post(scenario))
        .layer(middleware::from_fn_with_state(Arc::clone(&mock), authorize))
        .with_state(mock))
}

fn open(path: &FsPath) -> Result<Connection> {
    let db = Connection::open(path)?;
    db.busy_timeout(Duration::from_secs(2))?;
    Ok(db)
}

impl Mock {
    fn new(database: PathBuf, seed: u64, token: String) -> Self {
        let mut rng = StdRng::seed_from_u64(seed);
        let mut people = vec![
            person("jan-core", "Jan Lind", "Core Services"),
            person("jan-design", "Jan Berg", "Design"),
            person("mark", "Mark Olsen", "Core Services"),
            person("maya", "Maya Chen", "Design"),
        ];
        people.extend((0..12).map(|index| Person {
            id: format!("person-{seed}-{index}"),
            name: Name().fake_with_rng(&mut rng),
            team: "Operations".to_owned(),
        }));
        let presentations = presentations(seed);
        Self {
            database,
            seed,
            token,
            people,
            presentations,
        }
    }

    fn read(&self, query: Query) -> Result<Value> {
        let db = open(&self.database)?;
        match query {
            Query::People { name } => {
                let name = name.to_lowercase();
                let matches = self
                    .people
                    .iter()
                    .filter(|person| person.name.to_lowercase().starts_with(&name))
                    .take(8)
                    .collect::<Vec<_>>();
                Ok(json!(matches))
            }
            Query::Availability { person, week } => {
                if person
                    .as_ref()
                    .is_some_and(|id| !self.people.iter().any(|p| &p.id == id))
                {
                    return Err("Unknown attendee".into());
                }
                let slots = if let Some(week) = week {
                    let start = calendar::date(&week).ok_or("Invalid week date")?;
                    week_availability(&db, person.as_deref(), start)?
                } else {
                    availability(&db, person.as_deref())?
                };
                Ok(json!(slots))
            }
            Query::Invites { ids } => Ok(json!(ids
                .iter()
                .filter_map(|id| invite(&db, id))
                .collect::<Vec<_>>())),
            Query::Presentations { sender } => {
                let mut docs = self
                    .presentations
                    .iter()
                    .filter(|doc| {
                        sender
                            .as_ref()
                            .is_none_or(|sender| &doc.shared_by == sender)
                    })
                    .collect::<Vec<_>>();
                docs.sort_by_key(|doc| {
                    std::cmp::Reverse(
                        doc.last_opened
                            .as_ref()
                            .map_or(&doc.last_modified, |opened| opened.max(&doc.last_modified)),
                    )
                });
                Ok(json!(docs))
            }
            Query::Scope => Ok(json!(Scope {
                team: "Core Services".to_owned(),
                services: vec!["gateway".to_owned(), "search".to_owned()],
            })),
            Query::Signal {
                service,
                environment,
            } => Ok(json!(signal(&service, &environment)?)),
        }
    }
}

fn person(id: &str, name: &str, team: &str) -> Person {
    Person {
        id: id.to_owned(),
        name: name.to_owned(),
        team: team.to_owned(),
    }
}

fn presentations(seed: u64) -> Vec<Presentation> {
    [
        (
            "release",
            "Release readiness",
            "mark",
            "Workplace files",
            Some("2026-11-28"),
            "2026-11-12",
        ),
        (
            "roadmap",
            "Quarterly roadmap",
            "maya",
            "Workplace chat",
            Some("2026-11-26"),
            "2026-11-24",
        ),
        (
            "observability",
            "Observability overview",
            "mark",
            "Workplace chat",
            None,
            "2026-11-27",
        ),
    ]
    .into_iter()
    .map(
        |(id, title, shared_by, source, opened, modified)| Presentation {
            id: format!("{id}-{seed}"),
            title: title.to_owned(),
            shared_by: shared_by.to_owned(),
            source: source.to_owned(),
            last_opened: opened.map(str::to_owned),
            last_modified: modified.to_owned(),
        },
    )
    .collect()
}

fn availability(db: &Connection, person: Option<&str>) -> Result<Vec<Slot>> {
    let mut slots = Vec::new();
    let booked = reserved(db)?;
    for (id, date, time) in [
        ("mon-0930", "2026-11-30", "09:30"),
        ("mon-1100", "2026-11-30", "11:00"),
        ("tue-1400", "2026-12-01", "14:00"),
    ] {
        let (day, code) = slot_date_and_time(id).ok_or("Unknown time")?;
        if free(day, code, person, &booked) {
            slots.push(Slot {
                id: id.to_owned(),
                date: date.to_owned(),
                time: time.to_owned(),
            });
        }
    }
    Ok(slots)
}

const TIMES: &[(&str, &str)] = &[
    ("0930", "09:30"),
    ("1100", "11:00"),
    ("1130", "11:30"),
    ("1200", "12:00"),
    ("1230", "12:30"),
    ("1300", "13:00"),
    ("1400", "14:00"),
    ("1530", "15:30"),
];

fn slot_date_and_time(id: &str) -> Option<(NaiveDate, &str)> {
    match id {
        "mon-0930" => return Some((calendar::date("2026-11-30")?, "0930")),
        "mon-1100" => return Some((calendar::date("2026-11-30")?, "1100")),
        "tue-1400" => return Some((calendar::date("2026-12-01")?, "1400")),
        _ => {}
    }
    let (date, time) = id.split_at_checked(11)?;
    let date = calendar::date(date.strip_suffix('-')?)?;
    (time == "all-day" || TIMES.iter().any(|(code, _)| *code == time)).then_some((date, time))
}

fn reserved(db: &Connection) -> Result<Vec<(NaiveDate, String)>> {
    let mut query = db.prepare("SELECT id FROM slots")?;
    let rows = query.query_map([], |row| row.get::<_, String>(0))?;
    let booked = rows.collect::<rusqlite::Result<Vec<_>>>()?;
    Ok(booked
        .iter()
        .filter_map(|id| slot_date_and_time(id).map(|(date, time)| (date, time.to_owned())))
        .collect())
}

fn free(date: NaiveDate, time: &str, person: Option<&str>, booked: &[(NaiveDate, String)]) -> bool {
    let day = date.weekday();
    let busy = match (day, person) {
        (Weekday::Mon, Some("jan-core")) => Some("1100"),
        (Weekday::Mon, Some("jan-design")) => Some("0930"),
        (Weekday::Thu, Some("jan-design")) => Some("1200"),
        (Weekday::Wed, _) => Some("1230"),
        _ => None,
    };
    if busy.is_some_and(|busy| time == "all-day" || time == busy) {
        return false;
    }
    if time != "all-day" && matches!(day, Weekday::Sat | Weekday::Sun) {
        return false;
    }
    !booked.iter().any(|(reserved, period)| {
        *reserved == date && (time == "all-day" || period == "all-day" || period == time)
    })
}

fn week_availability(db: &Connection, person: Option<&str>, start: NaiveDate) -> Result<Vec<Slot>> {
    let booked = reserved(db)?;
    let mut slots = Vec::new();
    for offset in 0..7 {
        let day = start + Days::new(offset);
        for &(code, time) in TIMES.iter().chain([&("all-day", "all-day")]) {
            if free(day, code, person, &booked) {
                slots.push(Slot {
                    id: format!("{day}-{code}"),
                    date: day.to_string(),
                    time: time.to_owned(),
                });
            }
        }
    }
    Ok(slots)
}

fn reserve_event(db: &Connection, person: &str, slots: &[String], action: &str) -> Result<()> {
    if slots.is_empty() || slots.len() > MAX_DAYS {
        return Err("Invalid number of dates".into());
    }
    let booked = reserved(db)?;
    let mut days = std::collections::BTreeSet::new();
    for slot in slots {
        let (date, time) = slot_date_and_time(slot).ok_or("Unknown time")?;
        if !days.insert(date) || !free(date, time, Some(person), &booked) {
            return Err("A selected day or time is no longer available".into());
        }
    }
    for slot in slots {
        db.execute(
            "INSERT INTO slots(id,person,action) VALUES (?1,?2,?3)",
            params![slot, person, action],
        )?;
    }
    Ok(())
}

fn reserved_by(db: &Connection, person: &str, id: &str, slots: &[String]) -> Result<bool> {
    let mut statement =
        db.prepare("SELECT id FROM slots WHERE person=?1 AND action=?2 ORDER BY id")?;
    let actual = statement
        .query_map(params![person, id], |row| row.get::<_, String>(0))?
        .collect::<rusqlite::Result<Vec<_>>>()?;
    Ok(actual == slots && !actual.is_empty())
}

fn invite(db: &Connection, id: &str) -> Option<Invite> {
    let (title, recorded, recurring, stakeholder) = match id {
        "tech" => ("Internal tech meetup", true, true, false),
        "stakeholder" => ("Stakeholder review", false, false, true),
        _ => return None,
    };
    let saved = db
        .query_row(
            "SELECT revision,response FROM invite_responses WHERE id=?1",
            [id],
            |row| Ok((row.get::<_, u32>(0)?, row.get::<_, String>(1)?)),
        )
        .optional()
        .ok()?;
    let (revision, current_response) = saved.map_or((1, None), |(revision, response)| {
        (revision, serde_json::from_str(&response).ok())
    });
    Some(Invite {
        id: id.to_owned(),
        title: title.to_owned(),
        slot: "mon-0930".to_owned(),
        revision,
        recorded,
        recurring,
        stakeholder,
        current_response,
    })
}

fn signal(service: &str, environment: &str) -> Result<Signal> {
    let (summary, metric, fresh, recovered) = match (service, environment) {
        ("gateway", "production") => (
            "Elevated gateway errors match upstream timeouts.",
            "error-rate",
            true,
            false,
        ),
        ("search", "production") => (
            "Search error rates remain within baseline.",
            "error-rate",
            true,
            true,
        ),
        ("gateway", "staging") => (
            "Gateway latency remains above baseline across two windows.",
            "latency",
            true,
            false,
        ),
        ("search", "staging") => (
            "A short latency spike recovered and remains within baseline.",
            "latency",
            true,
            true,
        ),
        ("unknown", "staging") => (
            "Sources are incomplete for this alert.",
            "latency",
            false,
            false,
        ),
        _ => return Err("Service or environment is outside the connected scope".into()),
    };
    let refs = [
        format!("mock://prometheus/{environment}/{service}/{metric}"),
        format!("mock://loki/{environment}/{service}/recent"),
        format!("mock://grafana/{environment}/{service}/overview"),
        format!("mock://sentry/{environment}/{service}/issues"),
        format!("mock://slack/core-services/{service}-updates"),
    ];
    Ok(Signal {
        service: service.to_owned(),
        environment: environment.to_owned(),
        revision: format!("{environment}-{service}-1"),
        fresh,
        recovered,
        summary: summary.to_owned(),
        references: refs.into(),
    })
}

async fn query(
    State(mock): State<Arc<Mock>>,
    Json(input): Json<Query>,
) -> std::result::Result<Json<Value>, StatusCode> {
    mock.read(input)
        .map(Json)
        .map_err(|_| StatusCode::UNPROCESSABLE_ENTITY)
}

async fn apply(
    State(mock): State<Arc<Mock>>,
    Json(input): Json<Apply>,
) -> std::result::Result<Json<Proof>, StatusCode> {
    let target = match &input.effect {
        Effect::Book { slot, .. } => slot.as_str(),
        Effect::BookEvent { slots, .. } => slots.first().map_or("calendar", String::as_str),
        Effect::Respond { invite, .. } => invite.as_str(),
        Effect::Notify { destination, .. } => destination.as_str(),
    };
    let fault =
        fixture_fault(&mock.database, target).map_err(|_| StatusCode::INTERNAL_SERVER_ERROR)?;
    if fault.as_deref() == Some("deny") {
        return Err(StatusCode::CONFLICT);
    }
    let proof = mock.apply(&input).map_err(|_| StatusCode::CONFLICT)?;
    if fault.as_deref() == Some("hold_ack") {
        tokio::time::sleep(Duration::from_secs(1)).await;
    }
    if fault.as_deref() == Some("lose_ack") {
        return Err(StatusCode::SERVICE_UNAVAILABLE);
    }
    Ok(Json(proof))
}

fn fixture_fault(path: &FsPath, target: &str) -> Result<Option<String>> {
    let db = open(path)?;
    Ok(db
        .query_row("SELECT mode FROM faults WHERE target=?1", [target], |row| {
            row.get(0)
        })
        .optional()?)
}

impl Mock {
    fn apply(&self, input: &Apply) -> Result<Proof> {
        let mut db = open(&self.database)?;
        let tx = db.transaction_with_behavior(TransactionBehavior::Immediate)?;
        let body = serde_json::to_string(&input.effect)?;
        let previous = tx
            .query_row(
                "SELECT body,proof FROM effects WHERE id=?1",
                [&input.id],
                |row| Ok((row.get::<_, String>(0)?, row.get::<_, String>(1)?)),
            )
            .optional()?;
        if let Some((old, proof)) = previous {
            if old != body {
                return Err("Action ID refers to a different operation".into());
            }
            return Ok(serde_json::from_str(&proof)?);
        }
        let proof = self.perform(&tx, input)?;
        tx.execute(
            "INSERT INTO effects(id,body,proof) VALUES (?1,?2,?3)",
            params![input.id, body, serde_json::to_string(&proof)?],
        )?;
        tx.commit()?;
        Ok(proof)
    }

    fn perform(&self, db: &Connection, input: &Apply) -> Result<Proof> {
        let (target, revision, description) = match &input.effect {
            Effect::Book { person, slot } => {
                if !self.people.iter().any(|p| &p.id == person)
                    || !availability(db, Some(person))?
                        .iter()
                        .any(|time| &time.id == slot)
                {
                    return Err("Attendee or time is no longer available".into());
                }
                db.execute(
                    "INSERT INTO slots(id,person,action) VALUES (?1,?2,?3)",
                    params![slot, person, input.id],
                )?;
                (
                    format!("meeting-{}-{}", self.seed, input.id),
                    "1".to_owned(),
                    "Invitation booked".to_owned(),
                )
            }
            Effect::BookEvent {
                person,
                slots,
                time_zone,
            } => {
                if !self.people.iter().any(|item| &item.id == person)
                    || !calendar::valid_zone(time_zone)
                {
                    return Err("Attendee or calendar time zone unavailable".into());
                }
                reserve_event(db, person, slots, &input.id)?;
                (
                    format!("meeting-{}-{}", self.seed, input.id),
                    "1".to_owned(),
                    format!(
                        "Invitation booked for {} {}",
                        slots.len(),
                        if slots.len() == 1 { "day" } else { "days" }
                    ),
                )
            }
            Effect::Respond {
                invite: id,
                revision,
                response,
            } => {
                let invite = invite(db, id).ok_or("Invite unavailable")?;
                if &invite.revision != revision {
                    return Err("The invitation has changed".into());
                }
                let current = invite.revision + 1;
                db.execute(
                    "INSERT INTO invite_responses(id,revision,response) VALUES (?1,?2,?3)
                    ON CONFLICT(id) DO UPDATE SET revision=excluded.revision,response=excluded.response",
                    params![id,current,serde_json::to_string(response)?],
                )?;
                (
                    id.clone(),
                    current.to_string(),
                    format!("{} · {response:?}", invite.title),
                )
            }
            Effect::Notify {
                destination,
                message,
            } => {
                if destination != "mock-channel" {
                    return Err("Notification destination unavailable".into());
                }
                db.execute(
                    "INSERT INTO notifications VALUES (?1,?2,?3)",
                    params![input.id, destination, message],
                )?;
                (
                    input.id.clone(),
                    "1".to_owned(),
                    "Notification delivered to mock channel".to_owned(),
                )
            }
        };
        Ok(Proof {
            action_id: input.id.clone(),
            reference: format!("mock://outcomes/{}", input.id),
            target,
            revision,
            description,
            effect: input.effect.clone(),
        })
    }
}

async fn proof(
    State(mock): State<Arc<Mock>>,
    Path(id): Path<String>,
) -> std::result::Result<Json<Proof>, StatusCode> {
    let observed = mock
        .observe(&id)
        .map_err(|_| StatusCode::SERVICE_UNAVAILABLE)?;
    observed.map(Json).ok_or(StatusCode::NOT_FOUND)
}

impl Mock {
    fn observe(&self, id: &str) -> Result<Option<Proof>> {
        let mut connection = open(&self.database)?;
        let db = connection.transaction()?;
        let saved: Option<String> = db
            .query_row("SELECT proof FROM effects WHERE id=?1", [id], |row| {
                row.get(0)
            })
            .optional()?;
        let Some(saved) = saved else {
            return Ok(None);
        };
        let proof: Proof = serde_json::from_str(&saved)?;
        let matches = match &proof.effect {
            Effect::Book {person,slot} => db.query_row(
                "SELECT EXISTS(SELECT 1 FROM slots WHERE id=?1 AND person=?2 AND action=?3)",
                params![slot,person,id],|row| row.get(0)
            )?,
            Effect::BookEvent {person,slots,..} => reserved_by(&db,person,id,slots)?,
            Effect::Respond {invite,revision,response} => db.query_row(
                "SELECT EXISTS(SELECT 1 FROM invite_responses WHERE id=?1 AND revision=?2 AND response=?3)",
                params![invite,revision+1,serde_json::to_string(response)?],|row| row.get(0)
            )?,
            Effect::Notify {destination,message} => db.query_row(
                "SELECT EXISTS(SELECT 1 FROM notifications WHERE action=?1 AND destination=?2 AND message=?3)",
                params![id,destination,message],|row| row.get(0)
            )?,
        };
        if matches {
            Ok(Some(proof))
        } else {
            Err("The current source does not confirm this operation".into())
        }
    }
}

async fn scenario(
    State(mock): State<Arc<Mock>>,
    Json(input): Json<Scenario>,
) -> std::result::Result<Json<Delivery>, StatusCode> {
    let event = match input.name.as_str() {
        "conflict" => Event::CalendarConflict {
            invites: vec!["tech".to_owned(), "stakeholder".to_owned()],
        },
        "recovered" => latency("search"),
        "sustained" => latency("gateway"),
        "uncertain" => latency("unknown"),
        _ => return Err(StatusCode::NOT_FOUND),
    };
    let db = open(&mock.database).map_err(|_| StatusCode::INTERNAL_SERVER_ERROR)?;
    let sequence: i64 = db
        .query_row(
            "INSERT INTO scenarios DEFAULT VALUES RETURNING id",
            [],
            |row| row.get(0),
        )
        .map_err(|_| StatusCode::INTERNAL_SERVER_ERROR)?;
    Ok(Json(Delivery {
        id: format!("fixture-{}-{sequence}", mock.seed),
        event,
    }))
}

fn latency(service: &str) -> Event {
    Event::LatencyAlert {
        service: service.to_owned(),
        environment: "staging".to_owned(),
    }
}

async fn authorize(
    State(mock): State<Arc<Mock>>,
    request: Request,
    next: Next,
) -> std::result::Result<Response, StatusCode> {
    let token = request
        .headers()
        .get("authorization")
        .and_then(|value| value.to_str().ok())
        .and_then(|value| value.strip_prefix("Bearer "))
        .unwrap_or_default();
    if !crate::auth::secret_matches(&mock.token, token) {
        return Err(StatusCode::UNAUTHORIZED);
    }
    Ok(next.run(request).await)
}
