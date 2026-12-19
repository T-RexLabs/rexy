//! Owns the captured baselines and background jobs of active qualifications.

use super::{
    collect, lost_baseline, now_ms, Error, Qualified, Rejection, TaskDisposition, TaskQualification,
};
use std::{
    collections::BTreeMap,
    sync::{
        atomic::{AtomicBool, Ordering},
        Arc, Mutex,
    },
    thread::{self, JoinHandle},
    time::Duration,
};

#[derive(Default)]
pub(super) struct Qualifications {
    lanes: BTreeMap<String, QualificationLane>,
}

impl Qualifications {
    pub(super) fn prepare(
        &mut self,
        session: &str,
        source: i64,
        previous: Option<&TaskQualification>,
        capture: impl FnOnce() -> Result<collect::Baseline, &'static str>,
    ) -> Result<&mut QualificationLane, Rejection> {
        if self
            .lanes
            .get(session)
            .is_some_and(|lane| lane.source_sequence != source)
        {
            self.lanes.remove(session);
        }
        if let Some(pending) = previous {
            if self.lanes.get(session).is_none_or(|lane| {
                lane.revision != pending.baseline_revision || lane.source_sequence != source
            }) {
                return Err(lost_baseline());
            }
        }
        if !self.lanes.contains_key(session) {
            if self.lanes.len() >= 4 {
                return Err("task_qualification_busy".into());
            }
            let baseline = capture()?;
            let revision = baseline.revision().to_owned();
            self.lanes.insert(
                session.to_owned(),
                QualificationLane {
                    source_sequence: source,
                    revision,
                    baseline: Arc::new(Mutex::new(baseline)),
                    job: None,
                },
            );
        }
        let lane = self.lanes.get_mut(session).ok_or("task_baseline_lost")?;
        if lane.job.is_some() {
            return Err("task_qualification_pending".into());
        }
        Ok(lane)
    }

    pub(super) fn poll(
        &mut self,
        session: &str,
        pending: &TaskQualification,
        wait: bool,
        deadline_ms: i64,
        stopping: &AtomicBool,
        interrupted: impl Fn() -> Result<bool, Error>,
    ) -> Result<Option<Result<Qualified, Rejection>>, Error> {
        let Some(lane) = self.lanes.get_mut(session) else {
            return Ok(Some(Err(lost_baseline())));
        };
        if lane.source_sequence != pending.source_sequence
            || lane.revision != pending.baseline_revision
        {
            return Ok(Some(Err(lost_baseline())));
        }
        let Some(job) = lane
            .job
            .as_ref()
            .filter(|job| job.proposal_sequence == pending.proposal_sequence)
        else {
            return Ok(Some(Err(lost_baseline())));
        };
        while wait
            && !job.handle.is_finished()
            && !stopping.load(Ordering::Relaxed)
            && now_ms() < deadline_ms
        {
            if interrupted()? {
                return Ok(None);
            }
            thread::sleep(Duration::from_millis(25));
        }
        if !job.handle.is_finished() {
            return Ok(None);
        }
        let Some(job) = lane.job.take() else {
            return Ok(Some(Err(lost_baseline())));
        };
        Ok(Some(
            job.handle.join().unwrap_or_else(|_| Err(lost_baseline())),
        ))
    }

    pub(super) fn release(&mut self, session: &str) {
        self.lanes.remove(session);
    }
}

pub(super) struct QualificationLane {
    source_sequence: i64,
    revision: String,
    baseline: Arc<Mutex<collect::Baseline>>,
    job: Option<QualificationJob>,
}

struct QualificationJob {
    proposal_sequence: i64,
    stop: Arc<AtomicBool>,
    handle: JoinHandle<Result<Qualified, Rejection>>,
}

impl Drop for QualificationLane {
    fn drop(&mut self) {
        if let Some(job) = &self.job {
            job.stop.store(true, Ordering::Relaxed);
        }
    }
}

impl QualificationLane {
    pub(super) fn start(
        &mut self,
        proposal_sequence: i64,
        stop: Arc<AtomicBool>,
        qualify: impl FnOnce(&mut collect::Baseline) -> Result<Qualified, Rejection> + Send + 'static,
    ) -> Result<TaskDisposition, Rejection> {
        let baseline = self.baseline.clone();
        let handle = thread::Builder::new()
            .name("rexy-task-qualification".into())
            .spawn(move || {
                let mut baseline = baseline.lock().map_err(|_| lost_baseline())?;
                qualify(&mut baseline)
            })
            .map_err(|_| "task_qualification_unavailable")?;
        self.job = Some(QualificationJob {
            proposal_sequence,
            stop,
            handle,
        });
        Ok(TaskDisposition::Pending {
            baseline_revision: self.revision.clone(),
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{workspace::Workspace, Failure};
    use std::{cell::Cell, sync::mpsc};

    #[test]
    fn a_reopened_session_cannot_replace_the_recorded_baseline() {
        let pending = TaskQualification {
            source_sequence: 1,
            proposal_sequence: 2,
            baseline_revision: "original".into(),
            host_owned: true,
        };
        let mut jobs = Qualifications::default();
        let recaptured = Cell::new(false);
        let result = jobs.prepare("session", 1, Some(&pending), || {
            recaptured.set(true);
            Err("unexpected_capture")
        });
        assert_eq!(
            result.err().map(|error| error.code),
            Some("task_baseline_lost")
        );
        assert!(!recaptured.get());
    }

    #[test]
    fn releasing_a_session_signals_its_running_job() -> Result<(), Failure> {
        let directory = tempfile::tempdir()?;
        let workspace = Workspace::open(directory.path())?;
        let mut jobs = Qualifications::default();
        let lane = jobs
            .prepare("session", 1, None, || {
                collect::Baseline::capture(&workspace, &[], &|| false)
            })
            .map_err(|error| error.code)?;

        let stop = Arc::new(AtomicBool::new(false));
        let (resume, wait) = mpsc::channel();
        let (finished, observed) = mpsc::channel();
        lane.start(2, stop.clone(), move |_| {
            wait.recv().map_err(|_| lost_baseline())?;
            finished
                .send(stop.load(Ordering::Relaxed))
                .map_err(|_| lost_baseline())?;
            Err(lost_baseline())
        })
        .map_err(|error| error.code)?;

        jobs.release("session");
        resume.send(())?;
        assert!(observed.recv_timeout(Duration::from_secs(5))?);
        Ok(())
    }
}
