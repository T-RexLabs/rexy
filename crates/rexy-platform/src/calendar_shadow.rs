use crate::{
    digest,
    evaluation::Checker,
    now,
    sources::{Apply, Effect, Proof, Sources},
    Result,
};
use harness_store::Verdict;
use rusqlite::{params, Connection, OpenFlags, OptionalExtension};
use serde::Serialize;
use serde_json::{json, Value};
use std::path::Path;

const CONTRACT: &str = "calendar-booking-shadow-v1";

#[derive(Serialize)]
struct Report<'a> {
    schema: u32,
    contract: &'static str,
    recorded_at_ms: i64,
    action_id: &'a str,
    intent_digest: String,
    accepted_observation_digest: Option<String>,
    replay_observation_digest: Option<String>,
    normal_outcome: &'a str,
    execution: Execution,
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
}

// Re-observe the saved action. A shadow check never dispatches a write or changes the booking verdict.
pub(crate) fn advance(db: &Connection, sources: &Sources) -> Result<()> {
    let pending = db
        .query_row(
            "SELECT s.job,s.position,s.intent,e.state,e.proof
         FROM booking_shadow_reports s JOIN effect_results e USING (job,position)
         WHERE s.contract=?1 AND s.report IS NULL ORDER BY s.rowid LIMIT 1",
            [CONTRACT],
            |row| {
                Ok(Pending {
                    job: row.get(0)?,
                    position: row.get(1)?,
                    intent: row.get(2)?,
                    outcome: row.get(3)?,
                    observation: row.get(4)?,
                })
            },
        )
        .optional()?;
    let Some(pending) = pending else {
        return Ok(());
    };
    let input: Apply = serde_json::from_str(&pending.intent)?;
    let accepted: Option<Proof> = pending
        .observation
        .as_deref()
        .map(serde_json::from_str)
        .transpose()?;
    let accepted = accepted.as_ref();
    let replay = accepted.and_then(|_| sources.proof(&input).ok().flatten());
    let execution = match (accepted, replay.as_ref()) {
        (None, _) => Execution::NoConfirmedObservation,
        (Some(_), None) => Execution::ReplayUnavailable,
        (Some(accepted), Some(replay)) => check(&input, accepted, replay)?,
    };
    let report = Report {
        schema: 1,
        contract: CONTRACT,
        recorded_at_ms: now(),
        action_id: &input.id,
        intent_digest: value_digest(&input)?,
        accepted_observation_digest: accepted.map(value_digest).transpose()?,
        replay_observation_digest: replay.as_ref().map(value_digest).transpose()?,
        normal_outcome: &pending.outcome,
        execution,
    };
    db.execute(
        "UPDATE booking_shadow_reports SET report=?4 WHERE job=?1 AND position=?2 AND contract=?3 AND report IS NULL",
        params![pending.job, pending.position, CONTRACT, serde_json::to_string(&report)?],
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
    value_digest(&(&proof.target, &proof.revision, &proof.reference))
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
}
