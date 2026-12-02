use crate::Result;
use serde::{de::DeserializeOwned, Deserialize, Serialize};
use std::{io::Read as _, sync::Arc, time::Duration};

mod calendar;
mod directory;
mod microsoft;
mod telemetry;

use self::calendar::SimulationCalendar;
pub use self::calendar::{Availability, CalendarSources};
use self::directory::{DirectorySources, DocumentSources};
pub(crate) use self::microsoft::sign_in as sign_in_microsoft_calendar;
pub use self::telemetry::{Measurement, Observation, Sample, TelemetrySources};

#[derive(Clone, Copy, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum ConnectionKind {
    Simulation,
    Connected,
}

pub const CALENDAR_OWNER: &str = "calendar-owner";

#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
pub struct Person {
    pub id: String,
    pub name: String,
    pub team: String,
}

#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
pub struct Slot {
    pub id: String,
    pub date: String,
    pub time: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub end: Option<String>,
}

#[derive(Clone, Copy, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum CalendarKind {
    StandUp,
    Lunch,
    Afterwork,
}

#[derive(Clone, Debug, Deserialize, Serialize)]
pub struct CalendarOccurrence {
    pub date: String,
    pub start: String,
    pub end: String,
}

#[derive(Clone, Debug, Deserialize, Serialize)]
pub struct CalendarInterval {
    pub start: String,
    pub end: String,
}

#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
pub struct Invite {
    pub id: String,
    pub title: String,
    pub slot: String,
    pub revision: u32,
    pub recorded: bool,
    pub recurring: bool,
    pub stakeholder: bool,
    pub current_response: Option<Rsvp>,
}

#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
pub struct Document {
    pub id: String,
    pub title: String,
    pub kind: DocumentKind,
    pub shared_by: Person,
    pub source: String,
    pub last_opened: Option<String>,
    pub last_modified: String,
    pub reference: String,
    pub summary: String,
}

impl Document {
    pub fn activity_date(&self) -> &str {
        self.last_opened.as_deref().unwrap_or(&self.last_modified)
    }
}

#[derive(Clone, Copy, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum DocumentKind {
    Presentation,
    Document,
    Spreadsheet,
}

#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
pub struct CalendarEvent {
    pub id: String,
    pub title: String,
    pub date: String,
    pub start: String,
    pub end: String,
    pub agenda: String,
    pub attendees: Vec<Person>,
    pub documents: Vec<String>,
    pub reference: String,
}

#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
pub struct MeetingNote {
    pub text: String,
    pub source: String,
    pub reference: String,
}

#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
pub struct Signal {
    pub service: String,
    pub environment: String,
    pub revision: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub incident: Option<String>,
    pub fresh: bool,
    pub recovered: bool,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub summary: String,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub references: Vec<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub evidence: Vec<telemetry::Evidence>,
}

#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
pub struct Scope {
    pub team: String,
    pub services: Vec<String>,
}

#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(tag = "type", rename_all = "snake_case", deny_unknown_fields)]
pub enum Event {
    CalendarConflict {
        invites: Vec<String>,
    },
    LatencyAlert {
        service: String,
        environment: String,
    },
}

impl Event {
    pub fn kind(&self) -> &'static str {
        match self {
            Self::CalendarConflict { .. } => "calendar.conflict",
            Self::LatencyAlert { .. } => "alert.latency",
        }
    }
}

#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(deny_unknown_fields)]
pub struct Delivery {
    pub id: String,
    pub event: Event,
}

#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Rsvp {
    Tentative,
    Accepted,
}

#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(tag = "type", rename_all = "snake_case", deny_unknown_fields)]
pub enum Effect {
    Book {
        person: String,
        slot: String,
    },
    BookEvent {
        person: String,
        slots: Vec<String>,
        time_zone: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        kind: Option<CalendarKind>,
    },
    Respond {
        invite: String,
        revision: u32,
        response: Rsvp,
    },
    Notify {
        destination: String,
        message: String,
    },
}

impl Effect {
    pub fn capability(&self) -> &'static str {
        match self {
            Self::Book { .. } => "calendar.book",
            Self::BookEvent { .. } => "calendar.book_event",
            Self::Respond { .. } => "calendar.respond",
            Self::Notify { .. } => "notification.deliver",
        }
    }
}

#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
pub struct Apply {
    pub id: String,
    pub effect: Effect,
}

#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
pub struct Proof {
    pub action_id: String,
    pub target: String,
    pub revision: String,
    pub reference: String,
    pub description: String,
    pub effect: Effect,
}

#[derive(Clone, Debug, Deserialize, Serialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum Query {
    People {
        name: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        team: Option<String>,
    },
    Availability {
        person: Option<String>,
        week: Option<String>,
        interval: Option<CalendarInterval>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        time_zone: Option<String>,
    },
    CalendarHistory {
        kind: CalendarKind,
        before: String,
        time_zone: String,
    },
    Invites {
        ids: Vec<String>,
    },
    Documents {
        sender: Option<String>,
    },
    CalendarEvents {
        date: String,
        time_zone: String,
    },
    MeetingNotes {
        event: String,
    },
    Scope,
    Telemetry {
        service: String,
        environment: String,
    },
}

#[derive(Clone)]
pub struct Sources {
    simulation: HttpSimulation,
    microsoft_calendar: Option<microsoft::MicrosoftCalendar>,
    pub calendar: CalendarSources,
    pub directory: DirectorySources,
    pub documents: DocumentSources,
    pub telemetry: TelemetrySources,
    calendar_actions: Arc<dyn ActionSource>,
    notifications: Arc<dyn ActionSource>,
}

trait ActionSource: Send + Sync {
    fn apply(&self, input: &Apply) -> std::result::Result<Proof, SourceError>;
    fn proof(&self, input: &Apply) -> std::result::Result<Option<Proof>, SourceError>;
}

#[derive(Clone)]
struct HttpSimulation {
    origin: String,
    token: String,
    client: ureq::Agent,
    /// Unix milliseconds after which no request may still be running.
    deadline_ms: Option<i64>,
}

const REQUEST_TIMEOUT: Duration = Duration::from_secs(2);

#[derive(Debug, thiserror::Error)]
pub enum SourceError {
    #[error("Connected source rejected the request ({0})")]
    Rejected(u16),
    #[error("Connected source is unavailable")]
    Unavailable,
    #[error("Connected source returned an invalid response")]
    Invalid,
}

impl Sources {
    pub fn new(origin: String, token: String) -> Self {
        Self::from_simulation(HttpSimulation::new(origin, token))
    }

    fn from_simulation(simulation: HttpSimulation) -> Self {
        Self {
            microsoft_calendar: None,
            calendar: CalendarSources::new(SimulationCalendar(simulation.clone()), Vec::new()),
            directory: DirectorySources::simulation(simulation.clone()),
            documents: DocumentSources::simulation(simulation.clone()),
            telemetry: TelemetrySources::simulation(simulation.clone()),
            calendar_actions: Arc::new(simulation.clone()),
            notifications: Arc::new(simulation.clone()),
            simulation,
        }
    }

    /// Returns these sources with every request bounded by `deadline_ms` (Unix milliseconds).
    ///
    /// A worker tool reads through these so it returns before its lease expires: each
    /// request is cut short at the deadline, and none starts once the deadline has passed.
    #[must_use]
    pub fn before(&self, deadline_ms: i64) -> Self {
        let mut simulation = self.simulation.clone();
        simulation.deadline_ms = Some(deadline_ms);
        let mut sources = Self::from_simulation(simulation);
        if let Some(calendar) = &self.microsoft_calendar {
            sources.select_microsoft_calendar(calendar.before(deadline_ms));
        }
        sources
    }

    #[cfg(test)]
    pub(crate) fn with_proof_source(
        mut self,
        proof: impl Fn(&str) -> std::result::Result<Option<Proof>, SourceError> + Send + Sync + 'static,
    ) -> Self {
        struct Fixed<F>(F);
        impl<F> ActionSource for Fixed<F>
        where
            F: Fn(&str) -> std::result::Result<Option<Proof>, SourceError> + Send + Sync,
        {
            fn apply(&self, _: &Apply) -> std::result::Result<Proof, SourceError> {
                Err(SourceError::Unavailable)
            }
            fn proof(&self, input: &Apply) -> std::result::Result<Option<Proof>, SourceError> {
                (self.0)(&input.id)
            }
        }
        self.calendar_actions = Arc::new(Fixed(proof));
        self
    }

    pub fn microsoft_configured(state: &std::path::Path) -> Result<bool> {
        microsoft::configured(state)
    }

    pub fn inspect_microsoft_calendar(state: &std::path::Path) -> Result<bool> {
        microsoft::inspect(state)
    }

    pub fn with_microsoft_calendar(mut self, state: &std::path::Path, key: &str) -> Result<Self> {
        if let Some(calendar) = microsoft::MicrosoftCalendar::load(state, key)? {
            self.select_microsoft_calendar(calendar);
        }
        Ok(self)
    }

    fn select_microsoft_calendar(&mut self, calendar: microsoft::MicrosoftCalendar) {
        self.calendar = CalendarSources::new(calendar.clone(), Vec::new());
        self.directory = DirectorySources::new(calendar.clone());
        self.calendar_actions = Arc::new(calendar.clone());
        self.microsoft_calendar = Some(calendar);
    }

    pub fn apply(&self, input: &Apply) -> std::result::Result<Proof, SourceError> {
        self.action_source(&input.effect).apply(input)
    }

    pub fn proof(&self, input: &Apply) -> std::result::Result<Option<Proof>, SourceError> {
        self.action_source(&input.effect).proof(input)
    }

    fn action_source(&self, effect: &Effect) -> &dyn ActionSource {
        match effect {
            Effect::Notify { .. } => self.notifications.as_ref(),
            _ => self.calendar_actions.as_ref(),
        }
    }

    pub fn scenario(&self, name: &str) -> Result<Delivery> {
        Ok(self.simulation.post(
            "/v1/scenario",
            &Scenario {
                name: name.to_owned(),
            },
        )?)
    }
}

impl HttpSimulation {
    fn new(origin: String, token: String) -> Self {
        Self {
            origin,
            token,
            client: ureq::AgentBuilder::new()
                .redirects(0)
                .timeout(REQUEST_TIMEOUT)
                .build(),
            deadline_ms: None,
        }
    }

    fn read<T: DeserializeOwned>(&self, input: &Query) -> Result<T> {
        Ok(self.post("/v1/query", input)?)
    }

    fn post<T: DeserializeOwned>(
        &self,
        path: &str,
        input: &impl Serialize,
    ) -> std::result::Result<T, SourceError> {
        let body = serde_json::to_string(input).map_err(|_| SourceError::Invalid)?;
        let timeout = request_timeout(self.deadline_ms, REQUEST_TIMEOUT)?;
        decode(
            self.client
                .post(&format!("{}{path}", self.origin))
                .timeout(timeout)
                .set("Authorization", &format!("Bearer {}", self.token))
                .set("Content-Type", "application/json")
                .send_string(&body),
        )
    }
}

impl ActionSource for HttpSimulation {
    fn apply(&self, input: &Apply) -> std::result::Result<Proof, SourceError> {
        self.post("/v1/actions", input)
    }

    fn proof(&self, input: &Apply) -> std::result::Result<Option<Proof>, SourceError> {
        let path = format!("{}/v1/actions/{}", self.origin, input.id);
        match self
            .client
            .get(&path)
            .timeout(request_timeout(self.deadline_ms, REQUEST_TIMEOUT)?)
            .set("Authorization", &format!("Bearer {}", self.token))
            .call()
        {
            Err(ureq::Error::Status(404, _)) => Ok(None),
            result => decode(result).map(Some),
        }
    }
}

#[derive(Deserialize, Serialize)]
pub struct Scenario {
    pub name: String,
}

/// Caps a new provider request at the time left in the run.
fn request_timeout(
    deadline_ms: Option<i64>,
    timeout: Duration,
) -> std::result::Result<Duration, SourceError> {
    let Some(deadline_ms) = deadline_ms else {
        return Ok(timeout);
    };
    let now_ms = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .ok()
        .and_then(|now| i64::try_from(now.as_millis()).ok())
        .ok_or(SourceError::Unavailable)?;
    let remaining = u64::try_from(deadline_ms.saturating_sub(now_ms))
        .ok()
        .filter(|remaining| *remaining > 0)
        .ok_or(SourceError::Unavailable)?;
    Ok(timeout.min(Duration::from_millis(remaining)))
}

fn decode<T: DeserializeOwned>(
    response: std::result::Result<ureq::Response, ureq::Error>,
) -> std::result::Result<T, SourceError> {
    let response = response.map_err(|error| match error {
        ureq::Error::Status(status, _) if status < 500 => SourceError::Rejected(status),
        _ => SourceError::Unavailable,
    })?;
    let mut bytes = Vec::new();
    response
        .into_reader()
        .take(262_145)
        .read_to_end(&mut bytes)
        .map_err(|_| SourceError::Unavailable)?;
    if bytes.len() > 262_144 {
        return Err(SourceError::Invalid);
    }
    serde_json::from_slice(&bytes).map_err(|_| SourceError::Invalid)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::{
        io::{BufRead, BufReader, Write},
        net::TcpListener,
        thread,
        time::{Instant, SystemTime, UNIX_EPOCH},
    };

    #[test]
    fn reads_stop_at_the_deadline_instead_of_the_request_timeout() -> Result<()> {
        let listener = TcpListener::bind(("127.0.0.1", 0))?;
        let origin = format!("http://{}", listener.local_addr()?);
        let server = thread::spawn(move || -> std::io::Result<()> {
            let (mut socket, _) = listener.accept()?;
            let mut line = String::new();
            BufReader::new(&socket).read_line(&mut line)?;
            thread::sleep(Duration::from_millis(1_500));
            let body = r#"{"team":"checkout","services":["gateway"]}"#;
            let _ = write!(
                socket,
                "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\n\r\n{body}",
                body.len()
            );
            Ok(())
        });
        let now = i64::try_from(SystemTime::now().duration_since(UNIX_EPOCH)?.as_millis())?;
        let started = Instant::now();
        let result = Sources::new(origin, "token".into())
            .before(now + 300)
            .telemetry
            .scope();
        let elapsed = started.elapsed();
        server.join().map_err(|_| "server thread failed")??;
        assert!(result.is_err());
        assert!(elapsed < Duration::from_millis(1_000), "took {elapsed:?}");
        Ok(())
    }

    #[test]
    fn a_passed_deadline_sends_no_request() -> Result<()> {
        let listener = TcpListener::bind(("127.0.0.1", 0))?;
        listener.set_nonblocking(true)?;
        let origin = format!("http://{}", listener.local_addr()?);
        let now = i64::try_from(SystemTime::now().duration_since(UNIX_EPOCH)?.as_millis())?;
        let result = Sources::new(origin, "token".into())
            .before(now - 1)
            .telemetry
            .scope();
        assert!(result.is_err());
        assert!(listener.accept().is_err(), "a request reached the source");
        Ok(())
    }
}
