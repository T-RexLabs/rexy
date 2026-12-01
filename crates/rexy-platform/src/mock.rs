use crate::{
    calendar::{self, MAX_DAYS},
    simulation::Workplace,
    sources::{
        Apply, CalendarEvent, CalendarInterval, CalendarKind, CalendarOccurrence, Delivery,
        Document, DocumentKind, Effect, Event, Invite, MeetingNote, Person, Proof, Query, Scenario,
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
    documents: Vec<Document>,
    workplace: Option<Workplace>,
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
        let workplace = (!matches!(seed, 42 | 43)).then(|| Workplace::generate(seed));
        let mut documents = documents(seed);
        if let Some(workplace) = &workplace {
            people.extend(workplace.people.iter().cloned());
            documents.extend(
                workplace
                    .projects
                    .iter()
                    .flat_map(|project| project.documents.iter().cloned()),
            );
        } else {
            people.extend((0..12).map(|index| Person {
                id: format!("person-{seed}-{index}"),
                name: Name().fake_with_rng(&mut rng),
                team: "Operations".to_owned(),
            }));
        }
        Self {
            database,
            seed,
            token,
            people,
            documents,
            workplace,
        }
    }

    fn read(&self, query: Query) -> Result<Value> {
        let db = open(&self.database)?;
        match query {
            Query::People { name, team } => {
                let name = name.to_lowercase();
                let team = team.map(|team| team.to_lowercase());
                let matches = self
                    .people
                    .iter()
                    .filter(|person| person.name.to_lowercase().starts_with(&name))
                    .filter(|person| {
                        team.as_ref()
                            .is_none_or(|team| person.team.to_lowercase().starts_with(team))
                    })
                    .take(8)
                    .collect::<Vec<_>>();
                Ok(json!(matches))
            }
            Query::Availability {
                person,
                week,
                interval,
                ..
            } => {
                if person
                    .as_ref()
                    .is_some_and(|id| !self.people.iter().any(|p| &p.id == id))
                {
                    return Err("Unknown attendee".into());
                }
                let slots = if let Some(week) = week {
                    let start = calendar::date(&week).ok_or("Invalid week date")?;
                    week_availability(
                        &db,
                        person.as_deref(),
                        start,
                        interval.as_ref(),
                        self.workplace.as_ref(),
                    )?
                } else {
                    availability(&db, person.as_deref(), self.workplace.as_ref())?
                };
                Ok(json!(slots))
            }
            Query::CalendarHistory {
                kind,
                before,
                time_zone,
            } => {
                let before = calendar::date(&before).ok_or("Invalid history boundary")?;
                Ok(json!(calendar_history(&db, kind, before, &time_zone)?))
            }
            Query::Invites { ids } => Ok(json!(ids
                .iter()
                .filter_map(|id| invite(&db, id))
                .collect::<Vec<_>>())),
            Query::Documents { sender } => Ok(json!(self
                .documents
                .iter()
                .filter(|doc| sender.as_ref().is_none_or(|id| &doc.shared_by.id == id))
                .collect::<Vec<_>>())),
            Query::CalendarEvents { date, time_zone } => {
                let date = calendar::date(&date).ok_or("Invalid event date")?;
                if !calendar::valid_zone(&time_zone) {
                    return Err("Invalid time zone".into());
                }
                let mut events = meeting_events(self.seed, date);
                if let Some(workplace) = &self.workplace {
                    events.extend(
                        workplace
                            .projects
                            .iter()
                            .filter_map(|project| project.event(date)),
                    );
                    events.sort_by(|first, second| first.start.cmp(&second.start));
                }
                Ok(json!(events))
            }
            Query::MeetingNotes { event } => {
                let mut notes = meeting_notes(&event);
                if let Some(workplace) = &self.workplace {
                    notes.extend(
                        workplace
                            .projects
                            .iter()
                            .filter_map(|project| project.notes(&event)),
                    );
                }
                Ok(json!(notes))
            }
            Query::Scope => Ok(json!(Scope {
                team: "Core Services".to_owned(),
                services: vec!["gateway".to_owned(), "search".to_owned()],
            })),
            Query::Signal {
                service,
                environment,
            } => Ok(json!(signal(self.seed, &service, &environment)?)),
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

fn documents(seed: u64) -> Vec<Document> {
    use DocumentKind::{Document as Text, Presentation, Spreadsheet};
    [
        (
            "release",
            "Release readiness",
            Presentation,
            person("mark", "Mark Olsen", "Core Services"),
            "Workplace files",
            Some("2026-11-28"),
            "2026-11-12",
            "The release requires a review of the rollback plan and the final readiness checks.",
        ),
        (
            "roadmap",
            "Quarterly roadmap",
            Presentation,
            person("maya", "Maya Chen", "Design"),
            "Workplace chat",
            Some("2026-11-26"),
            "2026-11-24",
            "The roadmap includes checkout accessibility and updates to merchant reporting.",
        ),
        (
            "observability",
            "Observability overview",
            Presentation,
            person("mark", "Mark Olsen", "Core Services"),
            "Workplace chat",
            None,
            "2026-11-27",
            "The overview lists the Gateway and Search dashboards used for the weekly service review.",
        ),
        ("launch-brief", "Checkout launch brief", Text, person("maya", "Maya Chen", "Design"), "Workplace files", None, "2026-11-29", "The first launch covers the new checkout for the pilot merchants. Confirm rollout dates and owner handoffs at the readiness review."),
        ("checks", "Release checklist", Spreadsheet, person("mark", "Mark Olsen", "Core Services"), "Workplace files", None, "2026-11-25", "The checklist tracks the rollout owner, the rollback owner, and readiness checks for the pilot."),
        ("notes", "Design review notes", Text, person("jan-design", "Jan Berg", "Design"), "Workplace chat", None, "2026-11-22", "The review agreed to test the updated payment step with keyboard navigation."),
    ]
    .into_iter()
    .map(
        |(id, title, kind, shared_by, source, opened, modified, summary)| Document {
            id: format!("{id}-{seed}"),
            title: title.to_owned(),
            kind,
            shared_by,
            source: source.to_owned(),
            last_opened: opened.map(str::to_owned),
            last_modified: modified.to_owned(),
            reference: format!("mock://documents/{id}-{seed}"),
            summary: summary.to_owned(),
        },
    )
    .collect()
}

fn meeting_events(seed: u64, date: NaiveDate) -> Vec<CalendarEvent> {
    [
        (
            "release-review",
            "Checkout release review",
            "09:30",
            "10:00",
            "Review rollout readiness, owners, and the rollback plan.",
            person("mark", "Mark Olsen", "Core Services"),
            ["launch-brief", "release"],
        ),
        (
            "design-review",
            "Checkout design review",
            "14:00",
            "14:45",
            "Review the checkout changes and confirm the next design test.",
            person("jan-design", "Jan Berg", "Design"),
            ["notes", "roadmap"],
        ),
    ]
    .into_iter()
    .map(|(key, title, start, end, agenda, attendee, documents)| {
        let id = format!("{key}-{date}");
        CalendarEvent {
            reference: format!("mock://calendar/{id}"),
            id,
            title: title.to_owned(),
            date: date.to_string(),
            start: start.to_owned(),
            end: end.to_owned(),
            agenda: agenda.to_owned(),
            attendees: vec![attendee],
            documents: documents.map(|doc| format!("{doc}-{seed}")).into(),
        }
    })
    .collect()
}

fn meeting_notes(event: &str) -> Vec<MeetingNote> {
    let text = if event.starts_with("release-review-") {
        "The team agreed to start with pilot merchants. Mark will bring the rollback owner and outstanding checks to the review."
    } else if event.starts_with("design-review-") {
        "The design team agreed to test the payment step with keyboard navigation before the next rollout."
    } else {
        return Vec::new();
    };
    vec![MeetingNote {
        text: text.to_owned(),
        source: "Workplace chat".to_owned(),
        reference: format!("mock://messages/{event}"),
    }]
}

fn availability(
    db: &Connection,
    person: Option<&str>,
    workplace: Option<&Workplace>,
) -> Result<Vec<Slot>> {
    let mut slots = Vec::new();
    let booked = reserved(db)?;
    for (id, date, time) in [
        ("mon-0930", "2026-11-30", "09:30"),
        ("mon-1100", "2026-11-30", "11:00"),
        ("tue-1400", "2026-12-01", "14:00"),
    ] {
        let (day, code) = slot_date_and_time(id).ok_or("Unknown time")?;
        if free(day, code, person, &booked, workplace) {
            slots.push(Slot {
                id: id.to_owned(),
                date: date.to_owned(),
                time: time.to_owned(),
                end: None,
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

type Interval = (u16, u16);
const ALL_DAY: Interval = (0, 1440);

fn minutes(code: &str) -> Option<u16> {
    let clean = code.replace(':', "");
    let (hours, minutes) = clean.split_at_checked(2)?;
    if minutes.len() != 2 || !clean.bytes().all(|byte| byte.is_ascii_digit()) {
        return None;
    }
    let (hours, minutes) = (hours.parse::<u16>().ok()?, minutes.parse::<u16>().ok()?);
    (hours < 24 && minutes < 60).then_some(hours * 60 + minutes)
}

fn interval(start: &str, end: &str) -> Option<Interval> {
    let result = (minutes(start)?, minutes(end)?);
    (result.0 < result.1).then_some(result)
}

fn label(time: u16) -> String {
    format!("{:02}:{:02}", time / 60, time % 60)
}

fn slot_date_and_time(id: &str) -> Option<(NaiveDate, Interval)> {
    let (day, time) = match id {
        "mon-0930" => ("2026-11-30", "0930"),
        "mon-1100" => ("2026-11-30", "1100"),
        "tue-1400" => ("2026-12-01", "1400"),
        _ => {
            let (day, time) = id.split_at_checked(11)?;
            (day.strip_suffix('-')?, time)
        }
    };
    let day = calendar::date(day)?;
    let range = if time == "all-day" {
        ALL_DAY
    } else if let Some((start, end)) = time.split_once('-') {
        interval(start, end)?
    } else {
        if !TIMES.iter().any(|(code, _)| *code == time) {
            return None;
        }
        let start = minutes(time)?;
        (start, start + 30)
    };
    Some((day, range))
}

fn reserved(db: &Connection) -> Result<Vec<(NaiveDate, Interval)>> {
    let mut query = db.prepare("SELECT id FROM slots")?;
    let rows = query.query_map([], |row| row.get::<_, String>(0))?;
    let booked = rows.collect::<rusqlite::Result<Vec<_>>>()?;
    Ok(booked
        .iter()
        .filter_map(|id| slot_date_and_time(id))
        .collect())
}

fn overlaps(first: Interval, second: Interval) -> bool {
    first.0 < second.1 && second.0 < first.1
}

fn free(
    date: NaiveDate,
    time: Interval,
    person: Option<&str>,
    booked: &[(NaiveDate, Interval)],
    workplace: Option<&Workplace>,
) -> bool {
    let day = date.weekday();
    let busy = match (day, person) {
        (Weekday::Mon, Some("jan-core")) => Some((660, 690)),
        (Weekday::Mon, Some("jan-design")) => Some((570, 600)),
        (Weekday::Thu, Some("jan-design")) => Some((720, 750)),
        (Weekday::Wed, _) => Some((750, 780)),
        _ => None,
    };
    if busy.is_some_and(|busy| overlaps(time, busy)) {
        return false;
    }
    if workplace.zip(person).is_some_and(|(workplace, person)| {
        workplace.projects.iter().any(|project| {
            project
                .occupied(date, person)
                .and_then(|(start, end)| interval(start, end))
                .is_some_and(|window| overlaps(time, window))
        })
    }) {
        return false;
    }
    if time != ALL_DAY && matches!(day, Weekday::Sat | Weekday::Sun) {
        return false;
    }
    !booked
        .iter()
        .any(|(day, window)| *day == date && overlaps(time, *window))
}

fn week_availability(
    db: &Connection,
    person: Option<&str>,
    start: NaiveDate,
    preferred: Option<&CalendarInterval>,
    workplace: Option<&Workplace>,
) -> Result<Vec<Slot>> {
    let booked = reserved(db)?;
    let preferred = preferred
        .map(|span| interval(&span.start, &span.end).ok_or("Invalid preferred interval"))
        .transpose()?;
    let mut slots = Vec::new();
    for offset in 0..7 {
        let day = start + Days::new(offset);
        let mut day_slots = Vec::new();
        for &(code, time) in TIMES.iter().chain([&("all-day", "all-day")]) {
            let id = format!("{day}-{code}");
            let (_, mut range) = slot_date_and_time(&id).ok_or("Invalid fixture slot")?;
            if let Some((from, to)) = preferred.filter(|_| range != ALL_DAY) {
                range.1 = range.0 + to - from;
                if range.1 < 1440 && free(day, range, person, &booked, workplace) {
                    day_slots.push(interval_slot(day, range));
                }
            } else if free(day, range, person, &booked, workplace) {
                day_slots.push(Slot {
                    id,
                    date: day.to_string(),
                    time: time.to_owned(),
                    end: None,
                });
            }
        }
        if let Some(range) = preferred.filter(|range| free(day, *range, person, &booked, workplace))
        {
            let requested = interval_slot(day, range);
            if !day_slots.iter().any(|slot| slot.id == requested.id) {
                day_slots.push(requested);
            }
        }
        day_slots.sort_unstable_by(|a, b| a.time.cmp(&b.time));
        slots.extend(day_slots);
    }
    Ok(slots)
}

fn interval_slot(day: NaiveDate, (from, to): Interval) -> Slot {
    let time = label(from);
    let end = label(to);
    let id = format!("{day}-{}-{}", time.replace(':', ""), end.replace(':', ""));
    Slot {
        id,
        date: day.to_string(),
        time,
        end: Some(end),
    }
}

fn calendar_history(
    db: &Connection,
    kind: CalendarKind,
    before: NaiveDate,
    zone: &str,
) -> Result<Vec<CalendarOccurrence>> {
    let mut statement = db.prepare("SELECT body FROM effects ORDER BY rowid DESC LIMIT 128")?;
    let mut rows = statement.query([])?;
    let mut occurrences = Vec::new();
    while let Some(row) = rows.next()? {
        let saved: String = row.get(0)?;
        if let Effect::BookEvent {
            kind: Some(category),
            slots,
            time_zone,
            ..
        } = serde_json::from_str(&saved)?
        {
            if category != kind || time_zone != zone {
                continue;
            }
            occurrences.extend(slots.iter().filter_map(|id| {
                let (day, (start, end)) = slot_date_and_time(id)?;
                (day < before && (start, end) != ALL_DAY).then(|| CalendarOccurrence {
                    date: day.to_string(),
                    start: label(start),
                    end: label(end),
                })
            }));
        }
    }
    if occurrences.is_empty() && kind == CalendarKind::StandUp {
        for offset in [1, 2] {
            let date = before - Days::new(offset);
            occurrences.push(CalendarOccurrence {
                date: date.to_string(),
                start: "09:15".to_owned(),
                end: "09:30".to_owned(),
            });
        }
    }
    occurrences.sort_by(|a, b| b.date.cmp(&a.date));
    occurrences.truncate(5);
    Ok(occurrences)
}

fn reserve_event(
    db: &Connection,
    person: &str,
    slots: &[String],
    action: &str,
    workplace: Option<&Workplace>,
) -> Result<()> {
    if slots.is_empty() || slots.len() > MAX_DAYS {
        return Err("Invalid number of dates".into());
    }
    let booked = reserved(db)?;
    let mut days = std::collections::BTreeSet::new();
    for slot in slots {
        let (date, time) = slot_date_and_time(slot).ok_or("Unknown time")?;
        if !days.insert(date) || !free(date, time, Some(person), &booked, workplace) {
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

fn signal(seed: u64, service: &str, environment: &str) -> Result<Signal> {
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
    let simulated = (!matches!(seed, 42 | 43))
        .then(|| crate::simulation::telemetry(seed, service, environment))
        .flatten();
    let (summary, recovered) = simulated.unwrap_or_else(|| (summary.to_owned(), recovered));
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
        summary,
        references: refs.into(),
    })
}

async fn query(
    State(mock): State<Arc<Mock>>,
    Json(input): Json<Query>,
) -> std::result::Result<Json<Value>, StatusCode> {
    if let Query::Signal {
        service,
        environment,
    } = &input
    {
        let target = format!("read-{environment}-{service}");
        let fault = fixture_fault(&mock.database, &target)
            .map_err(|_| StatusCode::INTERNAL_SERVER_ERROR)?;
        match fault.as_deref() {
            Some("hold_read") => tokio::time::sleep(Duration::from_secs(1)).await,
            Some("deny") => return Err(StatusCode::SERVICE_UNAVAILABLE),
            _ => {}
        }
    }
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
                    || !availability(db, Some(person), self.workplace.as_ref())?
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
                ..
            } => {
                let personal = person == crate::sources::CALENDAR_OWNER;
                if (!personal && !self.people.iter().any(|item| &item.id == person))
                    || !calendar::valid_zone(time_zone)
                {
                    return Err("Attendee or calendar time zone unavailable".into());
                }
                reserve_event(db, person, slots, &input.id, self.workplace.as_ref())?;
                (
                    format!("meeting-{}-{}", self.seed, input.id),
                    "1".to_owned(),
                    format!(
                        "{} booked for {} {}",
                        if personal {
                            "Calendar event"
                        } else {
                            "Invitation"
                        },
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
    if id.starts_with("workflow-")
        && hold_workflow_receipt(&mock.database).map_err(|_| StatusCode::INTERNAL_SERVER_ERROR)?
    {
        tokio::time::sleep(Duration::from_secs(1)).await;
    }
    let observed = mock
        .observe(&id)
        .map_err(|_| StatusCode::SERVICE_UNAVAILABLE)?;
    observed.map(Json).ok_or(StatusCode::NOT_FOUND)
}

fn hold_workflow_receipt(database: &FsPath) -> Result<bool> {
    Ok(open(database)?.execute(
        "UPDATE faults SET mode='receipt_held' WHERE target='workflow-receipt' AND mode='hold_receipt'",
        [],
    )? != 0)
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

#[cfg(test)]
mod seeded_workplace {
    use super::*;

    #[test]
    fn seed_replays_related_records_and_changes_workplace_content() -> Result<()> {
        let temp = tempfile::tempdir()?;
        let dataset = |seed| -> Result<_> {
            let path = temp.path().join(format!("{seed}.sqlite"));
            let _router = router(path.clone(), seed, "fixture".into())?;
            let mock = Mock::new(path, seed, "fixture".into());
            let docs: Vec<Document> =
                serde_json::from_value(mock.read(Query::Documents { sender: None })?)?;
            let events: Vec<CalendarEvent> =
                serde_json::from_value(mock.read(Query::CalendarEvents {
                    date: "2026-12-03".into(),
                    time_zone: "Europe/Stockholm".into(),
                })?)?;
            let event = events
                .iter()
                .find(|event| event.id.starts_with("project-"))
                .ok_or("Missing seeded calendar event")?;
            for id in &event.documents {
                let doc = docs
                    .iter()
                    .find(|doc| &doc.id == id)
                    .ok_or("Missing linked file")?;
                assert!(event.attendees.contains(&doc.shared_by));
                let owned: Vec<Document> =
                    serde_json::from_value(mock.read(Query::Documents {
                        sender: Some(doc.shared_by.id.clone()),
                    })?)?;
                assert!(owned.contains(doc));
            }
            let busy = CalendarInterval {
                start: event.start.clone(),
                end: event.end.clone(),
            };
            let availability: Vec<Slot> =
                serde_json::from_value(mock.read(Query::Availability {
                    person: Some(event.attendees[0].id.clone()),
                    week: Some("2026-11-30".into()),
                    interval: Some(busy),
                    time_zone: Some("Europe/Stockholm".into()),
                })?)?;
            assert!(!availability
                .iter()
                .any(|slot| slot.date == event.date && slot.time == event.start));
            let notes: Vec<MeetingNote> =
                serde_json::from_value(mock.read(Query::MeetingNotes {
                    event: event.id.clone(),
                })?)?;
            assert_eq!(notes.len(), 1);
            assert!(notes[0].text.contains(&event.attendees[0].name));
            let bad_notes = mock.read(Query::MeetingNotes {
                event: format!("{}extra", event.id),
            })?;
            assert_eq!(bad_notes, json!([]));
            let signals = ["gateway", "search"].map(|service| signal(seed, service, "production"));
            let [gateway, search] = signals;
            let (gateway, search) = (gateway?, search?);
            assert_ne!(gateway.recovered, search.recovered);
            Ok((docs, events, notes, gateway, search))
        };
        let first = dataset(101)?;
        assert_eq!(first, dataset(101)?);
        let another = dataset(202)?;
        assert_ne!(first.2[0].text, another.2[0].text);
        assert_ne!(first.3.summary, another.3.summary);
        assert!(first.0.len() > documents(42).len());
        Ok(())
    }
}
