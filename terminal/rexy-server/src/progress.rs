//! Tells subscribed connections that a session has new events or a new draft.
//!
//! The worker touches a session when it publishes a draft, and a scan notices
//! events that any writer appended. A coalescer bounds how often one session
//! can notify, so a fast token stream cannot flood a socket.

use std::{
    collections::{BTreeMap, BTreeSet},
    sync::{
        atomic::{AtomicBool, Ordering},
        mpsc::{self, Receiver, Sender},
        Arc, Condvar, Mutex, MutexGuard, PoisonError,
    },
    time::{Duration, Instant},
};

/// Shortest time between two notifications for one session.
const MIN_GAP: Duration = Duration::from_millis(25);
/// How often the stored event cursors of followed sessions are compared.
const SCAN_INTERVAL: Duration = Duration::from_millis(50);

/// Remembers which sessions changed and releases each at a bounded rate.
struct Coalescer {
    gap: Duration,
    last: BTreeMap<String, Instant>,
    waiting: BTreeSet<String>,
}

impl Coalescer {
    fn new(gap: Duration) -> Self {
        Self {
            gap,
            last: BTreeMap::new(),
            waiting: BTreeSet::new(),
        }
    }

    fn mark(&mut self, session: &str) {
        self.waiting.insert(session.into());
    }

    /// Returns the changed sessions whose gap since their last release has passed.
    fn release(&mut self, now: Instant) -> Vec<String> {
        let ready: Vec<String> = self
            .waiting
            .iter()
            .filter(|session| self.ready(session, now))
            .cloned()
            .collect();
        for session in &ready {
            self.waiting.remove(session);
            self.last.insert(session.clone(), now);
        }
        let gap = self.gap;
        self.last.retain(|_, at| now.duration_since(*at) < gap);
        ready
    }

    fn ready(&self, session: &str, now: Instant) -> bool {
        self.last
            .get(session)
            .is_none_or(|at| now.duration_since(*at) >= self.gap)
    }

    /// Returns how long until a waiting session may be released.
    fn next_due(&self, now: Instant) -> Option<Duration> {
        self.waiting
            .iter()
            .map(|session| {
                self.last.get(session).map_or(Duration::ZERO, |at| {
                    self.gap.saturating_sub(now.duration_since(*at))
                })
            })
            .min()
    }
}

struct Outlet {
    session: Option<String>,
    sender: Sender<String>,
}

struct Inner {
    coalescer: Coalescer,
    outlets: BTreeMap<u64, Outlet>,
    summarizing: Option<String>,
    next_outlet: u64,
    /// Last scanned event cursor of each followed session.
    cursors: BTreeMap<String, i64>,
}

impl Inner {
    fn followed(&self) -> BTreeSet<String> {
        self.outlets
            .values()
            .filter_map(|outlet| outlet.session.clone())
            .collect()
    }
}

/// Shared by the worker, the dispatcher thread and every connection.
pub(crate) struct Progress {
    inner: Mutex<Inner>,
    wake: Condvar,
}

impl Progress {
    pub(crate) fn new() -> Self {
        Self::with_gap(MIN_GAP)
    }

    fn with_gap(gap: Duration) -> Self {
        Self {
            inner: Mutex::new(Inner {
                coalescer: Coalescer::new(gap),
                outlets: BTreeMap::new(),
                summarizing: None,
                next_outlet: 0,
                cursors: BTreeMap::new(),
            }),
            wake: Condvar::new(),
        }
    }

    fn lock(&self) -> MutexGuard<'_, Inner> {
        self.inner.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// The workspace worker runs one session at a time. Publish only the
    /// activity phase, never the contents of the summary.
    pub(crate) fn set_summarizing(&self, session: &str, active: bool) {
        self.lock().summarizing = active.then(|| session.to_owned());
        self.touch(session);
    }

    pub(crate) fn summarizing(&self, session: &str) -> bool {
        self.lock().summarizing.as_deref() == Some(session)
    }

    /// Records that `session` changed. The dispatcher notifies its followers.
    pub(crate) fn touch(&self, session: &str) {
        self.lock().coalescer.mark(session);
        self.wake.notify_one();
    }

    /// Wakes the dispatcher so it notices a set stop flag at once.
    pub(crate) fn wake(&self) {
        self.wake.notify_all();
    }

    /// Opens an outlet for one connection. The receiver yields the sessions
    /// that changed while the connection follows them.
    pub(crate) fn subscribe(self: &Arc<Self>) -> (Follow, Receiver<String>) {
        let (sender, receiver) = mpsc::channel();
        let mut inner = self.lock();
        let id = inner.next_outlet;
        inner.next_outlet += 1;
        inner.outlets.insert(
            id,
            Outlet {
                session: None,
                sender,
            },
        );
        drop(inner);
        (
            Follow {
                id,
                hub: Arc::clone(self),
            },
            receiver,
        )
    }

    /// Notifies followers until `stop` is set. `cursor` reads the latest event
    /// sequence of a session, and a change in it counts as progress.
    pub(crate) fn run(&self, stop: &AtomicBool, cursor: impl Fn(&str) -> Option<i64>) {
        let mut next_scan = Instant::now();
        while !stop.load(Ordering::Relaxed) {
            let now = Instant::now();
            if now >= next_scan {
                self.scan(&cursor);
                next_scan = now + SCAN_INTERVAL;
            }
            self.deliver(Instant::now());
            self.sleep(next_scan);
        }
    }

    fn scan(&self, cursor: &impl Fn(&str) -> Option<i64>) {
        let followed = self.lock().followed();
        let latest: Vec<(String, i64)> = followed
            .into_iter()
            .filter_map(|session| cursor(&session).map(|latest| (session, latest)))
            .collect();
        let mut inner = self.lock();
        inner
            .cursors
            .retain(|session, _| latest.iter().any(|(followed, _)| followed == session));
        for (session, latest) in latest {
            let changed = inner
                .cursors
                .insert(session.clone(), latest)
                .is_some_and(|previous| previous != latest);
            if changed {
                inner.coalescer.mark(&session);
            }
        }
    }

    fn deliver(&self, now: Instant) {
        let mut inner = self.lock();
        for session in inner.coalescer.release(now) {
            for outlet in inner.outlets.values() {
                if outlet.session.as_deref() == Some(session.as_str()) {
                    let _ = outlet.sender.send(session.clone());
                }
            }
        }
    }

    fn sleep(&self, next_scan: Instant) {
        let now = Instant::now();
        let inner = self.lock();
        let scan_in = next_scan.saturating_duration_since(now);
        let timeout = inner
            .coalescer
            .next_due(now)
            .map_or(scan_in, |due| due.min(scan_in));
        if !timeout.is_zero() {
            drop(
                self.wake
                    .wait_timeout(inner, timeout)
                    .unwrap_or_else(PoisonError::into_inner),
            );
        }
    }
}

/// One connection's subscription. Dropping it closes the outlet.
pub(crate) struct Follow {
    id: u64,
    hub: Arc<Progress>,
}

impl Follow {
    /// Follows `session` instead of the one followed before.
    pub(crate) fn follow(&self, session: &str) {
        if let Some(outlet) = self.hub.lock().outlets.get_mut(&self.id) {
            outlet.session = Some(session.into());
        }
    }
}

impl Drop for Follow {
    fn drop(&mut self) {
        self.hub.lock().outlets.remove(&self.id);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::thread;

    #[test]
    fn coalescer_bounds_the_release_rate_of_one_session() {
        let gap = Duration::from_millis(25);
        let mut coalescer = Coalescer::new(gap);
        let start = Instant::now();
        let mut released = 0;
        for millisecond in 0..1000_u64 {
            coalescer.mark("s");
            released += coalescer
                .release(start + Duration::from_millis(millisecond))
                .len();
        }
        assert_eq!(released, 40, "one release per gap, not one per mark");
    }

    #[test]
    fn coalescer_keeps_sessions_independent_and_reports_the_wait() {
        let gap = Duration::from_millis(25);
        let mut coalescer = Coalescer::new(gap);
        let start = Instant::now();
        coalescer.mark("a");
        assert_eq!(coalescer.release(start), ["a"]);
        coalescer.mark("a");
        coalescer.mark("b");
        assert_eq!(coalescer.release(start + Duration::from_millis(5)), ["b"]);
        assert_eq!(
            coalescer.next_due(start + Duration::from_millis(5)),
            Some(Duration::from_millis(20))
        );
        assert_eq!(coalescer.release(start + gap), ["a"]);
        assert_eq!(coalescer.next_due(start + gap), None);
    }

    /// A dispatcher thread that stops and joins when dropped.
    struct Running {
        hub: Arc<Progress>,
        stop: Arc<AtomicBool>,
        worker: Option<thread::JoinHandle<()>>,
    }

    fn start(hub: &Arc<Progress>) -> Running {
        start_with(hub, |_| None)
    }

    fn start_with(
        hub: &Arc<Progress>,
        cursor: impl Fn(&str) -> Option<i64> + Send + 'static,
    ) -> Running {
        let stop = Arc::new(AtomicBool::new(false));
        let worker = {
            let (hub, stop) = (Arc::clone(hub), Arc::clone(&stop));
            thread::spawn(move || hub.run(&stop, cursor))
        };
        Running {
            hub: Arc::clone(hub),
            stop,
            worker: Some(worker),
        }
    }

    impl Drop for Running {
        fn drop(&mut self) {
            self.stop.store(true, Ordering::Relaxed);
            self.hub.wake();
            if let Some(worker) = self.worker.take() {
                let _ = worker.join();
            }
        }
    }

    #[test]
    fn a_touched_session_reaches_its_follower_without_waiting_for_a_scan() {
        let hub = Arc::new(Progress::new());
        let (follow, receiver) = hub.subscribe();
        follow.follow("s");
        let _running = start(&hub);
        thread::sleep(Duration::from_millis(80));

        let touched = Instant::now();
        hub.touch("s");
        let session = receiver.recv_timeout(Duration::from_secs(2));

        assert_eq!(session.as_deref(), Ok("s"));
        assert!(
            touched.elapsed() < Duration::from_millis(40),
            "notified after {:?}",
            touched.elapsed()
        );
    }

    #[test]
    fn a_burst_of_touches_sends_a_bounded_number_of_notifications() {
        let hub = Arc::new(Progress::with_gap(Duration::from_millis(20)));
        let (follow, receiver) = hub.subscribe();
        follow.follow("s");
        let _running = start(&hub);
        thread::sleep(Duration::from_millis(80));

        let burst = Instant::now();
        while burst.elapsed() < Duration::from_millis(200) {
            hub.touch("s");
        }
        thread::sleep(Duration::from_millis(60));
        let delivered = receiver.try_iter().count();

        assert!(delivered >= 5, "only {delivered} notifications");
        assert!(
            delivered <= 12,
            "{delivered} notifications for a 200 ms burst"
        );
    }

    #[test]
    fn only_followers_of_the_session_are_notified() {
        let hub = Arc::new(Progress::new());
        let (other, other_receiver) = hub.subscribe();
        other.follow("elsewhere");
        let (follow, receiver) = hub.subscribe();
        follow.follow("s");
        let _running = start(&hub);

        hub.touch("s");

        assert_eq!(
            receiver.recv_timeout(Duration::from_secs(2)).as_deref(),
            Ok("s")
        );
        assert!(other_receiver.try_recv().is_err());
    }

    #[test]
    fn a_changed_event_cursor_counts_as_progress() {
        use std::sync::atomic::AtomicI64;
        let hub = Arc::new(Progress::new());
        let (follow, receiver) = hub.subscribe();
        follow.follow("s");
        let cursor = Arc::new(AtomicI64::new(3));
        let observed = Arc::clone(&cursor);
        let _running = start_with(&hub, move |_| Some(observed.load(Ordering::Relaxed)));
        thread::sleep(Duration::from_millis(150));
        assert!(receiver.try_recv().is_err(), "the baseline is not progress");

        cursor.store(4, Ordering::Relaxed);

        assert_eq!(
            receiver.recv_timeout(Duration::from_secs(2)).as_deref(),
            Ok("s")
        );
    }
}
