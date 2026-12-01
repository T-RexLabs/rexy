use crate::sources::{CalendarEvent, Document, DocumentKind, MeetingNote, Person};
use fake::{
    faker::name::en::{FirstName, LastName},
    rand::{rngs::StdRng, seq::SliceRandom as _, RngExt as _, SeedableRng},
    Fake,
};
use jiff::{
    civil::{date, Date},
    ToSpan as _,
};

pub const VERSION: &str = "workplace-1";

const PROJECTS: [(&str, &str, &str); 6] = [
    (
        "Billing migration",
        "Payments",
        "Check duplicate invoice handling before moving the pilot accounts.",
    ),
    (
        "Merchant onboarding",
        "Customer Operations",
        "Confirm account setup steps with the support team and assign the open cases.",
    ),
    (
        "Search indexing",
        "Core Services",
        "Review stale results and confirm the next index rebuild window.",
    ),
    (
        "Checkout accessibility",
        "Design",
        "Review keyboard and screen-reader findings from the payment step.",
    ),
    (
        "Delivery tracking",
        "Fulfillment",
        "Compare late status updates with the carrier feed before expanding the rollout.",
    ),
    (
        "Account recovery",
        "Identity",
        "Review expired links and confirm the support handoff for locked accounts.",
    ),
];

pub struct Workplace {
    pub people: Vec<Person>,
    pub projects: Vec<Project>,
}

pub struct Project {
    pub key: String,
    pub name: &'static str,
    pub agenda: &'static str,
    pub owner: Person,
    pub attendee: Person,
    pub documents: [Document; 2],
    weekday: u32,
    start: &'static str,
    end: &'static str,
}

impl Workplace {
    pub fn generate(seed: u64) -> Self {
        let mut rng = StdRng::seed_from_u64(seed);
        let mut catalog = PROJECTS;
        catalog.shuffle(&mut rng);
        let mut people = Vec::new();
        let mut projects = Vec::new();
        for (index, (name, team, agenda)) in catalog.into_iter().enumerate() {
            let key = format!("project-{seed}-{index}");
            let owner = colleague(format!("{key}-lead"), team, &mut rng);
            let attendee = colleague(format!("{key}-partner"), team, &mut rng);
            let offset = rng.random_range(1_u64..=16);
            let modified = (epoch() - i64::try_from(offset).unwrap_or_default().days()).to_string();
            let documents = [
                document(
                    &key,
                    name,
                    &owner,
                    agenda,
                    &modified,
                    DocumentKind::Presentation,
                ),
                document(
                    &key,
                    name,
                    &attendee,
                    agenda,
                    &modified,
                    DocumentKind::Document,
                ),
            ];
            let (start, end) =
                [("10:00", "10:30"), ("11:00", "11:30"), ("15:00", "15:30")][index % 3];
            people.extend([owner.clone(), attendee.clone()]);
            projects.push(Project {
                key,
                name,
                agenda,
                owner,
                attendee,
                documents,
                weekday: u32::try_from(index % 5).unwrap_or_default(),
                start,
                end,
            });
        }
        Self { people, projects }
    }
}

impl Project {
    pub fn event(&self, date: Date) -> Option<CalendarEvent> {
        self.scheduled(date).then(|| {
            let id = format!("{}-{date}", self.key);
            CalendarEvent {
                reference: format!("mock://calendar/{id}"),
                id,
                title: format!("{} checkpoint", self.name),
                date: date.to_string(),
                start: self.start.to_owned(),
                end: self.end.to_owned(),
                agenda: self.agenda.to_owned(),
                attendees: vec![self.owner.clone(), self.attendee.clone()],
                documents: self.documents.iter().map(|doc| doc.id.clone()).collect(),
            }
        })
    }

    pub fn occupied(&self, date: Date, person: &str) -> Option<(&str, &str)> {
        (self.scheduled(date) && (self.owner.id == person || self.attendee.id == person))
            .then_some((self.start, self.end))
    }

    fn scheduled(&self, date: Date) -> bool {
        date >= epoch()
            && i64::from(date.weekday().to_monday_zero_offset()) == i64::from(self.weekday)
    }

    pub fn notes(&self, event: &str) -> Option<MeetingNote> {
        let date = event.strip_prefix(&self.key)?.strip_prefix('-')?;
        let verified = self.event(crate::calendar::date(date)?)?;
        (verified.id == event).then(|| MeetingNote {
            text: format!(
                "{} will bring the latest checklist. {}",
                self.owner.name, self.agenda
            ),
            source: "Workplace chat".into(),
            reference: format!("mock://messages/{event}"),
        })
    }
}

fn epoch() -> Date {
    date(2026, 11, 30)
}

fn colleague(id: String, team: &str, rng: &mut StdRng) -> Person {
    let first: String = FirstName().fake_with_rng(rng);
    let last: String = LastName().fake_with_rng(rng);
    Person {
        id,
        name: format!("{first} {last}"),
        team: team.to_owned(),
    }
}

fn document(
    project: &str,
    title: &str,
    shared_by: &Person,
    agenda: &str,
    modified: &str,
    kind: DocumentKind,
) -> Document {
    let (suffix, label, source) = match kind {
        DocumentKind::Presentation => ("review", "review deck", "Workplace files"),
        DocumentKind::Document => ("notes", "handoff notes", "Workplace chat"),
        DocumentKind::Spreadsheet => ("checks", "checklist", "Workplace files"),
    };
    let id = format!("{project}-{suffix}");
    Document {
        reference: format!("mock://documents/{id}"),
        id,
        title: format!("{title} {label}"),
        kind,
        shared_by: shared_by.clone(),
        source: source.into(),
        last_opened: None,
        last_modified: modified.into(),
        summary: format!(
            "{} shared the {label} for the team checkpoint. {agenda}",
            shared_by.name
        ),
    }
}

struct TelemetryWindow {
    at: i64,
    total: u32,
    failures: u32,
    p95: u32,
    baseline_p95: u32,
}

struct IncidentPattern {
    elevated: bool,
    dependency: &'static str,
    route: &'static str,
    code: &'static str,
}

impl IncidentPattern {
    fn log(&self, count: u32) -> crate::sources::Measurement {
        let Self {
            dependency,
            route,
            code,
            ..
        } = self;
        let entry = if count > 0 {
            format!(r#"level=error route="{route}" upstream={dependency} error={code} status=502"#)
        } else {
            format!(r#"level=info route="{route}" upstream={dependency} status=200"#)
        };
        crate::sources::Measurement::Logs {
            code: (*code).into(),
            count,
            dependency: (*dependency).into(),
            entry,
        }
    }

    fn release(&self, service: &str, at: i64) -> crate::sources::Measurement {
        let description = if self.elevated {
            format!(
                "The rollout changed the connection settings for {}.",
                self.dependency
            )
        } else {
            "Routine deployment. The on-call handover reports no open incident.".into()
        };
        crate::sources::Measurement::Change {
            version: format!(
                "{service}-{}",
                700 + at.div_euclid(5_580_000).rem_euclid(93)
            ),
            description,
        }
    }
}

fn telemetry_window(
    seed: u64,
    service: &str,
    environment: &str,
    time: i64,
) -> Option<(TelemetryWindow, IncidentPattern)> {
    let index = ["gateway", "search"]
        .iter()
        .position(|name| *name == service)?;
    let environment_seed = match environment {
        "production" => 1,
        "staging" => 2,
        _ => return None,
    };
    let minute = time.div_euclid(60_000);
    let at = minute.saturating_mul(60_000);
    let mut scenario = StdRng::seed_from_u64(seed.rotate_left(21) ^ environment_seed);
    let affected = if matches!(seed, 42 | 43) {
        0
    } else {
        scenario.random_range(0..2)
    };
    let bucket = u64::try_from(minute).unwrap_or_default();
    let mut rng = StdRng::seed_from_u64(
        seed.rotate_left(21)
            ^ environment_seed
            ^ bucket.rotate_left(9)
            ^ if index == 0 { 0 } else { 0x523B_792F },
    );
    let total = rng.random_range(2_400..=5_200);
    let failures: u32 = if index == affected {
        rng.random_range(95..=180)
    } else {
        rng.random_range(2..=8)
    };
    let baseline_p95 = if index == 0 { 175 } else { 200 };
    let p95 = if index == affected {
        rng.random_range(680..=920)
    } else {
        baseline_p95 + rng.random_range(0..=23)
    };
    let (dependency, route, code) = if service == "gateway" {
        [
            ("payments-api", "POST /v1/checkout", "UPSTREAM_TIMEOUT"),
            ("identity-api", "POST /v1/session", "UPSTREAM_RESET"),
        ][scenario.random_range(0..2)]
    } else {
        [
            ("index-eu", "GET /v2/search", "SHARD_TIMEOUT"),
            ("query-cache", "GET /v2/search", "POOL_EXHAUSTED"),
        ][scenario.random_range(0..2)]
    };
    Some((
        TelemetryWindow {
            at,
            total,
            failures,
            p95,
            baseline_p95,
        },
        IncidentPattern {
            elevated: index == affected,
            dependency,
            route,
            code,
        },
    ))
}

pub fn telemetry(
    seed: u64,
    service: &str,
    environment: &str,
    time: i64,
) -> Option<crate::sources::Sample> {
    use crate::sources::{Measurement, Observation, Sample};

    let (window, pattern) = telemetry_window(seed, service, environment, time)?;
    let TelemetryWindow {
        at,
        total,
        failures,
        p95,
        baseline_p95,
    } = window;
    let event_count = if pattern.elevated {
        failures.saturating_sub(12)
    } else {
        0
    };
    let collect = |connector: &str, path: &str, observed_at, value| Observation {
        reference: match connector {
            "slack" => format!("mock://slack/core-services/{service}-updates"),
            _ => format!("mock://{connector}/{environment}/{service}/{path}"),
        },
        connector: connector.into(),
        observed_at,
        value,
    };
    let metric_path = if environment == "production" {
        "error-rate"
    } else {
        "latency"
    };
    let records = vec![
        collect(
            "prometheus",
            metric_path,
            at,
            Measurement::Requests {
                requests: total,
                failed: failures,
                baseline_requests: 4_000,
                baseline_failed: 8,
                p95_ms: p95,
                baseline_p95_ms: baseline_p95,
            },
        ),
        collect("loki", "recent", at, pattern.log(event_count)),
        collect(
            "grafana",
            "overview",
            at,
            Measurement::Trend {
                previous_p95_ms: baseline_p95 + 12,
                current_p95_ms: p95,
            },
        ),
        collect(
            "sentry",
            "issues",
            at,
            Measurement::Incident {
                code: pattern.code.into(),
                occurrences: event_count,
                route: pattern.route.into(),
            },
        ),
        collect(
            "slack",
            "release-activity",
            at.saturating_sub(20 * 60_000),
            pattern.release(service, at),
        ),
    ];
    Some(Sample {
        service: service.into(),
        environment: environment.into(),
        window_end: at,
        records,
    })
}

pub struct PipelineRun {
    pub name: String,
    pub branch: String,
    pub conclusion: &'static str,
}

pub fn pipeline(seed: u64, repository: &str) -> Vec<PipelineRun> {
    let identity = repository
        .bytes()
        .fold(seed, |state, byte| state.rotate_left(5) ^ u64::from(byte));
    let mut rng = StdRng::seed_from_u64(identity);
    let suite = if repository.ends_with("/ledger") {
        "Ledger reconciliation"
    } else {
        "Metrics ingestion"
    };
    vec![
        PipelineRun {
            name: format!("{suite} integration"),
            branch: "main".into(),
            conclusion: "failure",
        },
        PipelineRun {
            name: format!("{suite} compatibility"),
            branch: format!("release/2026.{}", rng.random_range(10..=12)),
            conclusion: "failure",
        },
        PipelineRun {
            name: format!("{suite} unit tests"),
            branch: "main".into(),
            conclusion: "success",
        },
    ]
}
