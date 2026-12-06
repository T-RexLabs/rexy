//! Coalesces redraw requests into frames.

use std::time::{Duration, Instant};

/// Shortest time between two frames, about 120 frames per second.
const MIN_INTERVAL: Duration = Duration::from_millis(8);
/// Longest time without a frame. The idle frame keeps relative times current.
const IDLE_FRAME: Duration = Duration::from_secs(1);

/// Turns any number of redraw requests into one frame.
pub(crate) struct Frames {
    requested: bool,
    /// A key press or paste, which is drawn without waiting for the spacing.
    input: bool,
    drawn: Option<Instant>,
    idle_at: Instant,
}

impl Frames {
    /// Starts with a frame requested.
    pub(crate) fn new(now: Instant) -> Self {
        Self {
            requested: true,
            input: false,
            drawn: None,
            idle_at: now + IDLE_FRAME,
        }
    }

    /// Asks for a frame. Requests made before the next draw share it.
    pub(crate) fn request(&mut self) {
        self.requested = true;
    }

    /// Asks for a frame because of terminal input. Input arrives at human
    /// speed, so its frame is not delayed by the spacing.
    pub(crate) fn request_input(&mut self) {
        self.requested = true;
        self.input = true;
    }

    /// Returns whether a frame should be drawn at `now`.
    pub(crate) fn due(&self, now: Instant) -> bool {
        now >= self.idle_at || self.input || (self.requested && self.spacing_elapsed(now))
    }

    /// Returns how long until the next frame can be due.
    pub(crate) fn wait(&self, now: Instant) -> Duration {
        let idle = self.idle_at.saturating_duration_since(now);
        if !self.requested {
            return idle;
        }
        if self.input {
            return Duration::ZERO;
        }
        let spacing = self.drawn.map_or(Duration::ZERO, |at| {
            MIN_INTERVAL.saturating_sub(now.duration_since(at))
        });
        spacing.min(idle)
    }

    /// Records a drawn frame, which satisfies every request made so far.
    pub(crate) fn drew(&mut self, now: Instant) {
        self.requested = false;
        self.input = false;
        self.drawn = Some(now);
        self.idle_at = now + IDLE_FRAME;
    }

    fn spacing_elapsed(&self, now: Instant) -> bool {
        self.drawn
            .is_none_or(|at| now.duration_since(at) >= MIN_INTERVAL)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn many_requests_before_a_draw_produce_one_frame() {
        let start = Instant::now();
        let mut frames = Frames::new(start);
        frames.drew(start);
        let now = start + Duration::from_millis(20);
        for _ in 0..100 {
            frames.request();
        }

        let mut drawn = 0;
        while frames.due(now) {
            frames.drew(now);
            drawn += 1;
        }

        assert_eq!(drawn, 1);
    }

    #[test]
    fn frames_are_spaced_to_about_120_per_second() {
        let start = Instant::now();
        let mut frames = Frames::new(start);
        frames.drew(start);
        frames.request();

        assert!(!frames.due(start + Duration::from_millis(3)));
        assert_eq!(
            frames.wait(start + Duration::from_millis(3)),
            Duration::from_millis(5)
        );
        assert!(frames.due(start + MIN_INTERVAL));
    }

    #[test]
    fn input_is_drawn_without_waiting_for_the_spacing() {
        let start = Instant::now();
        let mut frames = Frames::new(start);
        frames.drew(start);

        frames.request_input();

        assert!(frames.due(start + Duration::from_millis(1)));
        frames.drew(start + Duration::from_millis(1));
        assert!(!frames.due(start + Duration::from_millis(2)));
    }

    #[test]
    fn an_idle_screen_redraws_once_per_idle_interval() {
        let start = Instant::now();
        let mut frames = Frames::new(start);
        frames.drew(start);

        assert!(!frames.due(start + Duration::from_millis(500)));
        assert!(frames.due(start + IDLE_FRAME));
    }
}
