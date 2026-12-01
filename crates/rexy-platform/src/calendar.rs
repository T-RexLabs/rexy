use crate::{
    calendar_intent::{holiday, tokens, weekday, Period, TimeHint, Timing},
    capabilities::{Card, Draft},
    decision::Decider,
    sources::{Availability, CalendarKind, CalendarSources, Person, Slot, Sources},
    Result,
};
use chrono::{Datelike as _, Days, Local, NaiveDate};
use serde::{Deserialize, Serialize};

pub const MAX_DAYS: usize = 14;
pub const WEEKS_AHEAD: u64 = 8;
const WEEK: u64 = 7;

#[derive(Clone, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct CalendarContext {
    pub today: String,
    pub time_zone: String,
    pub week: Option<String>,
}

/// The attendee and times shown at confirmation. Source proof establishes the outcome.
#[derive(Clone, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct BookingReceipt {
    attendee: Option<String>,
    times: Vec<Slot>,
}

impl BookingReceipt {
    pub fn matches(&mut self, effect: &crate::sources::Effect) -> bool {
        let crate::sources::Effect::BookEvent { person, slots, .. } = effect else {
            return false;
        };
        let attendee_valid = match &self.attendee {
            None => person == crate::sources::CALENDAR_OWNER,
            Some(name) => {
                person != crate::sources::CALENDAR_OWNER
                    && !name.trim().is_empty()
                    && name.len() <= 160
                    && !name.chars().any(char::is_control)
            }
        };
        self.times.sort_unstable_by(|a, b| a.id.cmp(&b.id));
        attendee_valid
            && self.times.len() == slots.len()
            && self.times.iter().zip(slots).all(|(time, id)| {
                &time.id == id && date(&time.date).is_some() && valid_receipt_time(time)
            })
    }
}

fn valid_receipt_time(slot: &Slot) -> bool {
    if slot.time == "all-day" {
        return slot.end.is_none();
    }
    let parse = |clock: &str| chrono::NaiveTime::parse_from_str(clock, "%H:%M").ok();
    let Some(start) = parse(&slot.time) else {
        return false;
    };
    slot.end
        .as_deref()
        .is_none_or(|end| parse(end).is_some_and(|end| end > start))
}

#[derive(Serialize)]
struct WeekView {
    start: String,
    today: String,
    time_zone: String,
    days: Vec<DateOptions>,
    requested_day: Option<String>,
    requested_days: Vec<String>,
    book_each_date: bool,
    earliest_week: String,
    latest_week: String,
}

#[derive(Serialize)]
struct DateOptions {
    date: String,
    times: Vec<Slot>,
    all_day: Option<String>,
    suggested_times: Vec<Slot>,
}

#[derive(Serialize)]
pub struct Meeting {
    people: Vec<Person>,
    attendee: Option<Person>,
    name: Option<String>,
    personal_only: bool,
    week: WeekView,
    time_hint: Option<TimeHint>,
    kind: Option<CalendarKind>,
    proposed_slots: Vec<Slot>,
}

fn connected_attendees(text: &str, sources: &Sources) -> Result<(Option<String>, Vec<Person>)> {
    let Some((name, team)) = attendee_search(text) else {
        return Ok((None, Vec::new()));
    };
    let label = team
        .as_ref()
        .map_or_else(|| name.clone(), |team| format!("{name} from {team}"));
    Ok((
        Some(label),
        sources.directory.people(&name, team.as_deref())?,
    ))
}

pub fn meeting(
    draft: &Draft,
    _: &str,
    sources: &Sources,
    decider: Option<&Decider>,
) -> Result<Card> {
    let (today, time_zone, selected_week) = context(draft.calendar.as_ref());
    let mut timing = Timing::from_draft(&draft.text, today);
    let history = if let Some(kind) = timing.history_kind(&draft.text) {
        sources.calendar.history(kind, today, &time_zone)?
    } else {
        Vec::new()
    };
    timing.apply_history(&history);
    if let Some(provider) = decider.filter(|_| selected_week.is_none()) {
        timing.refine(provider, &draft.text, today, &time_zone, &history);
    }
    let personal_only = !tokens(&draft.text).any(|word| word.eq_ignore_ascii_case("with"));
    let (name, people) = connected_attendees(&draft.text, sources)?;
    let attendee = people
        .iter()
        .find(|person| draft.attendee.as_deref() == Some(&person.id))
        .or_else(|| (people.len() == 1).then(|| &people[0]))
        .cloned();
    let earliest = monday(today);
    let latest = timing
        .dates
        .days
        .iter()
        .copied()
        .map(monday)
        .chain(timing.dates.week)
        .fold(earliest + Days::new(WEEKS_AHEAD * 7), NaiveDate::max);
    let requested: Vec<_> = timing
        .dates
        .days
        .iter()
        .copied()
        .filter(|day| (earliest..=latest + Days::new(6)).contains(day))
        .collect();
    let start = selected_week
        .or_else(|| requested.first().copied().map(monday))
        .or(timing.dates.week)
        .unwrap_or(earliest)
        .clamp(earliest, latest);
    let slots = availability(
        &sources.calendar,
        attendee.as_ref(),
        start,
        &time_zone,
        timing.time.as_ref(),
    )?;
    let days = days(start, today, &slots, timing.time.as_ref());
    let mut proposed_slots = proposed(&slots, &requested, timing.time.as_ref());
    if let Some(hint) = timing
        .time
        .as_ref()
        .filter(|hint| hint.period == Period::AllDay || hint.reservation().is_some())
    {
        let extra: std::collections::BTreeSet<_> = requested
            .iter()
            .copied()
            .map(monday)
            .filter(|week| *week != start)
            .collect();
        for week in extra {
            let slots = availability(
                &sources.calendar,
                attendee.as_ref(),
                week,
                &time_zone,
                Some(hint),
            )?;
            proposed_slots.extend(proposed(&slots, &requested, Some(hint)));
        }
    }
    let week = WeekView {
        start: start.to_string(),
        today: today.to_string(),
        time_zone,
        days,
        requested_day: requested.first().map(ToString::to_string),
        requested_days: requested.iter().map(ToString::to_string).collect(),
        book_each_date: requested.len() > 1 && !timing.dates.alternatives,
        earliest_week: earliest.to_string(),
        latest_week: latest.to_string(),
    };
    Ok(Card::Meeting(Box::new(Meeting {
        people,
        attendee,
        name,
        personal_only,
        week,
        time_hint: timing.time,
        kind: timing.kind,
        proposed_slots,
    })))
}

pub(crate) fn context(input: Option<&CalendarContext>) -> (NaiveDate, String, Option<NaiveDate>) {
    let current = Local::now().date_naive();
    let Some(input) = input else {
        return (current, "Local time".to_owned(), None);
    };
    let today = date(&input.today)
        .filter(|local| (*local - current).num_days().abs() <= 2)
        .unwrap_or(current);
    let zone = if valid_zone(&input.time_zone) {
        input.time_zone.clone()
    } else {
        "Local time".to_owned()
    };
    (
        today,
        zone,
        input.week.as_deref().and_then(date).map(monday),
    )
}

pub fn valid_zone(zone: &str) -> bool {
    !zone.is_empty()
        && zone.len() <= 80
        && zone
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || b"/_+-".contains(&byte))
}

pub fn date(value: &str) -> Option<NaiveDate> {
    NaiveDate::parse_from_str(value, "%Y-%m-%d")
        .ok()
        .filter(|day| (2000..=2100).contains(&day.year()) && day.to_string() == value)
}

pub fn monday(date: NaiveDate) -> NaiveDate {
    date - Days::new(u64::from(date.weekday().num_days_from_monday()))
}

fn days(
    start: NaiveDate,
    today: NaiveDate,
    slots: &[Slot],
    hint: Option<&TimeHint>,
) -> Vec<DateOptions> {
    (0..WEEK)
        .map(|offset| {
            let day = start + Days::new(offset);
            let date = day.to_string();
            let times: Vec<_> = slots
                .iter()
                .filter(|slot| slot.date == date && slot.time != "all-day" && day >= today)
                .cloned()
                .collect();
            let all_day = slots
                .iter()
                .find(|slot| slot.date == date && slot.time == "all-day" && day >= today)
                .map(|slot| slot.id.clone());
            let suggested_times = if let Some(hint) = hint {
                let matches: Vec<_> = times
                    .iter()
                    .filter_map(|slot| hint.match_rank(slot).map(|rank| (rank, slot)))
                    .collect();
                let best = matches.iter().map(|(rank, _)| *rank).min();
                matches
                    .into_iter()
                    .filter(|(rank, _)| Some(*rank) == best)
                    .map(|(_, slot)| slot.clone())
                    .collect()
            } else {
                times.clone()
            };
            DateOptions {
                date,
                times,
                all_day,
                suggested_times,
            }
        })
        .collect()
}

pub(crate) fn has_attendee_on_weekday(text: &str) -> bool {
    let words: Vec<_> = tokens(text).collect();
    words
        .windows(2)
        .any(|pair| pair[0] == "on" && weekday(pair[1]).is_some())
        && attendee_search(text).is_some()
}

fn attendee_search(text: &str) -> Option<(String, Option<String>)> {
    let lower = text.to_lowercase();
    let mut words = tokens(&lower);
    words.find(|word| *word == "with")?;
    let words: Vec<_> = words.collect();
    let end = attendee_prefix(&words);
    if end == 0 {
        return None;
    }
    let name = words[..end.min(5)].join(" ");
    let team = if let ["from", rest @ ..] = &words[end..] {
        let end = attendee_prefix(rest).min(5);
        (end > 0).then(|| rest[..end].join(" "))
    } else {
        None
    };
    Some((name, team))
}

fn attendee_prefix(words: &[&str]) -> usize {
    words
        .iter()
        .enumerate()
        .take_while(|(index, word)| {
            weekday(word).is_none()
                && holiday(&words[*index..]).is_none()
                && ![
                    "at",
                    "on",
                    "and",
                    "until",
                    "through",
                    "for",
                    "from",
                    "to",
                    "in",
                    "after",
                    "before",
                    "near",
                    "around",
                    "toward",
                    "later",
                    "early",
                    "this",
                    "next",
                    "tomorrow",
                    "today",
                    "morning",
                    "afternoon",
                    "lunch",
                    "noon",
                    "all",
                    "all-day",
                ]
                .contains(word)
                && !word.chars().next().is_some_and(|ch| ch.is_ascii_digit())
        })
        .count()
}

fn availability(
    calendars: &CalendarSources,
    attendee: Option<&Person>,
    start: NaiveDate,
    time_zone: &str,
    hint: Option<&TimeHint>,
) -> Result<Vec<Slot>> {
    let interval = hint.and_then(TimeHint::reservation);
    calendars.availability(&Availability {
        person: attendee.map(|person| person.id.as_str()),
        week: start,
        time_zone,
        interval: interval.as_ref(),
    })
}

fn proposed(slots: &[Slot], days: &[NaiveDate], hint: Option<&TimeHint>) -> Vec<Slot> {
    let Some(hint) =
        hint.filter(|hint| hint.period == Period::AllDay || hint.reservation().is_some())
    else {
        return Vec::new();
    };
    days.iter()
        .filter_map(|day| {
            let date = day.to_string();
            slots
                .iter()
                .filter(|slot| slot.date == date)
                .filter_map(|slot| hint.match_rank(slot).map(|rank| (rank, slot)))
                .min_by_key(|(rank, _)| *rank)
                .map(|(_, slot)| slot.clone())
        })
        .collect()
}
