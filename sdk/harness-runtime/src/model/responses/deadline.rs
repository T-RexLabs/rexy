//! Limit a single Responses exchange, including authentication and any fallback.
use super::{wire, Error, Event};
use std::time::{Duration, Instant};

pub(super) struct StreamDeadline<'a> {
    overall: Instant,
    window: Duration,
    progress: Instant,
    fragments: [u64; 3],
    poll: Option<&'a mut dyn FnMut() -> Result<(), Error>>,
}

impl<'a> StreamDeadline<'a> {
    pub(super) fn fixed(timeout: Duration) -> Self {
        let until = Instant::now() + timeout;
        Self {
            overall: until,
            window: timeout,
            progress: until,
            fragments: [0; 3],
            poll: None,
        }
    }

    pub(super) fn monitored(
        window: Duration,
        ceiling: Duration,
        poll: &'a mut dyn FnMut() -> Result<(), Error>,
    ) -> Self {
        let now = Instant::now();
        Self {
            overall: now + ceiling,
            window,
            progress: now + window.min(ceiling),
            fragments: [0; 3],
            poll: Some(poll),
        }
    }

    pub(super) fn until(&self) -> Instant {
        self.progress
    }

    pub(super) fn remaining(&mut self) -> Result<Duration, Error> {
        let now = self.checked_now()?;
        Ok(self.until().duration_since(now))
    }

    // HTTP sets its global timeout once, before the first event arrives.
    pub(super) fn overall_remaining(&mut self) -> Result<Duration, Error> {
        let now = self.checked_now()?;
        Ok(self.overall.duration_since(now))
    }

    fn checked_now(&mut self) -> Result<Instant, Error> {
        if let Some(poll) = &mut self.poll {
            poll()?;
        }
        let now = Instant::now();
        self.check_at(now)?;
        Ok(now)
    }

    pub(super) fn check(&mut self) -> Result<(), Error> {
        self.checked_now().map(|_| ())
    }

    fn check_at(&self, now: Instant) -> Result<(), Error> {
        if now >= self.overall {
            Err(wire::deadline("at the overall deadline"))
        } else if now >= self.progress {
            Err(wire::deadline("waiting for model output"))
        } else {
            Ok(())
        }
    }

    pub(super) fn observe(&mut self, event: &Event) -> Result<(), Error> {
        let now = self.checked_now()?;
        self.record(event, now);
        Ok(())
    }

    fn record(&mut self, event: &Event, now: Instant) {
        // Never grant more time for heartbeats, metadata or empty fragments.
        let index = match event {
            Event::Delta { delta } if !delta.is_empty() => 0,
            Event::SummaryDelta { delta } if !delta.is_empty() => 1,
            Event::ArgumentsDelta { delta, .. } if !delta.is_empty() => 2,
            _ => return,
        };
        self.fragments[index] += 1;
        if self.poll.is_some() {
            self.progress = self.overall.min(now + self.window);
        }
    }

    pub(super) fn diagnostic(&self) -> String {
        let [text, summary, arguments] = self.fragments;
        format!("Fragments received {text} text, {summary} summary, {arguments} tool arguments.")
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn active_output_survives_five_minutes_but_never_the_ceiling(
    ) -> Result<(), Box<dyn std::error::Error>> {
        let window = Duration::from_secs(300);
        let ceiling = Duration::from_secs(1_200);
        let mut poll = || Ok(());
        let mut budget = StreamDeadline::monitored(window, ceiling, &mut poll);
        let start = budget.until().checked_sub(window).ok_or("missing start")?;
        let delta = Event::Delta { delta: "a".into() };
        for index in 1..=10_449 {
            let at = start + Duration::from_micros(299_946_000 * index / 10_449);
            budget.check_at(at)?;
            budget.record(&delta, at);
        }
        let cutoff = start + window;
        budget.check_at(cutoff)?;
        assert_eq!(budget.until(), cutoff + Duration::from_millis(299_946));

        let summary = Event::SummaryDelta { delta: "b".into() };
        budget.record(&summary, cutoff + Duration::from_secs(250));
        let arguments = Event::ArgumentsDelta {
            output_index: 0,
            delta: "c".into(),
        };
        budget.record(&arguments, start + Duration::from_secs(800));
        budget.record(&delta, start + Duration::from_secs(1_000));
        assert_eq!(budget.until(), start + ceiling);
        assert!(budget.check_at(start + ceiling).is_err());
        assert_eq!(budget.fragments, [10_450, 1, 1]);
        Ok(())
    }

    #[test]
    fn empty_events_and_fixed_deadlines_cannot_renew() {
        let mut poll = || Ok(());
        let window = Duration::from_secs(300);
        let mut budget = StreamDeadline::monitored(window, window * 4, &mut poll);
        let until = budget.until();
        let before = Instant::now();
        budget.record(&Event::Other, before);
        budget.record(
            &Event::Delta {
                delta: String::new(),
            },
            before,
        );
        assert!(budget.check_at(until).is_err());
        assert_eq!(budget.fragments, [0; 3]);

        let mut fixed = StreamDeadline::fixed(window);
        let until = fixed.until();
        fixed.record(
            &Event::Delta {
                delta: "abc".into(),
            },
            before,
        );
        assert!(fixed.check_at(until).is_err());
    }
}
