use crate::{
    capabilities::{Card, Draft},
    decision::Decider,
    sources::{Person, Query, Slot, Sources},
    Result,
};
use chrono::{Datelike as _, Days, Local, NaiveDate, Weekday};
use serde::{Deserialize, Serialize};

pub const MAX_DAYS: usize = 14;
const WEEK: u64 = 7;

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct CalendarContext {
    pub today: String,
    pub time_zone: String,
    pub week: Option<String>,
}

#[derive(Serialize)]
struct WeekView {
    start: String,
    today: String,
    time_zone: String,
    days: Vec<DateOptions>,
    requested_day: Option<String>,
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

#[derive(Clone, Copy, Serialize)]
#[serde(rename_all = "snake_case")]
enum Period {
    Morning,
    Lunch,
    Afternoon,
    AllDay,
    At,
}

#[derive(Serialize)]
struct TimeHint {
    period: Period,
    time: Option<String>,
}

#[derive(Serialize)]
pub struct Meeting {
    people: Vec<Person>,
    attendee: Option<Person>,
    name: Option<String>,
    week: WeekView,
    time_hint: Option<TimeHint>,
}

struct Timing {
    date: Option<NaiveDate>,
    week: Option<NaiveDate>,
    time: Option<TimeHint>,
}

pub fn meeting(
    draft: &Draft,
    _: &str,
    sources: &Sources,
    decider: Option<&Decider>,
) -> Result<Card> {
    let (today, time_zone, selected_week) = context(draft.calendar.as_ref());
    let timing = Timing::from_draft(&draft.text, today);
    let name = attendee_name(&draft.text);
    let people: Vec<Person> = if let Some(name) = &name {
        sources.read(&Query::People { name: name.clone() })?
    } else {
        Vec::new()
    };
    let attendee = people
        .iter()
        .find(|person| draft.attendee.as_deref() == Some(&person.id))
        .or_else(|| (people.len() == 1).then(|| &people[0]))
        .cloned();
    let earliest = monday(today);
    let latest = earliest + Days::new(56);
    let start = selected_week
        .or(timing.week)
        .or_else(|| timing.date.map(monday))
        .unwrap_or(earliest)
        .clamp(earliest, latest);
    let slots: Vec<Slot> = sources.read(&Query::Availability {
        person: attendee.as_ref().map(|person| person.id.clone()),
        week: Some(start.to_string()),
    })?;
    let days = days(start, today, &slots, timing.time.as_ref());
    let requested = timing
        .date
        .filter(|date| monday(*date) == start && *date >= today);
    let suggested = if timing.date.is_none() && selected_week.is_none() && name.is_some() {
        decider.and_then(|provider| {
            suggest_day(
                provider,
                &draft.text,
                today,
                &time_zone,
                &people,
                &days,
                timing.time.as_ref(),
            )
        })
    } else {
        None
    };
    let week = WeekView {
        start: start.to_string(),
        today: today.to_string(),
        time_zone,
        days,
        requested_day: requested.map(|date| date.to_string()).or(suggested),
        earliest_week: earliest.to_string(),
        latest_week: latest.to_string(),
    };
    Ok(Card::Meeting(Box::new(Meeting {
        people,
        attendee,
        name,
        week,
        time_hint: timing.time,
    })))
}

fn context(input: Option<&CalendarContext>) -> (NaiveDate, String, Option<NaiveDate>) {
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

fn monday(date: NaiveDate) -> NaiveDate {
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
            let suggested_times = times
                .iter()
                .filter(|slot| hint.is_none_or(|hint| hint.matches(&slot.time)))
                .cloned()
                .collect();
            DateOptions {
                date,
                times,
                all_day,
                suggested_times,
            }
        })
        .collect()
}

fn tokens(text: &str) -> impl Iterator<Item = &str> {
    text.split(|ch: char| !(ch.is_alphanumeric() || ['-', '\'', '’', ':'].contains(&ch)))
        .filter(|word| !word.is_empty())
}

fn weekday(word: &str) -> Option<Weekday> {
    match word {
        "mon" | "monday" => Some(Weekday::Mon),
        "tue" | "tuesday" => Some(Weekday::Tue),
        "wed" | "wednesday" => Some(Weekday::Wed),
        "thu" | "thursday" => Some(Weekday::Thu),
        "fri" | "friday" => Some(Weekday::Fri),
        "sat" | "saturday" => Some(Weekday::Sat),
        "sun" | "sunday" => Some(Weekday::Sun),
        _ => None,
    }
}

fn attendee_name(text: &str) -> Option<String> {
    let lower = text.to_lowercase();
    let mut words = tokens(&lower);
    words.find(|word| *word == "with")?;
    let name = words
        .take_while(|word| {
            weekday(word).is_none()
                && ![
                    "at",
                    "on",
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
        .take(5)
        .collect::<Vec<_>>()
        .join(" ");
    (!name.is_empty()).then_some(name)
}

impl Timing {
    fn from_draft(text: &str, today: NaiveDate) -> Self {
        let lower = text.to_lowercase();
        let words = tokens(&lower).collect::<Vec<_>>();
        let week = if words.windows(2).any(|pair| pair == ["next", "week"]) {
            Some(monday(today) + Days::new(WEEK))
        } else if words.windows(2).any(|pair| pair == ["this", "week"]) {
            Some(monday(today))
        } else {
            None
        };
        let date = words.iter().find_map(|word| date(word)).or_else(|| {
            words
                .iter()
                .enumerate()
                .find_map(|(index, word)| match *word {
                    "tomorrow" => Some(today + Days::new(1)),
                    "today" => Some(today),
                    word => weekday(word).map(|day| {
                        if let Some(week) = week {
                            return week + Days::new(u64::from(day.num_days_from_monday()));
                        }
                        let offset = day.days_since(today.weekday());
                        let next = index > 0 && words[index - 1] == "next";
                        today
                            + Days::new(if offset == 0 && next {
                                WEEK
                            } else {
                                u64::from(offset)
                            })
                    }),
                })
        });
        Self {
            date,
            week: date.map(monday).or(week),
            time: time_hint(&words),
        }
    }
}

fn time_hint(words: &[&str]) -> Option<TimeHint> {
    if let Some(time) = words.iter().find_map(|word| {
        let parsed = chrono::NaiveTime::parse_from_str(word, "%H:%M").ok()?;
        Some(parsed.format("%H:%M").to_string())
    }) {
        return Some(TimeHint {
            period: Period::At,
            time: Some(time),
        });
    }
    let period =
        if words.contains(&"all-day") || words.windows(2).any(|pair| pair == ["all", "day"]) {
            Period::AllDay
        } else if words
            .iter()
            .any(|word| ["lunch", "lunchtime", "noon"].contains(word))
        {
            Period::Lunch
        } else if words.contains(&"morning") {
            Period::Morning
        } else if words.contains(&"afternoon") {
            Period::Afternoon
        } else {
            return None;
        };
    Some(TimeHint { period, time: None })
}

impl TimeHint {
    fn matches(&self, time: &str) -> bool {
        match self.period {
            Period::At => self.time.as_deref() == Some(time),
            Period::Morning => time < "12:00",
            Period::Lunch => ("11:30"..="13:00").contains(&time),
            Period::Afternoon => time >= "13:00",
            Period::AllDay => false,
        }
    }
}

fn suggest_day(
    provider: &Decider,
    message: &str,
    today: NaiveDate,
    zone: &str,
    people: &[Person],
    days: &[DateOptions],
    hint: Option<&TimeHint>,
) -> Option<String> {
    let all_day = hint.is_some_and(|hint| matches!(hint.period, Period::AllDay));
    let labels = days
        .iter()
        .filter_map(|day| {
            let description = if all_day {
                day.all_day.as_ref()?;
                "Calendar free all day".to_owned()
            } else {
                if day.suggested_times.is_empty() {
                    return None;
                }
                let times = day
                    .suggested_times
                    .iter()
                    .map(|slot| slot.time.as_str())
                    .collect::<Vec<_>>();
                format!("Calendar free at {}", times.join(", "))
            };
            Some((day.date.as_str(), description))
        })
        .collect::<Vec<_>>();
    if labels.len() < 2 {
        return None;
    }
    let mut options = labels
        .iter()
        .map(|(date, label)| (*date, label.as_str()))
        .collect::<Vec<_>>();
    options.push((
        "other",
        "The user did not express a clear preference for one of these dates.",
    ));
    let input = decision_context(message, today, zone, people.len(), &labels);
    provider.predict(
        &input.to_string(),
        "Select a date only if the whole user message clearly implies it and the calendar lists availability. Do not resolve attendee identity or infer a date for a user who gave no day preference.",
        &options,
    ).choice().map(str::to_owned)
}

fn decision_context(
    message: &str,
    today: NaiveDate,
    zone: &str,
    matching_attendees: usize,
    availability: &[(&str, String)],
) -> serde_json::Value {
    serde_json::json!({
        "message":message,
        "today":today.to_string(),
        "time_zone":zone,
        "matching_attendees":matching_attendees,
        "calendar_availability":availability,
    })
}

#[cfg(test)]
mod tests {
    use super::{attendee_name, date, decision_context, Timing};
    use serde_json::json;

    #[test]
    fn weekday_stays_in_an_explicit_week() -> crate::Result<()> {
        let monday = date("2026-11-30").ok_or("Invalid test date")?;
        let nearest = Timing::from_draft("meeting with Jan next Thursday", monday);
        assert_eq!(nearest.date, date("2026-12-03"));
        let following_week = Timing::from_draft("lunch with Jan next week on Thursday", monday);
        assert_eq!(following_week.date, date("2026-12-10"));
        Ok(())
    }

    #[test]
    fn decision_context_binds_the_whole_message_to_current_calendar_availability(
    ) -> crate::Result<()> {
        let today = date("2026-11-30").ok_or("Invalid test date")?;
        let text = "Can you find time with Jan near the end of the week?";
        assert_eq!(attendee_name(text).as_deref(), Some("jan"));
        let input = decision_context(
            text,
            today,
            "Europe/Stockholm",
            2,
            &[("2026-12-04", "Calendar free at 12:30".to_owned())],
        );
        assert_eq!(input["message"], text);
        assert_eq!(input["today"], "2026-11-30");
        assert_eq!(input["time_zone"], "Europe/Stockholm");
        assert_eq!(input["matching_attendees"], 2);
        assert_eq!(
            input["calendar_availability"],
            json!([["2026-12-04", "Calendar free at 12:30"]])
        );
        Ok(())
    }
}
