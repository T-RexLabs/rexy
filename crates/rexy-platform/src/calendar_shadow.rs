use crate::{
    digest,
    evaluation::Checker,
    now,
    sources::{Apply, Effect, Proof, SourceError, Sources},
    Result,
};
use harness_store::Verdict;
use rusqlite::{params, Connection, OpenFlags, OptionalExtension};
use serde::Serialize;
use serde_json::{json, Value};
use std::path::Path;

const CONTRACT: &str = "calendar-booking-shadow-v1";
const MAX_ATTEMPTS: i64 = 6;
const RETRY_BASE_MS: i64 = 5_000;

#[derive(Serialize)]
struct Report<'a> {
    schema: u32,
    contract: &'static str,
    recorded_at_ms: i64,
    action_id: Option<&'a str>,
    intent_digest: String,
    accepted_observation_digest: Option<String>,
    replay_observation_digest: Option<String>,
    normal_outcome: &'a str,
    execution: Execution,
    error: Option<&'static str>,
}

impl<'a> Report<'a> {
    fn new(
        pending: &'a Pending,
        input: Option<&'a Apply>,
        intent_digest: String,
        execution: Execution,
        error: &'static str,
    ) -> Self {
        Self {
            schema: 1,
            contract: CONTRACT,
            recorded_at_ms: now(),
            action_id: input.map(|input| input.id.as_str()),
            intent_digest,
            accepted_observation_digest: None,
            replay_observation_digest: None,
            normal_outcome: &pending.outcome,
            execution,
            error: (!error.is_empty()).then_some(error),
        }
    }
}

#[derive(Serialize)]
#[serde(tag = "state", rename_all = "snake_case")]
enum Execution {
    NoConfirmedObservation,
    ReplayUnavailable,
    Unavailable,
    Unconfirmed {
        checker_digest: String,
    },
    Bend {
        checker_digest: String,
        verdict: Verdict,
    },
}

// Persist the shadow request after the ordinary outcome has been saved.
pub(crate) fn enqueue(db: &Connection, job: &str, position: i64, input: &Apply) -> Result<()> {
    if matches!(input.effect, Effect::Book { .. } | Effect::BookEvent { .. }) {
        db.execute(
            "INSERT OR IGNORE INTO booking_shadow_reports(job,position,contract,intent)
             VALUES (?1,?2,?3,?4)",
            params![job, position, CONTRACT, serde_json::to_string(input)?],
        )?;
    }
    Ok(())
}

struct Pending {
    job: String,
    position: i64,
    intent: String,
    outcome: String,
    observation: Option<String>,
    attempts: i64,
}

enum Replay {
    Observed(Option<Proof>),
    Failed(Execution, &'static str),
    Later,
}

// Re-observe a booking whose effect result is final. A shadow check never dispatches a write or changes the booking verdict.
// Rows whose effect is pending, checking or unconfirmed wait: an unconfirmed effect can still be re-checked and resolve to a
// different outcome, and a report is written only once.
pub(crate) fn advance(db: &Connection, sources: &Sources) -> Result<()> {
    let pending = db
        .query_row(
            "SELECT s.job,s.position,s.intent,e.state,e.proof,s.attempts
         FROM booking_shadow_reports s JOIN effect_results e USING (job,position)
         WHERE s.contract=?1 AND s.report IS NULL AND e.state IN ('confirmed','failed')
           AND s.retry_at<=?2 ORDER BY s.rowid LIMIT 1",
            params![CONTRACT, now()],
            |row| {
                Ok(Pending {
                    job: row.get(0)?,
                    position: row.get(1)?,
                    intent: row.get(2)?,
                    outcome: row.get(3)?,
                    observation: row.get(4)?,
                    attempts: row.get(5)?,
                })
            },
        )
        .optional()?;
    let Some(pending) = pending else {
        return Ok(());
    };
    let Ok(input) = serde_json::from_str::<Apply>(&pending.intent) else {
        let intent_digest = digest(pending.intent.as_bytes());
        return finish(
            db,
            &pending,
            &Report::new(
                &pending,
                None,
                intent_digest,
                Execution::Unavailable,
                "intent_invalid",
            ),
        );
    };
    let Ok(accepted) = pending
        .observation
        .as_deref()
        .map(serde_json::from_str::<Proof>)
        .transpose()
    else {
        let intent_digest = value_digest(&input)?;
        return finish(
            db,
            &pending,
            &Report::new(
                &pending,
                Some(&input),
                intent_digest,
                Execution::Unavailable,
                "proof_invalid",
            ),
        );
    };
    let (replay, execution, error) = match accepted.as_ref() {
        None => (None, Execution::NoConfirmedObservation, ""),
        Some(accepted) => match replay(sources, &input, &pending) {
            Replay::Later => return defer(db, &pending),
            Replay::Failed(execution, error) => (None, execution, error),
            Replay::Observed(None) => (None, Execution::ReplayUnavailable, "replay_missing"),
            Replay::Observed(Some(replay)) => match check(&input, accepted, &replay) {
                Ok(execution) => (Some(replay), execution, ""),
                Err(_) => (Some(replay), Execution::Unavailable, "check_error"),
            },
        },
    };
    let mut report = Report::new(
        &pending,
        Some(&input),
        value_digest(&input)?,
        execution,
        error,
    );
    report.accepted_observation_digest = accepted.as_ref().map(value_digest).transpose()?;
    report.replay_observation_digest = replay.as_ref().map(value_digest).transpose()?;
    finish(db, &pending, &report)
}

// Classify the replay: transient outages are retried later, everything else is final.
fn replay(sources: &Sources, input: &Apply, pending: &Pending) -> Replay {
    match sources.proof(input) {
        Ok(proof) => Replay::Observed(proof),
        Err(SourceError::Unavailable) if pending.attempts + 1 < MAX_ATTEMPTS => Replay::Later,
        Err(SourceError::Unavailable) => {
            Replay::Failed(Execution::ReplayUnavailable, "source_unavailable")
        }
        Err(SourceError::Rejected(_)) => Replay::Failed(Execution::Unavailable, "source_rejected"),
        Err(SourceError::Invalid) => Replay::Failed(Execution::Unavailable, "source_invalid"),
    }
}

// Back off exponentially so a slow source neither spins nor blocks later rows.
fn defer(db: &Connection, pending: &Pending) -> Result<()> {
    let delay = RETRY_BASE_MS << pending.attempts.clamp(0, 6);
    db.execute(
        "UPDATE booking_shadow_reports SET attempts=attempts+1,retry_at=?4
         WHERE job=?1 AND position=?2 AND contract=?3 AND report IS NULL",
        params![
            pending.job,
            pending.position,
            CONTRACT,
            now().saturating_add(delay)
        ],
    )?;
    Ok(())
}

fn finish(db: &Connection, pending: &Pending, report: &Report<'_>) -> Result<()> {
    db.execute(
        "UPDATE booking_shadow_reports SET report=?4 WHERE job=?1 AND position=?2 AND contract=?3 AND report IS NULL",
        params![pending.job, pending.position, CONTRACT, serde_json::to_string(report)?],
    )?;
    Ok(())
}

fn check(input: &Apply, accepted: &Proof, replay: &Proof) -> Result<Execution> {
    let Ok(checker) = Checker::open() else {
        return Ok(Execution::Unavailable);
    };
    let Some(checker_digest) = checker.artifact_digest().map(str::to_owned) else {
        return Ok(Execution::Unavailable);
    };

    let pairs = [
        (
            digest(input.id.as_bytes()),
            digest(accepted.action_id.as_bytes()),
        ),
        (
            value_digest(&input.effect)?,
            value_digest(&accepted.effect)?,
        ),
        (
            value_digest(&true)?,
            value_digest(&valid_identity(accepted))?,
        ),
        (
            digest(input.id.as_bytes()),
            digest(replay.action_id.as_bytes()),
        ),
        (value_digest(&input.effect)?, value_digest(&replay.effect)?),
        (effect_identity(accepted)?, effect_identity(replay)?),
    ];
    Ok(match checker.compare(pairs) {
        Ok(verdict) => Execution::Bend {
            checker_digest,
            verdict,
        },
        Err(_) => Execution::Unconfirmed { checker_digest },
    })
}

fn valid_identity(proof: &Proof) -> bool {
    !proof.target.trim().is_empty()
        && !proof.revision.trim().is_empty()
        && !proof.reference.trim().is_empty()
}

fn effect_identity(proof: &Proof) -> Result<String> {
    // The revision (a provider change key) moves on any later edit, so it stays in the observation digests as information only.
    value_digest(&(&proof.target, &proof.reference))
}

fn value_digest<T: Serialize>(value: &T) -> Result<String> {
    Ok(digest(&serde_json::to_vec(value)?))
}

pub(crate) fn history(path: &Path, job: &str) -> Result<Value> {
    let db = Connection::open_with_flags(path, OpenFlags::SQLITE_OPEN_READ_ONLY)?;
    let table_exists: bool = db.query_row(
        "SELECT EXISTS(SELECT 1 FROM sqlite_schema WHERE name='booking_shadow_reports' AND type='table')",
        [],
        |row| row.get(0),
    )?;
    let mut reports = Vec::new();
    if table_exists {
        let mut statement = db.prepare(
            "SELECT report FROM booking_shadow_reports WHERE job=?1 ORDER BY position,contract",
        )?;
        let rows = statement.query_map([job], |row| row.get::<_, Option<String>>(0))?;
        for row in rows {
            let report = row?
                .map(|json| serde_json::from_str::<Value>(&json))
                .transpose()?;
            reports.push(report.unwrap_or_else(|| json!({"execution":{"state":"queued"}})));
        }
    }
    Ok(json!({"schema":1,"booking":job,"reports":reports}))
}

#[cfg(all(test, any(target_os = "linux", target_os = "macos")))]
mod tests {
    use super::*;

    #[test]
    fn actual_bend_checker_rejects_changed_provider_event() -> Result<()> {
        let input = Apply {
            id: "action".into(),
            effect: Effect::BookEvent {
                person: "attendee".into(),
                slots: vec!["week-1100".into()],
                time_zone: "Europe/Stockholm".into(),
                kind: None,
            },
        };
        let accepted = Proof {
            action_id: input.id.clone(),
            target: "original-event".into(),
            revision: "1".into(),
            reference: "provider://event/original".into(),
            description: String::new(),
            effect: input.effect.clone(),
        };
        let mut replay = accepted.clone();
        replay.target = "different-event".into();
        assert!(matches!(
            check(&input, &accepted, &replay)?,
            Execution::Bend {
                verdict: Verdict::Fail,
                ..
            }
        ));

        replay.target.clone_from(&accepted.target);
        let Effect::BookEvent { slots, .. } = &mut replay.effect else {
            return Err("Expected booking effect".into());
        };
        slots[0] = "week-1130".into();
        assert!(matches!(
            check(&input, &accepted, &replay)?,
            Execution::Bend {
                verdict: Verdict::Fail,
                ..
            }
        ));
        assert!(matches!(
            check(&input, &accepted, &accepted)?,
            Execution::Bend {
                verdict: Verdict::Pass,
                ..
            }
        ));
        Ok(())
    }

    #[test]
    fn later_provider_revision_does_not_change_the_booking_identity() -> Result<()> {
        let input = Apply {
            id: "action".into(),
            effect: Effect::BookEvent {
                person: "attendee".into(),
                slots: vec!["week-1100".into()],
                time_zone: "Europe/Stockholm".into(),
                kind: None,
            },
        };
        let accepted = Proof {
            action_id: input.id.clone(),
            target: "event".into(),
            revision: "change-key-1".into(),
            reference: "provider://event".into(),
            description: String::new(),
            effect: input.effect.clone(),
        };
        let mut replay = accepted.clone();
        replay.revision = "change-key-2".into();
        assert!(matches!(
            check(&input, &accepted, &replay)?,
            Execution::Bend {
                verdict: Verdict::Pass,
                ..
            }
        ));
        replay.reference = "provider://other".into();
        assert!(matches!(
            check(&input, &accepted, &replay)?,
            Execution::Bend {
                verdict: Verdict::Fail,
                ..
            }
        ));
        Ok(())
    }
}

#[cfg(test)]
mod queue_tests {
    use super::*;

    fn effect() -> Effect {
        Effect::BookEvent {
            person: "attendee".into(),
            slots: vec!["week-1100".into()],
            time_zone: "Europe/Stockholm".into(),
            kind: None,
        }
    }

    fn proof(id: &str) -> Proof {
        Proof {
            action_id: id.into(),
            target: "event".into(),
            revision: "1".into(),
            reference: "provider://event".into(),
            description: String::new(),
            effect: effect(),
        }
    }

    fn database() -> Result<Connection> {
        let db = Connection::open_in_memory()?;
        db.execute_batch(include_str!("schema.sql"))?;
        Ok(db)
    }

    fn queue(
        db: &Connection,
        job: &str,
        state: &str,
        proof: Option<&Proof>,
        intent: &str,
    ) -> Result<()> {
        db.execute(
            "INSERT INTO jobs(key,fingerprint,capability,version,title,status,created,updated) VALUES (?1,'f','c','1','t','queued',0,0)",
            [job],
        )?;
        db.execute(
            "INSERT INTO effect_results VALUES (?1,0,?2,'',?3)",
            params![job, state, proof.map(serde_json::to_string).transpose()?],
        )?;
        db.execute(
            "INSERT INTO booking_shadow_reports(job,position,contract,intent) VALUES (?1,0,?2,?3)",
            params![job, CONTRACT, intent],
        )?;
        Ok(())
    }

    fn intent(id: &str) -> Result<String> {
        Ok(serde_json::to_string(&Apply {
            id: id.into(),
            effect: effect(),
        })?)
    }

    fn report(db: &Connection, job: &str) -> Result<Option<Value>> {
        let text: Option<String> = db.query_row(
            "SELECT report FROM booking_shadow_reports WHERE job=?1",
            [job],
            |row| row.get(0),
        )?;
        Ok(text.map(|text| serde_json::from_str(&text)).transpose()?)
    }

    fn offline() -> Sources {
        Sources::new("http://127.0.0.1:1".into(), "token".into())
    }

    #[test]
    fn effect_still_being_rechecked_is_not_reported() -> Result<()> {
        let db = database()?;
        queue(&db, "a", "checking", None, &intent("a")?)?;
        advance(&db, &offline())?;
        assert!(report(&db, "a")?.is_none());
        Ok(())
    }

    #[test]
    fn permanently_bad_row_does_not_block_later_rows() -> Result<()> {
        let db = database()?;
        queue(&db, "bad", "failed", None, "not json")?;
        queue(&db, "good", "failed", None, &intent("good")?)?;
        for _ in 0..2 {
            let _ = advance(&db, &offline());
        }
        let bad = report(&db, "bad")?.ok_or("Missing report for the bad row")?;
        assert_eq!(bad["execution"]["state"], "unavailable");
        assert_eq!(bad["error"], "intent_invalid");
        let good = report(&db, "good")?.ok_or("Missing report for the good row")?;
        assert_eq!(good["execution"]["state"], "no_confirmed_observation");
        Ok(())
    }

    #[test]
    fn transient_outage_defers_without_blocking_or_final_report() -> Result<()> {
        let db = database()?;
        queue(
            &db,
            "slow",
            "confirmed",
            Some(&proof("slow")),
            &intent("slow")?,
        )?;
        queue(&db, "other", "failed", None, &intent("other")?)?;
        let sources = offline().with_proof_source(|_| Err(SourceError::Unavailable));
        advance(&db, &sources)?;
        assert!(report(&db, "slow")?.is_none());
        advance(&db, &sources)?;
        assert!(report(&db, "other")?.is_some());
        Ok(())
    }

    #[test]
    fn rejected_source_response_is_recorded_with_its_class() -> Result<()> {
        let db = database()?;
        queue(&db, "a", "confirmed", Some(&proof("a")), &intent("a")?)?;
        let sources = offline().with_proof_source(|_| Err(SourceError::Rejected(403)));
        advance(&db, &sources)?;
        let saved = report(&db, "a")?.ok_or("Missing report")?;
        assert_eq!(saved["execution"]["state"], "unavailable");
        assert_eq!(saved["error"], "source_rejected");
        Ok(())
    }

    #[test]
    fn persistent_outage_ends_with_a_recorded_class() -> Result<()> {
        let db = database()?;
        queue(&db, "a", "confirmed", Some(&proof("a")), &intent("a")?)?;
        let sources = offline().with_proof_source(|_| Err(SourceError::Unavailable));
        for _ in 0..MAX_ATTEMPTS {
            db.execute("UPDATE booking_shadow_reports SET retry_at=0", [])?;
            advance(&db, &sources)?;
        }
        let saved = report(&db, "a")?.ok_or("Missing report")?;
        assert_eq!(saved["execution"]["state"], "replay_unavailable");
        assert_eq!(saved["error"], "source_unavailable");
        Ok(())
    }

    #[test]
    fn database_created_before_shadow_reports_still_works() -> Result<()> {
        let directory = tempfile::tempdir()?;
        let path = directory.path().join("connected.sqlite");
        let schema = include_str!("schema.sql");
        let start = schema
            .find("CREATE TABLE IF NOT EXISTS booking_shadow_reports")
            .ok_or("Missing shadow table")?;
        let end = start + schema[start..].find(";\n").ok_or("Unterminated table")? + 2;
        let prior = format!("{}{}", &schema[..start], &schema[end..]);
        assert!(!prior.contains("booking_shadow_reports"));
        Connection::open(&path)?.execute_batch(&prior)?;

        assert_eq!(history(&path, "job")?["reports"], json!([]));
        let db = crate::data::initialize(&path)?;
        queue(&db, "job", "failed", None, &intent("job")?)?;
        advance(&db, &offline())?;
        assert_eq!(
            history(&path, "job")?["reports"][0]["execution"]["state"],
            "no_confirmed_observation"
        );
        Ok(())
    }
}
