use crate::{
    calendar,
    capabilities::{word, Card, Draft},
    sources::{CalendarEvent, Document, MeetingNote, Sources},
    Result,
};
use harness_store::{EventKind, Store};
use jiff::{tz::TimeZone, Timestamp, ToSpan as _};
use serde::{Deserialize, Serialize};

pub const PREPARE: &str = "calendar.prepare_brief";
pub const READ: &str = "calendar.read_meeting_brief";

#[derive(Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct Request {
    pub id: String,
    pub text: String,
    pub event: String,
    pub date: String,
    pub time_zone: String,
}

#[derive(Deserialize, Serialize)]
pub struct Brief {
    event: CalendarEvent,
    time_zone: String,
    documents: Vec<Document>,
    notes: Vec<MeetingNote>,
}

pub fn matches(text: &str) -> bool {
    (word(text, "meeting") || word(text, "meetings"))
        && (word(text, "prepare") || word(text, "prep") || word(text, "brief"))
}

pub fn preview(draft: &Draft, text: &str, sources: &Sources) -> Result<Card> {
    let (today, time_zone, _) = calendar::context(draft.calendar.as_ref());
    let (today, time_zone) = if calendar::valid_zone(&time_zone) {
        (today, time_zone)
    } else {
        (
            Timestamp::now().to_zoned(TimeZone::UTC).date(),
            "UTC".to_owned(),
        )
    };
    let date = text
        .split_whitespace()
        .find_map(|part| calendar::date(part.trim_matches(|ch: char| !ch.is_ascii_digit())))
        .or_else(|| {
            word(text, "tomorrow")
                .then(|| today.checked_add(1.day()).ok())
                .flatten()
        })
        .unwrap_or(today);
    let events = sources.calendar.events(date, &time_zone)?;
    Ok(Card::MeetingBrief {
        date: date.to_string(),
        time_zone,
        events,
    })
}

pub fn read(sources: &Sources, request: &Request) -> Result<Brief> {
    let date = calendar::date(&request.date).ok_or("Invalid meeting date")?;
    let mut matches = sources
        .calendar
        .events(date, &request.time_zone)?
        .into_iter()
        .filter(|event| event.id == request.event && event.date == request.date);
    let event = matches.next().ok_or("Meeting is no longer available")?;
    if matches.next().is_some() {
        return Err("The meeting identity is ambiguous".into());
    }
    let mut documents: Vec<Document> = sources.documents.documents(None)?;
    documents.retain(|doc| event.documents.contains(&doc.id));
    let notes = sources.documents.notes(&event.id)?;
    Ok(Brief {
        event,
        time_zone: request.time_zone.clone(),
        documents,
        notes,
    })
}

pub fn tool_result(bytes: &[u8]) -> Option<Brief> {
    #[derive(Deserialize)]
    struct ToolResult {
        result: Brief,
    }

    serde_json::from_slice::<Brief>(bytes)
        .or_else(|_| serde_json::from_slice::<ToolResult>(bytes).map(|response| response.result))
        .ok()
}

pub fn saved(store: &Store, session: &str) -> Result<Option<Brief>> {
    for event in store.events(session, 0)? {
        if event.kind != EventKind::ToolResult {
            continue;
        }
        let Some(id) = event.action_id else { continue };
        if store
            .turn_action(&id)?
            .is_some_and(|action| action.tool == READ)
        {
            if let Some(brief) = tool_result(&store.payload(&event.payload_digest)?) {
                return Ok(Some(brief));
            }
        }
    }
    Ok(None)
}
