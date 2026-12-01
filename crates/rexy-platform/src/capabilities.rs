use crate::{
    calendar::{self, CalendarContext, Meeting},
    connections::{self, ResourceGrant, READ_FAILED_CHECKS},
    data::{Investigation, Notification, Plan, Policy},
    decision::{Decider, Prediction},
    sources::{
        CalendarEvent, Document, DocumentKind, Effect, Event, Person, Rsvp, Signal, Sources,
    },
    Result,
};
use rusqlite::Connection;
use serde::{Deserialize, Serialize};

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Draft {
    pub id: String,
    pub revision: u32,
    pub text: String,
    pub attendee: Option<String>,
    pub capability: Option<String>,
    #[serde(default)]
    pub refine: bool,
    pub calendar: Option<CalendarContext>,
}

#[derive(Serialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum Card {
    Meeting(Box<Meeting>),
    Presentations {
        documents: Vec<Document>,
        sender: Option<Person>,
    },
    Documents {
        documents: Vec<Document>,
        sender: Option<Person>,
    },
    MeetingBrief {
        date: String,
        time_zone: String,
        events: Vec<CalendarEvent>,
    },
    Investigation {
        scope: Option<Investigation>,
        sources: Vec<Signal>,
    },
    FailedChecks {
        resources: Vec<ResourceGrant>,
    },
}

pub struct DraftContext<'a> {
    pub sources: &'a Sources,
    pub db: &'a Connection,
    pub checks_available: bool,
}

pub struct DraftCapability {
    pub id: &'static str,
    pub description: &'static str,
    matches: fn(&str) -> bool,
    prepare: fn(&Draft, &str, &DraftContext<'_>, Option<&Decider>) -> Result<Card>,
}

const DOCUMENT_LOOKUP: &str = "documents.find";

pub const DRAFTS: &[DraftCapability] = &[
    DraftCapability {
        id: crate::brief::PREPARE,
        description: "Prepare a brief for an existing calendar meeting.",
        matches: crate::brief::matches,
        prepare: |draft, text, context, _| crate::brief::preview(draft, text, context.sources),
    },
    DraftCapability {
        id: "calendar.availability",
        description: "Find a person and available dates for a meeting.",
        matches: |text| {
            !crate::brief::matches(text)
                && ([
                    "meeting",
                    "lunch",
                    "lunchtime",
                    "appointment",
                    "offsite",
                    "standup",
                    "afterwork",
                ]
                .iter()
                .any(|kind| word(text, kind))
                    || text.contains("stand-up")
                    || text.contains("stand up")
                    || text.contains("after work")
                    || text.contains("after-work")
                    || (word(text, "event") && (word(text, "book") || word(text, "schedule")))
                    || (word(text, "time") && word(text, "with") && word(text, "find")))
        },
        prepare: |draft, text, context, decider| {
            calendar::meeting(draft, text, context.sources, decider)
        },
    },
    DraftCapability {
        id: "telemetry.investigate",
        description: "Investigate application errors, outages, or latency.",
        matches: |text| {
            ["errors", "outage", "latency"]
                .iter()
                .any(|item| word(text, item))
        },
        prepare: telemetry,
    },
    DraftCapability {
        id: DOCUMENT_LOOKUP,
        description:
            "Retrieve existing documents, presentations, or spreadsheets the user wants to find.",
        matches: |text| {
            [
                "document",
                "documents",
                "file",
                "files",
                "presentation",
                "presentations",
                "spreadsheet",
                "spreadsheets",
            ]
            .iter()
            .any(|kind| word(text, kind))
                || (["find", "search", "show"]
                    .iter()
                    .any(|verb| word(text, verb))
                    && ["brief", "report", "notes"]
                        .iter()
                        .any(|kind| word(text, kind)))
        },
        prepare: documents,
    },
    DraftCapability {
        id: READ_FAILED_CHECKS,
        description: "Read failed CI checks for a connected repository.",
        matches: |text| {
            [
                "failed checks",
                "failing checks",
                "failed ci",
                "failed builds",
                "failed workflow runs",
            ]
            .iter()
            .any(|phrase| text.contains(phrase))
        },
        prepare: |_, _, context, _| {
            Ok(Card::FailedChecks {
                resources: if context.checks_available {
                    connections::view(context.db)?
                        .resources
                        .into_iter()
                        .filter(|grant| grant.active)
                        .collect()
                } else {
                    Vec::new()
                },
            })
        },
    },
];

pub struct DraftRoute {
    pub candidates: Vec<&'static str>,
    pub chosen: Option<&'static str>,
    pub prediction: Option<Prediction>,
    pub card: Option<Card>,
}

pub fn route_draft(
    draft: &Draft,
    context: &DraftContext<'_>,
    decider: Option<&Decider>,
    preferences: &[String],
    routing: Routing,
) -> Result<DraftRoute> {
    let text = draft.text.to_lowercase();
    let (eligible, chosen, prediction) = choose_draft(draft, &text, decider, preferences, routing);
    let refinement = decider.filter(|provider| draft.refine && provider.accepts_drafts());
    let card = chosen
        .map(|entry| (entry.prepare)(draft, &text, context, refinement))
        .transpose()?;
    Ok(DraftRoute {
        candidates: eligible.iter().map(|entry| entry.id).collect(),
        chosen: chosen.map(|entry| entry.id),
        prediction,
        card,
    })
}

pub fn route_message(
    draft: &Draft,
    context: &DraftContext<'_>,
    decider: Option<&Decider>,
) -> Result<DraftRoute> {
    let text = draft.text.to_lowercase();
    let prediction = decider.map(|provider| {
        let mut choices: Vec<_> = available_cards(&text)
            .map(|entry| (entry.id, entry.description))
            .collect();
        choices.push(("other", "Continue in conversation without a card."));
        provider.predict(
            &draft.text,
            "Choose a card only when it directly serves the user's submitted request. Route explanations, references to prior replies, and requests to revise or create an output to conversation, unless the user clearly asks for a new action supported by a card.",
            &choices,
        )
    });
    let chosen = match &prediction {
        Some(prediction) => prediction
            .choice()
            .and_then(|id| DRAFTS.iter().find(|entry| entry.id == id)),
        None => offline_card(&text),
    };
    let card = chosen
        .map(|entry| (entry.prepare)(draft, &text, context, decider))
        .transpose()?;
    let chosen = chosen.map(|entry| entry.id);
    Ok(DraftRoute {
        candidates: chosen.into_iter().collect(),
        chosen,
        prediction,
        card,
    })
}

fn offline_card(text: &str) -> Option<&'static DraftCapability> {
    let words: Vec<_> = text
        .split(|ch: char| !ch.is_alphanumeric())
        .filter(|word| !word.is_empty())
        .collect();
    let has = |choices: &[&str]| choices.iter().any(|choice| words.contains(choice));
    if has(&["not", "never", "don"]) || crate::work::requested_output(text).is_some() {
        return None;
    }
    available_cards(text).find(|entry| {
        (entry.matches)(text)
            && match entry.id {
                crate::brief::PREPARE => true,
                "calendar.availability" => has(&["book", "schedule", "find"]),
                "telemetry.investigate" => {
                    has(&["investigate", "diagnose"])
                        || (has(&["production", "staging"]) && has(&["causing"]))
                }
                DOCUMENT_LOOKUP | READ_FAILED_CHECKS => has(&["find", "search", "show", "list"]),
                _ => false,
            }
    })
}

fn asks_to_prepare(text: &str) -> bool {
    ["prep", "prepare", "preparing"]
        .iter()
        .any(|verb| word(text, verb))
}

fn asks_to_look_up(text: &str) -> bool {
    ["find", "search", "show", "list", "locate", "retrieve"]
        .iter()
        .any(|verb| word(text, verb))
        || ["looking for", "look up", "pull up"]
            .iter()
            .any(|phrase| text.contains(phrase))
}

fn available_cards(text: &str) -> impl Iterator<Item = &'static DraftCapability> {
    let preparing = asks_to_prepare(text);
    let looking_up = asks_to_look_up(text);
    DRAFTS
        .iter()
        .filter(move |entry| entry.id != DOCUMENT_LOOKUP || !preparing || looking_up)
}

#[derive(Clone, Copy, Default)]
pub enum Routing {
    #[default]
    FirstMatch,
    DocumentLookup,
}

impl Routing {
    pub fn from_revision(revision: &str) -> Self {
        match revision {
            crate::improvements::CANDIDATE => Self::DocumentLookup,
            _ => Self::FirstMatch,
        }
    }
}

fn choose_draft(
    draft: &Draft,
    text: &str,
    decider: Option<&Decider>,
    preferences: &[String],
    routing: Routing,
) -> (
    Vec<&'static DraftCapability>,
    Option<&'static DraftCapability>,
    Option<Prediction>,
) {
    // A draft can offer a prep session while leaving ambiguous submissions to conversation.
    let prep_session = word(text, "presentation")
        && asks_to_prepare(text)
        && !asks_to_look_up(text)
        && !["not", "never"].iter().any(|term| word(text, term))
        && !text.contains("don't")
        && !text.contains("don’t")
        && calendar::has_attendee_on_weekday(text);
    let mut eligible: Vec<_> = available_cards(text)
        .filter(|entry| {
            (entry.matches)(text) || (prep_session && entry.id == "calendar.availability")
        })
        .collect();
    eligible.sort_by_key(|entry| !preferences.iter().any(|id| id == entry.id));
    let explicit = DRAFTS
        .iter()
        .find(|entry| draft.capability.as_deref() == Some(entry.id));
    let calendar_only = eligible.len() == 1 && eligible[0].id == "calendar.availability";
    let refinement = decider.filter(|provider| draft.refine && provider.accepts_drafts());
    let prediction = if explicit.is_some() || calendar_only || text.trim().is_empty() {
        None
    } else {
        refinement.map(|provider| {
            let mut choices: Vec<_> = available_cards(text)
                .map(|entry| (entry.id, entry.description))
                .collect();
            choices.push(("other", "The draft has no clear connected capability yet."));
            provider.predict(
                &draft.text,
                "Choose the capability that would best help with this unfinished draft.",
                &choices,
            )
        })
    };
    let preferred = eligible
        .iter()
        .copied()
        .find(|entry| preferences.iter().any(|id| id == entry.id));
    let model = prediction
        .as_ref()
        .and_then(Prediction::choice)
        .and_then(|id| DRAFTS.iter().find(|entry| entry.id == id));
    let document_lookup = (matches!(routing, Routing::DocumentLookup)
        && ["find", "search", "show"]
            .iter()
            .any(|verb| word(text, verb))
        && [
            "document",
            "documents",
            "file",
            "files",
            "presentation",
            "presentations",
            "spreadsheet",
            "spreadsheets",
            "notes",
            "report",
        ]
        .iter()
        .any(|kind| word(text, kind))
        && !["book", "schedule", "investigate", "diagnose", "prepare"]
            .iter()
            .any(|verb| word(text, verb))
        && eligible.len() == 2
        && eligible
            .iter()
            .any(|entry| entry.id == "calendar.availability"))
    .then(|| {
        eligible
            .iter()
            .copied()
            .find(|entry| entry.id == DOCUMENT_LOOKUP)
    })
    .flatten();
    let chosen = explicit
        .or(preferred)
        .or(model)
        .or(document_lookup)
        .or_else(|| eligible.first().copied());
    (eligible, chosen, prediction)
}

/// Replay the deterministic selection step without preparing a card or contacting a connector.
pub fn simulate_draft(
    draft: &Draft,
    preferences: &[String],
    routing: Routing,
) -> Option<&'static str> {
    choose_draft(
        draft,
        &draft.text.to_lowercase(),
        None,
        preferences,
        routing,
    )
    .1
    .map(|entry| entry.id)
}

pub(crate) fn word(text: &str, expected: &str) -> bool {
    text.split(|char: char| !char.is_alphanumeric())
        .any(|value| value == expected)
}

fn suffix<'a>(text: &'a str, marker: &str) -> Option<&'a str> {
    let (_, value) = text.rsplit_once(marker)?;
    let value = value.trim_matches(|char: char| !char.is_alphanumeric());
    (!value.is_empty()).then_some(value)
}

fn documents(
    _draft: &Draft,
    text: &str,
    context: &DraftContext<'_>,
    _: Option<&Decider>,
) -> Result<Card> {
    let sources = context.sources;
    let sender_query = suffix(text, " shared by ")
        .or_else(|| suffix(text, " sent by "))
        .or_else(|| suffix(text, " from "))
        .or_else(|| suffix(text, " sent by"))
        .or_else(|| suffix(text, " by "));
    let sender = sender_query
        .map(|name| sources.directory.people(name, None))
        .transpose()?
        .and_then(|people| (people.len() == 1).then(|| people[0].clone()));
    let mut documents = if sender_query.is_some() && sender.is_none() {
        Vec::new()
    } else {
        sources
            .documents
            .documents(sender.as_ref().map(|person| person.id.as_str()))?
    };
    documents.sort_by(|left, right| {
        right
            .activity_date()
            .cmp(left.activity_date())
            .then_with(|| left.title.cmp(&right.title))
    });
    if word(text, "presentation") || word(text, "presentations") {
        documents.retain(|doc| doc.kind == DocumentKind::Presentation);
        Ok(Card::Presentations { documents, sender })
    } else {
        if word(text, "spreadsheet") || word(text, "spreadsheets") {
            documents.retain(|doc| doc.kind == DocumentKind::Spreadsheet);
        }
        let query = [" shared by", " sent by", " from ", " by "]
            .iter()
            .find_map(|marker| text.split_once(marker).map(|(before, _)| before))
            .unwrap_or(text);
        let keywords: Vec<_> = query
            .split(|ch: char| !ch.is_alphanumeric())
            .filter(|value| {
                !value.is_empty()
                    && ![
                        "i",
                        "m",
                        "am",
                        "looking",
                        "for",
                        "a",
                        "an",
                        "the",
                        "all",
                        "me",
                        "my",
                        "some",
                        "latest",
                        "recent",
                        "find",
                        "show",
                        "search",
                        "please",
                        "can",
                        "could",
                        "you",
                        "shared",
                        "sent",
                        "document",
                        "documents",
                        "file",
                        "files",
                        "spreadsheet",
                        "spreadsheets",
                    ]
                    .contains(value)
            })
            .collect();
        documents.retain(|doc| {
            let title = doc.title.to_lowercase();
            keywords.iter().all(|keyword| title.contains(keyword))
        });
        Ok(Card::Documents { documents, sender })
    }
}

fn telemetry(
    _draft: &Draft,
    text: &str,
    context: &DraftContext<'_>,
    _: Option<&Decider>,
) -> Result<Card> {
    let sources = context.sources;
    let environment = ["production", "staging"]
        .into_iter()
        .find(|value| word(text, value));
    let Some(environment) = environment else {
        return Ok(Card::Investigation {
            scope: None,
            sources: Vec::new(),
        });
    };
    let team = sources.telemetry.scope()?;
    let matching: Vec<_> = team
        .services
        .iter()
        .filter(|service| word(text, service))
        .cloned()
        .collect();
    let scope = Investigation {
        team: team.team,
        services: if matching.is_empty() {
            team.services
        } else {
            matching
        },
        environment: environment.to_owned(),
    };
    Ok(Card::Investigation {
        sources: read_signals(sources, &scope)?,
        scope: Some(scope),
    })
}

pub fn read_signals(sources: &Sources, scope: &Investigation) -> Result<Vec<Signal>> {
    scope
        .services
        .iter()
        .map(|service| {
            sources
                .telemetry
                .signal(&scope.team, service, &scope.environment)
        })
        .collect()
}

pub fn authorize_scope(sources: &Sources, scope: &Investigation) -> Result<bool> {
    let current = sources.telemetry.scope()?;
    Ok(current.team == scope.team
        && !scope.services.is_empty()
        && scope
            .services
            .iter()
            .all(|service| current.services.contains(service))
        && ["production", "staging"].contains(&scope.environment.as_str()))
}

type EventPlanner = fn(&Sources, &Policy, &Event, Option<&Decider>) -> Result<Plan>;

pub struct EventCapability {
    pub event: &'static str,
    pub id: &'static str,
    pub title: &'static str,
    pub prepare: EventPlanner,
}

pub const EVENTS: &[EventCapability] = &[
    EventCapability {
        event: "calendar.conflict",
        id: "calendar.resolve_conflict",
        title: "Calendar conflict",
        prepare: calendar,
    },
    EventCapability {
        event: "alert.latency",
        id: "telemetry.triage",
        title: "Latency alert",
        prepare: latency,
    },
];

fn calendar(
    sources: &Sources,
    policy: &Policy,
    event: &Event,
    decider: Option<&Decider>,
) -> Result<Plan> {
    let Event::CalendarConflict { invites } = event else {
        return Err("Unsupported calendar event".into());
    };
    if invites.len() != 2 || invites[0] == invites[1] {
        return Plan::new(
            "review",
            policy,
            "Two distinct, overlapping invitations are required.",
        );
    }
    let items = sources.calendar.invites(invites)?;
    let routine = items
        .iter()
        .find(|item| item.recorded && item.recurring && !item.stakeholder);
    let stakeholder = items.iter().find(|item| item.stakeholder);
    let (Some(routine), Some(stakeholder)) = (routine, stakeholder) else {
        return Plan::new(
            "review",
            policy,
            "The calendar sources do not establish priority.",
        );
    };
    if routine.slot != stakeholder.slot {
        return Plan::new("ignore", policy, "The current calendar shows no overlap.");
    }
    let predicted = decider.map(|provider| provider.predict(
        "Two overlapping invitations. One is a recorded recurring internal meeting. The other is a stakeholder meeting.",
        "Choose the route for this conflict. Use review if the available facts are insufficient.",
        &[("prioritize","Tentative for the internal meeting and accept the stakeholder meeting."),("other","Review the conflict.")],
    ));
    let automatic = policy.auto_rsvp
        && predicted
            .as_ref()
            .is_none_or(|answer| answer.choice() == Some("prioritize"));
    let mut plan = Plan::new(
        if automatic { "automatic" } else { "confirm" },
        policy,
        "Mark the recorded internal meetup tentative. Accept the stakeholder review.",
    )?;
    for (invite, response) in [(routine, Rsvp::Tentative), (stakeholder, Rsvp::Accepted)] {
        if invite.current_response.as_ref() != Some(&response) {
            plan.effects.push(Effect::Respond {
                invite: invite.id.clone(),
                revision: invite.revision,
                response,
            });
        }
    }
    if plan.effects.is_empty() {
        "ignore".clone_into(&mut plan.decision);
        "The calendar already has the intended responses.".clone_into(&mut plan.detail);
    }
    plan.prediction = predicted;
    Ok(plan)
}

fn latency(
    sources: &Sources,
    policy: &Policy,
    event: &Event,
    decider: Option<&Decider>,
) -> Result<Plan> {
    let Event::LatencyAlert {
        service,
        environment,
    } = event
    else {
        return Err("Unsupported latency event".into());
    };
    let team = sources.telemetry.scope()?;
    let scope = Investigation {
        team: team.team,
        services: vec![service.clone()],
        environment: environment.clone(),
    };
    if !authorize_scope(sources, &scope)? {
        return Plan::new(
            "review",
            policy,
            "The affected service is outside the connected team scope.",
        );
    }
    let signals = read_signals(sources, &scope)?;
    let signal = &signals[0];
    let predicted = decider.filter(|_| signal.fresh).map(|provider| provider.predict(
        &format!("Current connected source reports recovery: {}. {}",signal.recovered,signal.summary),
        "Choose suppress for a recovered spike. Choose investigate for sustained latency. Use other when unclear.",
        &[("suppress","The signal recovered."),("investigate","The signal is still above baseline."),("other","Insufficient information.")],
    ));
    let mut plan = if !signal.fresh {
        Plan::new("review", policy, "Current source data is incomplete.")?
    } else if signal.recovered
        && predicted
            .as_ref()
            .is_none_or(|answer| answer.choice() == Some("suppress"))
    {
        Plan::new(
            "ignore",
            policy,
            "The spike recovered. No investigation was started.",
        )?
    } else if signal.recovered {
        Plan::new(
            "review",
            policy,
            "Review the alert. The source shows recovery and routing was uncertain.",
        )?
    } else {
        let automatic = policy.auto_investigate
            && predicted
                .as_ref()
                .is_none_or(|answer| answer.choice() == Some("investigate"));
        let mut plan = Plan::new(
            if automatic { "automatic" } else { "confirm" },
            policy,
            "Latency remains above baseline.",
        )?;
        plan.investigation = Some(scope);
        if matches!(policy.notification, Notification::MockChannel) {
            plan.effects.push(Effect::Notify {
                destination: "mock-channel".to_owned(),
                message: signal.summary.clone(),
            });
        }
        plan
    };
    plan.sources = signals;
    plan.prediction = predicted;
    Ok(plan)
}
