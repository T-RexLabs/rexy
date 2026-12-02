use super::{
    calendar::CalendarReader, ActionSource, Apply, Availability, CalendarEvent, CalendarKind,
    CalendarOccurrence, Effect, Invite, Person, Proof, Slot, SourceError, CALENDAR_OWNER,
};
use crate::{auth, digest, now, Result};
use hmac::{Hmac, Mac as _};
use jiff::{
    civil::{Date, DateTime, Time},
    tz::TimeZone,
    Timestamp, ToSpan as _,
};
use serde::{de::DeserializeOwned, Deserialize, Serialize};
use sha2::Sha256;
use std::{
    collections::{BTreeMap, BTreeSet},
    fs,
    path::{Path, PathBuf},
    sync::{
        atomic::{AtomicBool, Ordering},
        Arc, Mutex,
    },
    time::Duration,
};
use subtle::ConstantTimeEq as _;
use url::Url;

mod oauth;
pub(crate) use oauth::sign_in;

const CONFIGURATION: &str = "microsoft-calendar.json";
const GRAPH: &str = "https://graph.microsoft.com/v1.0";
const HTTP_TIMEOUT: Duration = Duration::from_secs(8);

#[derive(Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
struct Connection {
    tenant: String,
    client: String,
    account: String,
    mailbox: String,
    #[serde(default)]
    contacts: BTreeMap<String, Contact>,
}

#[derive(Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
struct Contact {
    name: String,
    address: String,
    #[serde(default)]
    team: String,
}

impl Connection {
    fn load(directory: &Path) -> Result<Option<Self>> {
        let path = directory.join(CONFIGURATION);
        let info = match path.symlink_metadata() {
            Ok(info) => info,
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(None),
            Err(error) => return Err(error.into()),
        };
        auth::require_private_directory(directory)?;
        if !info.is_file() || info.len() > 262_144 {
            return Err("Microsoft Calendar configuration must be a regular file".into());
        }
        let config: Self = serde_json::from_slice(&fs::read(path)?)?;
        let mut addresses = BTreeSet::from([config.mailbox.to_ascii_lowercase()]);
        if ![&config.tenant, &config.client, &config.account]
            .into_iter()
            .all(|key| guid(key))
            || !address(&config.mailbox)
            || config.contacts.len() > 100
            || config.contacts.iter().any(|(id, contact)| {
                id.is_empty()
                    || id.len() > 100
                    || id == CALENDAR_OWNER
                    || !id
                        .bytes()
                        .all(|byte| byte.is_ascii_alphanumeric() || b"-_".contains(&byte))
                    || contact.name.trim().is_empty()
                    || contact.name.len() > 160
                    || contact.name.chars().any(char::is_control)
                    || !address(&contact.address)
                    || !addresses.insert(contact.address.to_ascii_lowercase())
            })
        {
            return Err("Invalid configured Microsoft Calendar identity or contacts".into());
        }
        Ok(Some(config))
    }

    fn revision(&self) -> Result<String> {
        Ok(digest(&serde_json::to_vec(self)?))
    }

    fn recipient(&self, id: &str) -> Option<&str> {
        self.contacts
            .get(id)
            .map(|contact| contact.address.as_str())
    }
}

fn guid(value: &str) -> bool {
    value.len() == 36
        && value.bytes().enumerate().all(|(index, byte)| {
            if [8, 13, 18, 23].contains(&index) {
                byte == b'-'
            } else {
                byte.is_ascii_hexdigit()
            }
        })
}

fn address(value: &str) -> bool {
    value.len() <= 254
        && value.split_once('@').is_some_and(|(local, domain)| {
            !local.is_empty() && !domain.is_empty() && !domain.contains('@')
        })
        && value.bytes().all(|byte| byte.is_ascii_graphic())
}

pub(super) fn configured(directory: &Path) -> Result<bool> {
    Ok(directory
        .join(CONFIGURATION)
        .symlink_metadata()
        .map_or_else(
            |error| {
                if error.kind() == std::io::ErrorKind::NotFound {
                    Ok(false)
                } else {
                    Err(error)
                }
            },
            |_| Ok(true),
        )?)
}

pub(super) fn inspect(directory: &Path) -> Result<bool> {
    let Some(connection) = Connection::load(directory)? else {
        return Ok(false);
    };
    oauth::Credential::load(directory, &connection)?;
    Ok(true)
}

#[derive(Clone)]
pub(super) struct MicrosoftCalendar {
    account: Arc<Account>,
    deadline_ms: Option<i64>,
}

struct Account {
    connection: Connection,
    directory: PathBuf,
    credential: Mutex<oauth::Credential>,
    client: ureq::Agent,
    api: Url,
    issuer: String,
    signing_key: String,
    calendar: String,
    grant: String,
    connection_revision: String,
    unsaved: AtomicBool,
}

impl MicrosoftCalendar {
    pub(super) fn load(directory: &Path, signing_key: &str) -> Result<Option<Self>> {
        let Some(connection) = Connection::load(directory)? else {
            return Ok(None);
        };
        let credential = oauth::Credential::load(directory, &connection)?;
        let grant = credential.grant.clone();
        let connection_revision = credential.connection.clone();
        let calendar = credential.calendar.clone();
        Ok(Some(Self::new(Account {
            connection,
            directory: directory.to_owned(),
            client: agent(),
            api: Url::parse(GRAPH)?,
            issuer: oauth::Endpoints::PRODUCTION.issuer.to_owned(),
            credential: Mutex::new(credential),
            signing_key: signing_key.to_owned(),
            calendar,
            grant,
            connection_revision,
            unsaved: AtomicBool::new(false),
        })))
    }

    fn new(account: Account) -> Self {
        Self {
            account: Arc::new(account),
            deadline_ms: None,
        }
    }

    pub(super) fn before(&self, deadline_ms: i64) -> Self {
        Self {
            account: Arc::clone(&self.account),
            deadline_ms: Some(deadline_ms),
        }
    }
}

impl super::directory::DirectoryReader for MicrosoftCalendar {
    fn people(&self, name: &str, team: Option<&str>) -> Result<Vec<Person>> {
        let name = name.trim().to_lowercase();
        Ok(self
            .account
            .connection
            .contacts
            .iter()
            .filter_map(|(id, contact)| {
                let matching = contact.name.to_lowercase().contains(&name)
                    && team.is_none_or(|team| contact.team.eq_ignore_ascii_case(team));
                matching.then(|| Person {
                    id: id.clone(),
                    name: contact.name.clone(),
                    team: contact.team.clone(),
                })
            })
            .collect())
    }
}

pub(super) fn agent() -> ureq::Agent {
    ureq::AgentBuilder::new()
        .redirects(0)
        .timeout(HTTP_TIMEOUT)
        .build()
}

fn request<T: DeserializeOwned>(
    response: std::result::Result<ureq::Response, ureq::Error>,
) -> std::result::Result<T, SourceError> {
    super::decode(response)
}

impl Account {
    fn bearer(&self, deadline_ms: Option<i64>) -> std::result::Result<String, SourceError> {
        super::request_timeout(deadline_ms, HTTP_TIMEOUT)?;
        let current = Connection::load(&self.directory)
            .map_err(|_| SourceError::Unavailable)?
            .ok_or(SourceError::Rejected(403))?;
        if current.revision().map_err(|_| SourceError::Unavailable)? != self.connection_revision {
            return Err(SourceError::Rejected(403));
        }
        let mut credential = if deadline_ms.is_some() {
            self.credential
                .try_lock()
                .map_err(|_| SourceError::Unavailable)?
        } else {
            self.credential
                .lock()
                .map_err(|_| SourceError::Unavailable)?
        };
        if credential.expires_at <= now().saturating_add(60_000) {
            // Microsoft may invalidate the old refresh token once it issues a new one, so the
            // renewed credential replaces the in-memory one even if saving it fails. A failed
            // save is retried on every later use, and nothing is exchanged again meanwhile.
            let endpoints = oauth::Endpoints {
                issuer: &self.issuer,
                graph: self.api.as_str(),
            };
            let next = credential
                .renew(endpoints, &self.connection, deadline_ms)
                .map_err(|_| SourceError::Unavailable)?;
            *credential = next;
            self.unsaved.store(true, Ordering::SeqCst);
        }
        if self.unsaved.load(Ordering::SeqCst) && credential.save(&self.directory).is_ok() {
            self.unsaved.store(false, Ordering::SeqCst);
        }
        Ok(format!("Bearer {}", credential.access))
    }

    fn calendar_url(&self, operation: &str) -> std::result::Result<Url, SourceError> {
        let mut url = self.api.clone();
        url.path_segments_mut()
            .map_err(|()| SourceError::Invalid)?
            .extend(["me", "calendars", &self.calendar, operation]);
        Ok(url)
    }

    fn graph_request(
        &self,
        method: &str,
        url: &Url,
        deadline_ms: Option<i64>,
    ) -> std::result::Result<ureq::Request, SourceError> {
        let bearer = self.bearer(deadline_ms)?;
        let timeout = super::request_timeout(deadline_ms, HTTP_TIMEOUT)?;
        Ok(self
            .client
            .request(method, url.as_str())
            .timeout(timeout)
            .set("Authorization", &bearer)
            .set("Prefer", r#"IdType="ImmutableId", outlook.timezone="UTC""#))
    }

    fn busy(
        &self,
        person: &str,
        interval: Interval,
        deadline_ms: Option<i64>,
    ) -> std::result::Result<Vec<Interval>, SourceError> {
        let mut addresses = vec![self.connection.mailbox.as_str()];
        if person != CALENDAR_OWNER {
            addresses.push(
                self.connection
                    .recipient(person)
                    .ok_or(SourceError::Rejected(422))?,
            );
        }
        let mut url = self.api.clone();
        url.path_segments_mut()
            .map_err(|()| SourceError::Invalid)?
            .extend(["me", "calendar", "getSchedule"]);
        let body = serde_json::json!({
            "schedules":addresses,"startTime":DateTimeZone::utc(interval.start),
            "endTime":DateTimeZone::utc(interval.end),"availabilityViewInterval":30
        });
        let answer: Collection<Schedule> = request(
            self.graph_request("POST", &url, deadline_ms)?
                .set("Content-Type", "application/json")
                .send_string(&body.to_string()),
        )?;
        let expected: BTreeSet<_> = addresses
            .iter()
            .map(|value| value.to_ascii_lowercase())
            .collect();
        let actual: BTreeSet<_> = answer
            .value
            .iter()
            .map(|entry| entry.address.to_ascii_lowercase())
            .collect();
        if answer.next.is_some() || actual != expected || answer.value.len() != expected.len() {
            return Err(SourceError::Invalid);
        }
        let mut busy = Vec::new();
        let start = interval.start.as_second();
        let end = interval.end.as_second();
        let expected_slots =
            usize::try_from((end - start + 1799) / 1800).map_err(|_| SourceError::Invalid)?;
        for schedule in answer.value {
            if schedule.error.is_some() || schedule.availability_view.len() != expected_slots {
                return Err(SourceError::Unavailable);
            }
            for (index, status) in schedule.availability_view.bytes().enumerate() {
                if status != b'0' {
                    let seconds = i64::try_from(index).map_err(|_| SourceError::Invalid)? * 1800;
                    let timestamp =
                        |value| Timestamp::from_second(value).map_err(|_| SourceError::Invalid);
                    busy.push(Interval::new(
                        timestamp(start + seconds)?,
                        timestamp((start + seconds + 1800).min(end))?,
                    )?);
                }
            }
        }
        Ok(busy)
    }

    fn calendar_view(
        &self,
        interval: Interval,
        fields: &str,
        deadline_ms: Option<i64>,
    ) -> std::result::Result<Vec<Event>, SourceError> {
        let mut url = self.calendar_url("calendarView")?;
        let expected_path = url.path().to_owned();
        url.query_pairs_mut().extend_pairs([
            ("startDateTime", interval.start.to_string().as_str()),
            ("endDateTime", interval.end.to_string().as_str()),
            ("$select", fields),
            ("$top", "100"),
        ]);
        let mut events = Vec::new();
        for _ in 0..10 {
            let page: Collection<Event> =
                request(self.graph_request("GET", &url, deadline_ms)?.call())?;
            events.extend(page.value);
            match page.next {
                None => return Ok(events),
                Some(next) => {
                    let next = Url::parse(&next).map_err(|_| SourceError::Invalid)?;
                    if next.origin() != self.api.origin()
                        || !next.username().is_empty()
                        || next.password().is_some()
                        || next.path() != expected_path
                    {
                        return Err(SourceError::Invalid);
                    }
                    url = next;
                }
            }
        }
        Err(SourceError::Unavailable)
    }

    /// Whether a live event on the booking calendar overlaps `interval`.
    fn occupied(
        &self,
        interval: Interval,
        deadline_ms: Option<i64>,
    ) -> std::result::Result<bool, SourceError> {
        for event in self.calendar_view(interval, PROOF_FIELDS, deadline_ms)? {
            if event.is_cancelled {
                continue;
            }
            let (start, end) = (event.start.instant()?, event.end.instant()?);
            if start < interval.end && end > interval.start {
                return Ok(true);
            }
        }
        Ok(false)
    }

    fn slot(
        &self,
        person: &str,
        zone: &str,
        interval: Interval,
    ) -> std::result::Result<String, SourceError> {
        let window = format!(
            "{}-{}",
            interval.start.as_second(),
            interval.end.as_second()
        );
        let signed = serde_json::to_vec(&(&self.grant, &self.calendar, person, zone, &window))
            .map_err(|_| SourceError::Invalid)?;
        let mut mac = Hmac::<Sha256>::new_from_slice(self.signing_key.as_bytes())
            .map_err(|_| SourceError::Invalid)?;
        mac.update(&signed);
        let signature = hex::encode(mac.finalize().into_bytes());
        Ok(format!("ms-{window}-{signature}"))
    }

    fn interval<'a>(
        &self,
        input: &'a Apply,
    ) -> std::result::Result<(&'a str, Interval), SourceError> {
        let Effect::BookEvent {
            person,
            slots,
            time_zone,
            ..
        } = &input.effect
        else {
            return Err(SourceError::Rejected(422));
        };
        let [slot] = slots.as_slice() else {
            return Err(SourceError::Rejected(422));
        };
        let invalid = || SourceError::Rejected(422);
        let mut parts = slot.strip_prefix("ms-").ok_or_else(invalid)?.split('-');
        let mut read = || {
            Timestamp::from_second(
                parts
                    .next()
                    .ok_or_else(invalid)?
                    .parse()
                    .map_err(|_| invalid())?,
            )
            .map_err(|_| invalid())
        };
        let interval = Interval::new(read()?, read()?)?;
        let expected = self.slot(person, time_zone, interval)?;
        if expected.as_bytes().ct_eq(slot.as_bytes()).unwrap_u8() != 1 {
            return Err(SourceError::Rejected(409));
        }
        Ok((person, interval))
    }
}

#[derive(Clone, Copy)]
struct Interval {
    start: Timestamp,
    end: Timestamp,
}

impl Interval {
    fn new(start: Timestamp, end: Timestamp) -> std::result::Result<Self, SourceError> {
        if start >= end {
            return Err(SourceError::Invalid);
        }
        Ok(Self { start, end })
    }

    fn overlaps(self, other: Self) -> bool {
        self.start < other.end && other.start < self.end
    }
}

#[derive(Deserialize, Serialize)]
#[serde(rename_all = "camelCase")]
struct DateTimeZone {
    date_time: String,
    time_zone: String,
}

impl DateTimeZone {
    fn utc(at: Timestamp) -> Self {
        Self {
            date_time: at.to_zoned(TimeZone::UTC).datetime().to_string(),
            time_zone: "UTC".into(),
        }
    }

    fn instant(&self) -> std::result::Result<Timestamp, SourceError> {
        if !self.time_zone.eq_ignore_ascii_case("UTC") {
            return Err(SourceError::Invalid);
        }
        let value: DateTime = self.date_time.parse().map_err(|_| SourceError::Invalid)?;
        Ok(value
            .to_zoned(TimeZone::UTC)
            .map_err(|_| SourceError::Invalid)?
            .timestamp())
    }
}

#[derive(Deserialize)]
struct Collection<T> {
    value: Vec<T>,
    #[serde(rename = "@odata.nextLink")]
    next: Option<String>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Schedule {
    #[serde(rename = "scheduleId")]
    address: String,
    availability_view: String,
    error: Option<serde_json::Value>,
}

#[derive(Deserialize, Serialize)]
struct EmailAddress {
    address: String,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    name: String,
}

#[derive(Deserialize, Serialize)]
#[serde(rename_all = "camelCase")]
struct Attendee {
    email_address: EmailAddress,
    #[serde(rename = "type")]
    kind: String,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Event {
    id: String,
    subject: Option<String>,
    transaction_id: Option<String>,
    change_key: Option<String>,
    start: DateTimeZone,
    end: DateTimeZone,
    is_cancelled: bool,
    is_all_day: bool,
    #[serde(default)]
    attendees: Vec<Attendee>,
    web_link: Option<String>,
    body_preview: Option<String>,
}

const EVENT_FIELDS: &str =
    "id,subject,start,end,isCancelled,isAllDay,attendees,webLink,bodyPreview";
const PROOF_FIELDS: &str =
    "id,transactionId,changeKey,start,end,isCancelled,isAllDay,attendees,webLink";

impl CalendarReader for MicrosoftCalendar {
    fn availability(&self, request: &Availability<'_>) -> Result<Vec<Slot>> {
        let start = request.week;
        let end = start.checked_add(7.days())?;
        let zone = TimeZone::get(request.time_zone)?;
        let range = days(start, end, &zone)?;
        let person = request.person.unwrap_or(CALENDAR_OWNER);
        let rejected = |_| SourceError::Rejected(422);
        let requested = request
            .interval
            .map(|value| {
                let window = (
                    Time::strptime("%H:%M", &value.start).map_err(rejected)?,
                    Time::strptime("%H:%M", &value.end).map_err(rejected)?,
                );
                if window.0 >= window.1 {
                    return Err(SourceError::Rejected(422));
                }
                Ok::<_, SourceError>(window)
            })
            .transpose()?;
        let busy = self.account.busy(person, range, self.deadline_ms)?;
        let time = |half: i8| Time::new(half / 2, (half % 2) * 30, 0, 0);
        let standard = (18_i8..34)
            .map(|half| Ok((time(half)?, time(half + 1)?)))
            .collect::<Result<Vec<_>>>()?;
        let windows = requested
            .as_ref()
            .map_or(standard.as_slice(), std::slice::from_ref);
        let mut slots = Vec::new();
        for offset in 0..7 {
            let date = start.checked_add(offset.days())?;
            if date.weekday().to_monday_zero_offset() >= 5 {
                continue;
            }
            for &(from, until) in windows {
                let interval = Interval::new(
                    date.to_datetime(from).to_zoned(zone.clone())?.timestamp(),
                    date.to_datetime(until).to_zoned(zone.clone())?.timestamp(),
                )?;
                if !busy.iter().any(|entry| interval.overlaps(*entry)) {
                    slots.push(Slot {
                        id: self.account.slot(person, request.time_zone, interval)?,
                        date: date.to_string(),
                        time: from.strftime("%H:%M").to_string(),
                        end: Some(until.strftime("%H:%M").to_string()),
                    });
                }
            }
        }
        Ok(slots)
    }

    fn history(
        &self,
        kind: CalendarKind,
        before: Date,
        time_zone: &str,
    ) -> Result<Vec<CalendarOccurrence>> {
        let zone = TimeZone::get(time_zone)?;
        let interval = days(before.checked_sub(28.days())?, before, &zone)?;
        let events = self
            .account
            .calendar_view(interval, EVENT_FIELDS, self.deadline_ms)?;
        let mut occurrences = Vec::new();
        for event in events {
            if event.is_cancelled
                || event.is_all_day
                || !event
                    .subject
                    .as_deref()
                    .is_some_and(|subject| title_kind(subject) == Some(kind))
            {
                continue;
            }
            let start = event.start.instant()?.to_zoned(zone.clone());
            let end = event.end.instant()?.to_zoned(zone.clone());
            if start.date() == end.date() {
                occurrences.push(CalendarOccurrence {
                    date: start.date().to_string(),
                    start: start.strftime("%H:%M").to_string(),
                    end: end.strftime("%H:%M").to_string(),
                });
            }
        }
        Ok(occurrences)
    }

    fn invites(&self, ids: &[String]) -> Result<Vec<Invite>> {
        if ids.is_empty() {
            return Ok(Vec::new());
        }
        Err("Microsoft Calendar invitation responses are not enabled".into())
    }

    fn events(&self, date: Date, time_zone: &str) -> Result<Vec<CalendarEvent>> {
        let zone = TimeZone::get(time_zone)?;
        let interval = days(date, date.checked_add(1.days())?, &zone)?;
        let events = self
            .account
            .calendar_view(interval, EVENT_FIELDS, self.deadline_ms)?;
        events
            .into_iter()
            .filter(|event| !event.is_cancelled && !event.is_all_day)
            .map(|event| {
                let start = event.start.instant()?.to_zoned(zone.clone());
                let end = event.end.instant()?.to_zoned(zone.clone());
                Ok(CalendarEvent {
                    id: event.id,
                    title: event.subject.unwrap_or_else(|| "Calendar event".to_owned()),
                    date: start.date().to_string(),
                    start: start.strftime("%H:%M").to_string(),
                    end: end.strftime("%H:%M").to_string(),
                    agenda: event.body_preview.unwrap_or_default(),
                    attendees: event
                        .attendees
                        .into_iter()
                        .map(|attendee| Person {
                            id: digest(attendee.email_address.address.as_bytes()),
                            name: if attendee.email_address.name.is_empty() {
                                attendee.email_address.address
                            } else {
                                attendee.email_address.name
                            },
                            team: String::new(),
                        })
                        .collect(),
                    documents: Vec::new(),
                    reference: event
                        .web_link
                        .filter(|url| outlook_link(url))
                        .unwrap_or_default(),
                })
            })
            .collect()
    }
}

fn days(start: Date, end: Date, zone: &TimeZone) -> Result<Interval> {
    Ok(Interval::new(
        start
            .to_datetime(Time::midnight())
            .to_zoned(zone.clone())?
            .timestamp(),
        end.to_datetime(Time::midnight())
            .to_zoned(zone.clone())?
            .timestamp(),
    )?)
}

fn title_kind(subject: &str) -> Option<CalendarKind> {
    let title = subject.to_lowercase();
    if title.contains("standup") || title.contains("stand-up") {
        Some(CalendarKind::StandUp)
    } else if title.contains("lunch") {
        Some(CalendarKind::Lunch)
    } else if title.contains("afterwork") || title.contains("after work") {
        Some(CalendarKind::Afterwork)
    } else {
        None
    }
}

fn outlook_link(value: &str) -> bool {
    Url::parse(value).is_ok_and(|url| {
        url.scheme() == "https"
            && matches!(
                url.host_str(),
                Some("outlook.office.com" | "outlook.office365.com" | "outlook.cloud.microsoft")
            )
            && url.username().is_empty()
            && url.password().is_none()
    })
}

impl ActionSource for MicrosoftCalendar {
    fn apply(&self, input: &Apply) -> std::result::Result<Proof, SourceError> {
        let (person, interval) = self.account.interval(input)?;
        if interval.start.as_second() <= now() / 1000
            || self
                .account
                .busy(person, interval, self.deadline_ms)?
                .iter()
                .any(|busy| busy.overlaps(interval))
        {
            return Err(SourceError::Rejected(409));
        }
        // Free/busy can lag behind the calendar, so also read the events on the exact calendar
        // that will receive the booking.
        if self.account.occupied(interval, self.deadline_ms)? {
            return Err(SourceError::Rejected(409));
        }
        let title = match &input.effect {
            Effect::BookEvent {
                kind: Some(CalendarKind::StandUp),
                ..
            } => "Stand-up",
            Effect::BookEvent {
                kind: Some(CalendarKind::Lunch),
                ..
            } => "Lunch",
            Effect::BookEvent {
                kind: Some(CalendarKind::Afterwork),
                ..
            } => "Afterwork",
            _ => "Meeting",
        };
        let attendees = self
            .account
            .connection
            .recipient(person)
            .into_iter()
            .map(|address| Attendee {
                email_address: EmailAddress {
                    address: address.to_owned(),
                    name: String::new(),
                },
                kind: "required".to_owned(),
            })
            .collect::<Vec<_>>();
        let url = self.account.calendar_url("events")?;
        let body = serde_json::json!({
            "subject":title, "start":DateTimeZone::utc(interval.start), "end":DateTimeZone::utc(interval.end),
            "attendees":attendees, "transactionId":input.id,
        });
        let created: Event = request(
            self.account
                .graph_request("POST", &url, self.deadline_ms)?
                .set("Content-Type", "application/json")
                .send_string(&body.to_string()),
        )?;
        self.account.confirmed(input, person, interval, created)
    }

    fn proof(&self, input: &Apply) -> std::result::Result<Option<Proof>, SourceError> {
        let (person, interval) = self.account.interval(input)?;
        let mut events = self
            .account
            .calendar_view(interval, PROOF_FIELDS, self.deadline_ms)?
            .into_iter()
            .filter(|item| item.transaction_id.as_deref() == Some(input.id.as_str()));
        let Some(event) = events.next() else {
            return Ok(None);
        };
        if events.next().is_some() {
            return Err(SourceError::Invalid);
        }
        self.account
            .confirmed(input, person, interval, event)
            .map(Some)
    }
}

impl Account {
    fn confirmed(
        &self,
        input: &Apply,
        person: &str,
        interval: Interval,
        event: Event,
    ) -> std::result::Result<Proof, SourceError> {
        let expected = self
            .connection
            .recipient(person)
            .into_iter()
            .collect::<Vec<_>>();
        if event.id.is_empty()
            || event.transaction_id.as_deref() != Some(input.id.as_str())
            || event.is_cancelled
            || event.is_all_day
            || event.start.instant()? != interval.start
            || event.end.instant()? != interval.end
            || event.attendees.len() != expected.len()
            || !event
                .attendees
                .iter()
                .zip(expected)
                .all(|(item, expected)| {
                    item.kind == "required"
                        && item.email_address.address.eq_ignore_ascii_case(expected)
                })
        {
            return Err(SourceError::Invalid);
        }
        let revision = event
            .change_key
            .filter(|value| !value.is_empty())
            .ok_or(SourceError::Invalid)?;
        let reference = event
            .web_link
            .filter(|url| outlook_link(url))
            .ok_or(SourceError::Invalid)?;
        Ok(Proof {
            action_id: input.id.clone(),
            reference,
            target: event.id,
            revision,
            description: if person == CALENDAR_OWNER {
                "Calendar event booked"
            } else {
                "Invitation booked"
            }
            .to_owned(),
            effect: input.effect.clone(),
        })
    }
}

#[cfg(test)]
mod tests;
