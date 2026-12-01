use crate::{
    calendar::{date, monday, MAX_DAYS},
    decision::{ChoiceQuestion, Decider},
    sources::{CalendarInterval, CalendarKind, CalendarOccurrence, Slot},
};
use jiff::{
    civil::{Date, Time, Weekday},
    SignedDuration, ToSpan as _,
};
use serde::Serialize;

#[derive(Clone, Copy, Eq, PartialEq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Period {
    Morning,
    Lunch,
    Afternoon,
    Afterwork,
    StandUp,
    AllDay,
    At,
    Interval,
}

#[derive(Clone, Serialize)]
pub struct TimeHint {
    pub period: Period,
    start: Option<String>,
    end: Option<String>,
    source: Option<&'static str>,
    #[serde(skip)]
    flexible_lunch: bool,
}

impl TimeHint {
    fn interval(period: Period, start: &str, end: &str) -> Self {
        Self {
            period,
            start: Some(start.to_owned()),
            end: Some(end.to_owned()),
            source: None,
            flexible_lunch: false,
        }
    }

    fn period(period: Period) -> Self {
        Self {
            period,
            start: None,
            end: None,
            source: None,
            flexible_lunch: false,
        }
    }

    pub fn reservation(&self) -> Option<CalendarInterval> {
        let start = self.start.as_ref()?;
        let end = if let Some(end) = &self.end {
            end.clone()
        } else {
            let start = Time::strptime("%H:%M", start).ok()?;
            start
                .checked_add(SignedDuration::from_mins(30))
                .ok()?
                .strftime("%H:%M")
                .to_string()
        };
        Some(CalendarInterval {
            start: start.clone(),
            end,
        })
    }

    pub fn match_rank(&self, slot: &Slot) -> Option<u8> {
        if let Some(window) = self.reservation() {
            if slot.time == window.start && slot.end.as_ref() == Some(&window.end) {
                return Some(0);
            }
            return (self.flexible_lunch
                && matches!(
                    (slot.time.as_str(), slot.end.as_deref()),
                    ("11:30", Some("12:30")) | ("12:30", Some("13:30"))
                ))
            .then_some(1);
        }
        match self.period {
            Period::Morning => ("08:00".."12:00").contains(&slot.time.as_str()),
            Period::Afternoon => ("13:00".."17:00").contains(&slot.time.as_str()),
            Period::AllDay => slot.time == "all-day",
            _ => false,
        }
        .then_some(0)
    }

    fn description(&self) -> String {
        if let Some(window) = self.reservation() {
            return format!(
                "{}–{}{}",
                window.start,
                window.end,
                if self.source.is_some() {
                    " from the last matching occurrence"
                } else {
                    ""
                }
            );
        }
        match self.period {
            Period::Morning => "Flexible morning, 08:00–12:00".to_owned(),
            Period::Afternoon => "Flexible afternoon, 13:00–17:00".to_owned(),
            Period::AllDay => "All day".to_owned(),
            _ => "No supported time".to_owned(),
        }
    }
}

#[derive(Clone, Default)]
pub struct Dates {
    pub days: Vec<Date>,
    pub week: Option<Date>,
    pub alternatives: bool,
    flexible_week: bool,
}

impl Dates {
    fn shape(&self) -> &'static str {
        match self.days.len() {
            0 if self.week.is_some() => "window",
            0 => "unspecified",
            1 => "single",
            _ if self.alternatives => "single",
            _ => "multiple",
        }
    }
}

pub struct Timing {
    pub dates: Dates,
    pub time: Option<TimeHint>,
    pub kind: Option<CalendarKind>,
    explicit_time: bool,
}

impl Timing {
    pub fn from_draft(text: &str, today: Date) -> Self {
        let lower = text.to_lowercase();
        let words: Vec<_> = tokens(&lower).collect();
        let dates = dates(&words, today);
        let kind = kind(&words);
        let exact = exact_time(&words);
        let explicit_time = exact.is_some();
        let time = exact.or_else(|| default_time(&words, kind));
        Self {
            dates,
            time,
            kind,
            explicit_time,
        }
    }

    pub fn history_kind(&self, text: &str) -> Option<CalendarKind> {
        let repeat = tokens(&text.to_lowercase()).any(|word| {
            [
                "another", "repeat", "same", "usual", "again", "previous", "last",
            ]
            .contains(&word)
        });
        if repeat && !self.explicit_time {
            self.kind
        } else {
            None
        }
    }

    pub fn apply_history(&mut self, history: &[CalendarOccurrence]) {
        if self.explicit_time {
            return;
        }
        if let Some(last) = history
            .first()
            .filter(|last| valid_span(&last.start, &last.end))
        {
            self.time = Some(history_hint(last));
        }
    }

    pub fn refine(
        &mut self,
        provider: &Decider,
        draft: &str,
        today: Date,
        zone: &str,
        history: &[CalendarOccurrence],
    ) {
        let dates = date_options(today, &self.dates);
        let times = time_options(self.time.as_ref(), history);
        let date_choices: Vec<_> = dates
            .iter()
            .map(|(key, label, _)| (key.as_str(), label.as_str()))
            .collect();
        let time_choices: Vec<_> = times
            .iter()
            .map(|(key, label, _)| (*key, label.as_str()))
            .collect();
        let questions = [
            ChoiceQuestion {name:"day_count", instructions:"Identify whether the user wants one date, multiple dates, a window to find a single date, or has given no date preference. Do not copy the date of a past occurrence as a new booking date.", choices: &[
                ("single","One date, including choosing one of several alternatives"),("multiple","Book each of several dates"),
                ("window","A week to search without committing to specific dates"),("other","Unspecified or unclear"),
            ]},
            ChoiceQuestion {name:"dates", instructions:"Select the date, date set, date span, or search week that matches the request. A relative week without a named day is a search week. Do not select a specific date for an approximate week or for a request without a date preference.",choices:&date_choices},
            ChoiceQuestion {name:"time", instructions:"Extract the desired time. Prefer stated start or interval. For a repeat request, use the last matching occurrence if compatible. Lunch usually means 12:00–13:00. Use a flexible window for a time of day with no stated appointment time. Choose other for an unspecified time, and all day only if the request calls for a whole day.",choices:&time_choices},
        ];
        let input = serde_json::json!({
            "message":draft,"today":today.to_string(),"time_zone":zone,
            "parsed_dates":{"days":self.dates.days.iter().map(ToString::to_string).collect::<Vec<_>>(),"week":self.dates.week.map(|day| day.to_string()),"flexible_week":self.dates.flexible_week},
            "previous_occurrences":history,
        });
        let Some(choices) = provider.choose_many(&input, &questions) else {
            return;
        };
        if let [Some(shape), Some(date_choice), _] = choices.as_slice() {
            if let Some((_, _, dates)) = dates
                .iter()
                .find(|(key, _, dates)| key == date_choice && dates.shape() == shape)
            {
                if self.dates.days.is_empty()
                    && self.dates.week.is_none_or(|week| {
                        dates.days.iter().all(|day| monday(*day) == week)
                            && dates.week.is_none_or(|choice| choice == week)
                    })
                {
                    self.dates = dates.clone();
                }
            }
        }
        if !self.explicit_time {
            if let [_, _, Some(time_choice)] = choices.as_slice() {
                if let Some((_, _, Some(time))) =
                    times.iter().find(|(key, _, _)| key == time_choice)
                {
                    self.time = Some(time.clone());
                }
            }
        }
    }
}

fn date_options(today: Date, parsed: &Dates) -> Vec<(String, String, Dates)> {
    let mut options = vec![(
        "other".to_owned(),
        "No date preference".to_owned(),
        Dates::default(),
    )];
    if parsed.shape() != "unspecified" {
        let label = if parsed.days.is_empty() {
            format!(
                "Search week of {}",
                parsed.week.map_or(String::new(), |day| day.to_string())
            )
        } else {
            parsed
                .days
                .iter()
                .map(ToString::to_string)
                .collect::<Vec<_>>()
                .join(", ")
        };
        options.push(("parsed".to_owned(), label, parsed.clone()));
    }
    if parsed.days.is_empty() && parsed.week.is_none() {
        for offset in 0..=crate::calendar::WEEKS_AHEAD {
            let week = monday(today) + (offset * 7).days();
            options.push((
                format!("week_of_{week}"),
                format!("Search week of {week}"),
                Dates {
                    week: Some(week),
                    ..Dates::default()
                },
            ));
        }
    }
    if parsed.days.is_empty() && !parsed.flexible_week {
        let first = parsed.week.map_or(today, |week| week.max(today));
        let end = parsed
            .week
            .map_or(today + 14.days(), |week| week + 7.days());
        for day in first.series(1.day()).take_while(|day| *day < end) {
            options.push((
                day.to_string(),
                format!("{} ({})", day, day.strftime("%a")),
                Dates {
                    days: vec![day],
                    ..Dates::default()
                },
            ));
        }
    }
    options
}

fn time_options(
    existing: Option<&TimeHint>,
    history: &[CalendarOccurrence],
) -> Vec<(&'static str, String, Option<TimeHint>)> {
    let mut options = vec![("other", "No time specified".to_owned(), None)];
    if let Some(hint) = existing.filter(|hint| hint.source.is_none()) {
        options.push(("parsed", hint.description(), Some(hint.clone())));
    }
    if let Some(last) = history
        .first()
        .filter(|last| valid_span(&last.start, &last.end))
    {
        let hint = history_hint(last);
        options.push(("previous", hint.description(), Some(hint)));
    }
    for (key, hint) in [
        ("lunch", TimeHint::interval(Period::Lunch, "12:00", "13:00")),
        (
            "stand_up",
            TimeHint::interval(Period::StandUp, "09:30", "09:45"),
        ),
        (
            "afterwork",
            TimeHint::interval(Period::Afterwork, "17:00", "18:00"),
        ),
        ("morning", TimeHint::period(Period::Morning)),
        ("afternoon", TimeHint::period(Period::Afternoon)),
        ("all_day", TimeHint::period(Period::AllDay)),
    ] {
        if !options
            .iter()
            .any(|(_, description, _)| description == &hint.description())
        {
            options.push((key, hint.description(), Some(hint)));
        }
    }
    options
}

fn dates(words: &[&str], today: Date) -> Dates {
    let relative = relative_date(words, today);
    let week = if let Some(relative) = &relative {
        relative.week
    } else if words
        .windows(3)
        .any(|pair| pair == ["week", "after", "next"])
    {
        Some(monday(today) + 14.days())
    } else if words.windows(2).any(|pair| pair == ["next", "week"]) {
        Some(monday(today) + 7.days())
    } else if words.windows(2).any(|pair| pair == ["this", "week"]) {
        Some(monday(today))
    } else {
        None
    };
    let matches: Vec<_> = words
        .iter()
        .enumerate()
        .filter_map(|(index, word)| {
            if index > 0 && words[index - 1] == "last" {
                return None;
            }
            if let Some((month, day)) = holiday(&words[index..]) {
                let year = today.year() + i16::from((month, day) < (today.month(), today.day()));
                return Date::new(year, month, day).ok().map(|day| (index, day));
            }
            date(word)
                .or_else(|| match *word {
                    "today" => Some(today),
                    "tomorrow" => Some(today + 1.days()),
                    word => weekday(word).map(|day| {
                        if let Some(week) = week {
                            return week + day.to_monday_zero_offset().days();
                        }
                        let offset = today.weekday().until(day);
                        let next = offset == 0 && index > 0 && words[index - 1] == "next";
                        today + (if next { 7 } else { offset }).days()
                    }),
                })
                .map(|day| (index, day))
        })
        .filter(|(_, day)| *day >= today)
        .take(MAX_DAYS)
        .collect();
    let alternatives = if let [(first, _), .., (last, _)] = matches.as_slice() {
        words[first + 1..*last].contains(&"or")
            || (first
                .checked_sub(1)
                .is_some_and(|before| words[before] == "between")
                && !words.iter().any(|word| matches!(*word, "each" | "every")))
    } else {
        false
    };
    let mut days: Vec<_> = matches.into_iter().map(|(_, day)| day).collect();
    if let [start, end] = days.as_slice() {
        let span = words.contains(&"through")
            || (words.contains(&"from") && words.contains(&"to"))
            || (words.contains(&"between") && words.contains(&"and"));
        if span && end >= start {
            let count = end.duration_since(*start).as_hours() / 24;
            if count < 14 {
                days = (0..=count).map(|offset| *start + offset.days()).collect();
            }
        }
    }
    if days.is_empty() {
        if let Some(relative) = relative {
            return relative;
        }
    }
    days.sort_unstable();
    days.dedup();
    Dates {
        days,
        week,
        alternatives,
        flexible_week: false,
    }
}

pub fn holiday(words: &[&str]) -> Option<(i8, i8)> {
    match words {
        ["christmas", "eve", ..] => Some((12, 24)),
        ["christmas", "day", ..] => Some((12, 25)),
        ["new", "year's" | "year’s" | "years", "eve", ..] => Some((12, 31)),
        ["new", "year's" | "year’s" | "years", "day", ..] => Some((1, 1)),
        _ => None,
    }
}

fn relative_date(words: &[&str], today: Date) -> Option<Dates> {
    for (index, word) in words.iter().enumerate() {
        if !["in", "about", "around", "roughly", "approximately"].contains(word) {
            continue;
        }
        let tail = &words[index + 1..];
        let qualifier_count = tail
            .iter()
            .take_while(|token| ["about", "around", "roughly", "approximately"].contains(token))
            .count();
        let approximate = *word != "in" || qualifier_count > 0;
        let tail = &tail[qualifier_count..];
        let (quantity, unit) = match tail {
            ["fortnight", ..] | ["a", "fortnight", ..] => (2, "weeks"),
            [count, unit, ..] => {
                let Some(quantity) = day_quantity(count) else {
                    continue;
                };
                (quantity, *unit)
            }
            _ => continue,
        };
        let (offset, window) = match unit {
            "week" | "weeks" => (quantity.checked_mul(7)?, true),
            "day" | "days" => (quantity, approximate),
            _ => continue,
        };
        if offset > 366 {
            continue;
        }
        let day = today.checked_add(i64::try_from(offset).ok()?.days()).ok()?;
        return if window {
            Some(Dates {
                week: Some(monday(day)),
                flexible_week: true,
                ..Dates::default()
            })
        } else {
            Some(Dates {
                days: vec![day],
                ..Dates::default()
            })
        };
    }
    None
}

fn day_quantity(word: &str) -> Option<u64> {
    match word {
        "a" | "one" => Some(1),
        "two" => Some(2),
        "three" => Some(3),
        "four" => Some(4),
        "five" => Some(5),
        "six" => Some(6),
        "seven" => Some(7),
        "eight" => Some(8),
        "nine" => Some(9),
        "ten" => Some(10),
        "eleven" => Some(11),
        "twelve" => Some(12),
        _ => word.parse().ok(),
    }
}

fn exact_time(words: &[&str]) -> Option<TimeHint> {
    if words.contains(&"all-day") || words.windows(2).any(|pair| pair == ["all", "day"]) {
        return Some(TimeHint::period(Period::AllDay));
    }
    for (index, word) in words.iter().enumerate() {
        if let Some((start, end)) = word.split_once(['-', '–', '—']) {
            if let (Some(start), Some(end)) = (clock(start, None), clock(end, None)) {
                if valid_span(&start, &end) {
                    return Some(TimeHint::interval(Period::Interval, &start, &end));
                }
            }
        }
        let previous = index.checked_sub(1).and_then(|index| words.get(index));
        let suffix = words.get(index + 1).copied();
        if !(word.contains(':')
            || word.ends_with("am")
            || word.ends_with("pm")
            || previous.is_some_and(|word| ["at", "from"].contains(word)))
        {
            continue;
        }
        let Some(start) = clock(word, suffix) else {
            continue;
        };
        let boundary = index + 1 + usize::from(matches!(suffix, Some("am" | "pm")));
        if matches!(words.get(boundary), Some(&("to" | "until" | "through"))) {
            if let Some(end) = words
                .get(boundary + 1)
                .and_then(|word| clock(word, words.get(boundary + 2).copied()))
            {
                if valid_span(&start, &end) {
                    return Some(TimeHint::interval(Period::Interval, &start, &end));
                }
            }
            return None;
        }
        return Some(TimeHint {
            period: Period::At,
            start: Some(start),
            end: None,
            source: None,
            flexible_lunch: false,
        });
    }
    None
}

fn clock(word: &str, suffix: Option<&str>) -> Option<String> {
    let (digits, meridiem) = word
        .strip_suffix("am")
        .map(|digits| (digits, Some("am")))
        .or_else(|| word.strip_suffix("pm").map(|digits| (digits, Some("pm"))))
        .unwrap_or((word, suffix.filter(|value| ["am", "pm"].contains(value))));
    let (hour, minute) = digits.split_once(':').unwrap_or((digits, "00"));
    let mut hour = hour.parse::<u32>().ok()?;
    let minute = minute.parse::<u32>().ok()?;
    if let Some(meridiem) = meridiem {
        if !(1..=12).contains(&hour) {
            return None;
        }
        hour = hour % 12 + if meridiem == "pm" { 12 } else { 0 };
    }
    Some(
        Time::new(i8::try_from(hour).ok()?, i8::try_from(minute).ok()?, 0, 0)
            .ok()?
            .strftime("%H:%M")
            .to_string(),
    )
}

fn valid_span(start: &str, end: &str) -> bool {
    matches!((Time::strptime("%H:%M", start), Time::strptime("%H:%M", end)), (Ok(start),Ok(end)) if start < end)
}

fn history_hint(last: &CalendarOccurrence) -> TimeHint {
    let mut hint = TimeHint::interval(Period::Interval, &last.start, &last.end);
    hint.source = Some("previous");
    hint
}

fn kind(words: &[&str]) -> Option<CalendarKind> {
    if words.contains(&"stand-up")
        || words.contains(&"standup")
        || words.windows(2).any(|pair| pair == ["stand", "up"])
    {
        Some(CalendarKind::StandUp)
    } else if words
        .iter()
        .any(|word| ["lunch", "lunchtime", "noon"].contains(word))
    {
        Some(CalendarKind::Lunch)
    } else if words.contains(&"afterwork")
        || words.contains(&"after-work")
        || words.windows(2).any(|pair| pair == ["after", "work"])
    {
        Some(CalendarKind::Afterwork)
    } else {
        None
    }
}

fn default_time(words: &[&str], kind: Option<CalendarKind>) -> Option<TimeHint> {
    match kind {
        Some(CalendarKind::StandUp) => Some(TimeHint::interval(Period::StandUp, "09:30", "09:45")),
        Some(CalendarKind::Lunch) => {
            let mut hint = TimeHint::interval(Period::Lunch, "12:00", "13:00");
            hint.flexible_lunch = words.windows(2).any(|pair| {
                ["around", "about", "near"].contains(&pair[0])
                    && ["lunch", "lunchtime", "noon"].contains(&pair[1])
            });
            Some(hint)
        }
        Some(CalendarKind::Afterwork) => {
            Some(TimeHint::interval(Period::Afterwork, "17:00", "18:00"))
        }
        None if words.contains(&"morning") => Some(TimeHint::period(Period::Morning)),
        None if words.contains(&"afternoon") => Some(TimeHint::period(Period::Afternoon)),
        _ => None,
    }
}

pub fn tokens(text: &str) -> impl Iterator<Item = &str> {
    text.split(|ch: char| !(ch.is_alphanumeric() || ['-', '–', '—', '\'', '’', ':'].contains(&ch)))
        .filter(|word| !word.is_empty())
}

pub fn weekday(word: &str) -> Option<Weekday> {
    match word {
        "mon" | "monday" => Some(Weekday::Monday),
        "tue" | "tuesday" => Some(Weekday::Tuesday),
        "wed" | "wednesday" => Some(Weekday::Wednesday),
        "thu" | "thursday" => Some(Weekday::Thursday),
        "fri" | "friday" => Some(Weekday::Friday),
        "sat" | "saturday" => Some(Weekday::Saturday),
        "sun" | "sunday" => Some(Weekday::Sunday),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn default_reservation_stays_on_the_selected_date() -> Result<(), &'static str> {
        let last = exact_time(&["at", "23:29"]).ok_or("Missing time hint")?;
        let interval = last.reservation().ok_or("Missing same-day interval")?;
        assert_eq!(interval.start, "23:29");
        assert_eq!(interval.end, "23:59");

        let midnight = exact_time(&["at", "23:30"]).ok_or("Missing time hint")?;
        assert!(midnight.reservation().is_none());
        Ok(())
    }
}
