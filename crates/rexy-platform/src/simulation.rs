use crate::sources::{CalendarEvent, Document, DocumentKind, MeetingNote, Person};
use chrono::{Datelike as _, Days, NaiveDate};
use fake::{
    faker::name::en::{FirstName, LastName},
    rand::{rngs::StdRng, seq::SliceRandom as _, RngExt as _, SeedableRng},
    Fake,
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
            let modified = (epoch() - Days::new(rng.random_range(1..=16))).to_string();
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
    pub fn event(&self, date: NaiveDate) -> Option<CalendarEvent> {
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

    pub fn occupied(&self, date: NaiveDate, person: &str) -> Option<(&str, &str)> {
        (self.scheduled(date) && (self.owner.id == person || self.attendee.id == person))
            .then_some((self.start, self.end))
    }

    fn scheduled(&self, date: NaiveDate) -> bool {
        date >= epoch() && date.weekday().num_days_from_monday() == self.weekday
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

fn epoch() -> NaiveDate {
    NaiveDate::from_ymd_opt(2026, 11, 30).unwrap_or(NaiveDate::MIN)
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

pub fn telemetry(seed: u64, service: &str, environment: &str) -> Option<(String, bool)> {
    let services = ["gateway", "search"];
    let index = services
        .iter()
        .position(|candidate| *candidate == service)?;
    let environment_seed = match environment {
        "production" => 1,
        "staging" => 2,
        _ => return None,
    };
    let mut rng = StdRng::seed_from_u64(seed.rotate_left(21) ^ environment_seed);
    let primary = rng.random_range(0..services.len());
    let samples = rng.random_range(35..=180);
    let cause = match service {
        "gateway" => [
            "upstream connection timeouts",
            "a saturated connection pool",
            "an increase in upstream resets",
        ],
        _ => [
            "slow shard queries",
            "queue delays during index refresh",
            "bulk indexing contention",
        ],
    };
    let issue = cause[rng.random_range(0..cause.len())];
    let summary = if primary == index {
        let measure = if environment == "production" {
            "returned errors"
        } else {
            "exceeded the latency budget"
        };
        format!("{samples} requests {measure} in the last 15 minutes. Logs show {issue}.")
    } else {
        format!("The last 15 minutes stayed within baseline. {samples} requests were sampled and no sustained increase was found.")
    };
    Some((summary, primary != index))
}
