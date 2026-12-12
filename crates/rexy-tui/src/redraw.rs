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
    refresh_at: Instant,
}

impl Frames {
    /// Starts with a frame requested.
    pub(crate) fn new(now: Instant) -> Self {
        Self {
            requested: true,
            input: false,
            drawn: None,
            refresh_at: now + IDLE_FRAME,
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
        now >= self.refresh_at || self.input || (self.requested && self.spacing_elapsed(now))
    }

    /// Returns how long until the next frame can be due.
    pub(crate) fn wait(&self, now: Instant) -> Duration {
        let refresh = self.refresh_at.saturating_duration_since(now);
        if !self.requested {
            return refresh;
        }
        if self.input {
            return Duration::ZERO;
        }
        let spacing = self.drawn.map_or(Duration::ZERO, |at| {
            MIN_INTERVAL.saturating_sub(now.duration_since(at))
        });
        spacing.min(refresh)
    }

    /// Satisfies pending requests and schedules the next animation or idle frame.
    pub(crate) fn drew(&mut self, now: Instant, redraw_after: Option<Duration>) {
        self.requested = false;
        self.input = false;
        self.drawn = Some(now);
        let delay = redraw_after
            .unwrap_or(IDLE_FRAME)
            .clamp(MIN_INTERVAL, IDLE_FRAME);
        self.refresh_at = now + delay;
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
        frames.drew(start, None);
        let now = start + Duration::from_millis(20);
        for _ in 0..100 {
            frames.request();
        }

        let mut drawn = 0;
        while frames.due(now) {
            frames.drew(now, None);
            drawn += 1;
        }

        assert_eq!(drawn, 1);
    }

    #[test]
    fn frames_are_spaced_to_about_120_per_second() {
        let start = Instant::now();
        let mut frames = Frames::new(start);
        frames.drew(start, None);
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
        frames.drew(start, None);

        frames.request_input();

        assert!(frames.due(start + Duration::from_millis(1)));
        frames.drew(start + Duration::from_millis(1), None);
        assert!(!frames.due(start + Duration::from_millis(2)));
    }

    #[test]
    fn animation_wakes_a_quiet_screen_until_the_next_draw_clears_it() {
        let start = Instant::now();
        let mut frames = Frames::new(start);
        let step = Duration::from_millis(80);
        frames.drew(start, Some(step));

        assert_eq!(frames.wait(start), step);
        assert!(!frames.due(start + step / 2));
        assert!(frames.due(start + step));

        frames.drew(start + step, None);
        assert_eq!(frames.wait(start + step), IDLE_FRAME);
        assert!(!frames.due(start + step * 2));
    }

    #[test]
    fn an_idle_screen_redraws_once_per_idle_interval() {
        let start = Instant::now();
        let mut frames = Frames::new(start);
        frames.drew(start, None);

        assert!(!frames.due(start + Duration::from_millis(500)));
        assert!(frames.due(start + IDLE_FRAME));
    }
}
