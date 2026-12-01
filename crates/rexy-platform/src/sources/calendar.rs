use super::{
    CalendarEvent, CalendarInterval, CalendarKind, CalendarOccurrence, HttpSimulation, Invite,
    Query, Slot,
};
use crate::Result;
use chrono::NaiveDate;
use std::{collections::HashSet, sync::Arc};

pub struct Availability<'a> {
    pub week: NaiveDate,
    pub time_zone: &'a str,
    pub person: Option<&'a str>,
    pub interval: Option<&'a CalendarInterval>,
}

pub(super) trait CalendarReader: Send + Sync {
    /// Return free proposal windows in the requested time zone and on the group slot grid.
    fn availability(&self, request: &Availability<'_>) -> Result<Vec<Slot>>;

    fn history(
        &self,
        kind: CalendarKind,
        before: NaiveDate,
        time_zone: &str,
    ) -> Result<Vec<CalendarOccurrence>>;

    fn invites(&self, ids: &[String]) -> Result<Vec<Invite>>;
    fn events(&self, date: NaiveDate, time_zone: &str) -> Result<Vec<CalendarEvent>>;
}

#[derive(Clone)]
pub struct CalendarSources {
    primary: Arc<dyn CalendarReader>,
    other_calendars: Vec<Arc<dyn CalendarReader>>,
}

impl CalendarSources {
    pub(super) fn new(
        primary: impl CalendarReader + 'static,
        other_calendars: Vec<Arc<dyn CalendarReader>>,
    ) -> Self {
        Self {
            primary: Arc::new(primary),
            other_calendars,
        }
    }

    pub fn availability(&self, request: &Availability<'_>) -> Result<Vec<Slot>> {
        let mut slots = self.primary.availability(request)?;
        let owner_request = Availability {
            person: None,
            ..*request
        };
        for calendar in &self.other_calendars {
            let available = calendar.availability(&owner_request)?;
            let windows: HashSet<_> = available.iter().map(window).collect();
            // Keep the booking destination's slot ID. Other accounts constrain availability.
            slots.retain(|slot| windows.contains(&window(slot)));
        }
        Ok(slots)
    }

    pub fn history(
        &self,
        kind: CalendarKind,
        before: NaiveDate,
        time_zone: &str,
    ) -> Result<Vec<CalendarOccurrence>> {
        self.primary.history(kind, before, time_zone)
    }

    pub fn invites(&self, ids: &[String]) -> Result<Vec<Invite>> {
        self.primary.invites(ids)
    }

    pub fn events(&self, date: NaiveDate, time_zone: &str) -> Result<Vec<CalendarEvent>> {
        let mut events = self.primary.events(date, time_zone)?;
        for calendar in &self.other_calendars {
            events.extend(calendar.events(date, time_zone)?);
        }
        events.sort_by(|left, right| {
            left.start
                .cmp(&right.start)
                .then_with(|| left.id.cmp(&right.id))
        });
        Ok(events)
    }
}

fn window(slot: &Slot) -> (&str, &str, Option<&str>) {
    (&slot.date, &slot.time, slot.end.as_deref())
}

pub(super) struct SimulationCalendar(pub(super) HttpSimulation);

impl CalendarReader for SimulationCalendar {
    fn availability(&self, request: &Availability<'_>) -> Result<Vec<Slot>> {
        self.0.read(&Query::Availability {
            person: request.person.map(str::to_owned),
            week: Some(request.week.to_string()),
            interval: request.interval.cloned(),
            time_zone: Some(request.time_zone.to_owned()),
        })
    }

    fn history(
        &self,
        kind: CalendarKind,
        before: NaiveDate,
        time_zone: &str,
    ) -> Result<Vec<CalendarOccurrence>> {
        self.0.read(&Query::CalendarHistory {
            kind,
            before: before.to_string(),
            time_zone: time_zone.to_owned(),
        })
    }

    fn invites(&self, ids: &[String]) -> Result<Vec<Invite>> {
        self.0.read(&Query::Invites { ids: ids.to_vec() })
    }

    fn events(&self, date: NaiveDate, time_zone: &str) -> Result<Vec<CalendarEvent>> {
        self.0.read(&Query::CalendarEvents {
            date: date.to_string(),
            time_zone: time_zone.to_owned(),
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    struct Account {
        person: Option<&'static str>,
        slots: Vec<Slot>,
        available: bool,
    }

    impl CalendarReader for Account {
        fn availability(&self, request: &Availability<'_>) -> Result<Vec<Slot>> {
            assert_eq!(request.person, self.person);
            assert_eq!(request.week.to_string(), "2026-11-30");
            assert_eq!(request.time_zone, "Europe/Stockholm");
            if self.available {
                Ok(self.slots.clone())
            } else {
                Err("Calendar unavailable".into())
            }
        }

        fn history(
            &self,
            _: CalendarKind,
            _: NaiveDate,
            _: &str,
        ) -> Result<Vec<CalendarOccurrence>> {
            Ok(Vec::new())
        }

        fn invites(&self, _: &[String]) -> Result<Vec<Invite>> {
            Ok(Vec::new())
        }

        fn events(&self, _: NaiveDate, _: &str) -> Result<Vec<CalendarEvent>> {
            Ok(Vec::new())
        }
    }

    fn request() -> Result<Availability<'static>> {
        Ok(Availability {
            week: "2026-11-30".parse()?,
            time_zone: "Europe/Stockholm",
            person: Some("primary-directory-id"),
            interval: None,
        })
    }

    fn slot(id: &str, start: &str, end: &str) -> Slot {
        Slot {
            id: id.to_owned(),
            date: "2026-11-30".to_owned(),
            time: start.to_owned(),
            end: Some(end.to_owned()),
        }
    }

    #[test]
    fn combines_accounts_by_time_and_keeps_the_booking_destination_slot() -> Result<()> {
        let primary = Account {
            person: Some("primary-directory-id"),
            slots: vec![
                slot("work-first", "09:00", "09:30"),
                slot("work-second", "10:00", "11:00"),
                slot("work-third", "14:00", "14:30"),
            ],
            available: true,
        };
        let private = Account {
            person: None,
            slots: vec![
                slot("different-provider-id", "09:00", "09:30"),
                slot("work-second", "10:00", "10:30"),
            ],
            available: true,
        };
        let calendars = CalendarSources::new(primary, vec![Arc::new(private)]);

        let slots = calendars.availability(&request()?)?;

        assert_eq!(slots, vec![slot("work-first", "09:00", "09:30")]);
        Ok(())
    }

    #[test]
    fn an_unavailable_account_does_not_report_a_slot_as_free() -> Result<()> {
        let primary = Account {
            person: Some("primary-directory-id"),
            slots: vec![slot("work-first", "09:00", "09:30")],
            available: true,
        };
        let private = Account {
            person: None,
            slots: Vec::new(),
            available: false,
        };
        let calendars = CalendarSources::new(primary, vec![Arc::new(private)]);

        assert!(calendars.availability(&request()?).is_err());
        Ok(())
    }
}
