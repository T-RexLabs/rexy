//! Tracks whether the server pushes progress for the open session.

use std::time::{Duration, Instant};

/// Time between event polls while the server pushes progress. The poll stays
/// as a fallback for changes the server does not announce.
const FALLBACK_POLL: Duration = Duration::from_secs(1);

/// The state of one connection's progress subscription.
#[derive(Default)]
pub(crate) struct Following {
    active: bool,
    missed: bool,
    last_poll: Option<Instant>,
}

impl Following {
    /// Forgets the subscription, which a new session or connection replaces.
    pub(crate) fn reset(&mut self) {
        *self = Self::default();
    }

    /// The server accepted the subscription.
    pub(crate) fn subscribed(&mut self) {
        self.active = true;
    }

    /// The server does not know how to push progress, so every tick polls.
    pub(crate) fn unsupported(&mut self) {
        self.active = false;
    }

    /// Records that an event poll was sent.
    pub(crate) fn polled(&mut self, now: Instant) {
        self.last_poll = Some(now);
    }

    /// Records progress that arrived while a read was in flight.
    pub(crate) fn missed(&mut self) {
        self.missed = true;
    }

    /// Returns whether progress arrived during the last read, and clears it.
    pub(crate) fn take_missed(&mut self) -> bool {
        std::mem::take(&mut self.missed)
    }

    /// Returns whether the timer tick should poll for events.
    pub(crate) fn poll_due(&self, now: Instant) -> bool {
        !self.active
            || self
                .last_poll
                .is_none_or(|at| now.duration_since(at) >= FALLBACK_POLL)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn without_a_subscription_every_tick_polls() {
        let mut following = Following::default();
        let now = Instant::now();
        following.polled(now);

        assert!(following.poll_due(now + Duration::from_millis(200)));
    }

    #[test]
    fn a_subscription_backs_the_poll_off_to_the_fallback_interval() {
        let mut following = Following::default();
        let now = Instant::now();
        following.subscribed();
        following.polled(now);

        assert!(!following.poll_due(now + Duration::from_millis(200)));
        assert!(following.poll_due(now + FALLBACK_POLL));
    }

    #[test]
    fn a_rejected_subscription_returns_to_polling() {
        let mut following = Following::default();
        let now = Instant::now();
        following.subscribed();
        following.polled(now);
        following.unsupported();

        assert!(following.poll_due(now + Duration::from_millis(200)));
    }
}
