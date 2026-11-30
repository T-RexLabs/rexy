use crate::{
    auth::OWNER,
    data::{self, Job},
    now,
    sources::{Event as Trigger, Signal},
    worker::{signals, READ},
    Result,
};
use harness_store::{Event, EventKind, Message, Store};
use rusqlite::{params, Connection, OptionalExtension as _, TransactionBehavior};
use serde::Serialize;

#[derive(Serialize)]
pub struct View {
    pub job: Job,
    findings_html: Option<String>,
    request: Option<String>,
    trigger: Option<Trigger>,
    trigger_at: Option<i64>,
    steps: Vec<Step>,
    messages: Vec<Note>,
}

#[derive(Serialize)]
struct Note {
    sequence: i64,
    text: String,
}

#[derive(Serialize)]
struct Step {
    sequence: i64,
    at: i64,
    kind: &'static str,
    sources: Vec<Signal>,
}

pub fn view(db: &Connection, store: &Store, job: &Job) -> Result<View> {
    let request = job.plan.as_ref().and_then(|plan| plan.request.clone());
    let (trigger, trigger_at) = if job.capability == "telemetry.triage" {
        let (input, created): (Option<String>, i64) = db.query_row(
            "SELECT input,created FROM jobs WHERE key=?1",
            [&job.key],
            |row| Ok((row.get(0)?, row.get(1)?)),
        )?;
        (
            input.map(|text| serde_json::from_str(&text)).transpose()?,
            Some(created),
        )
    } else {
        (None, None)
    };
    let (mut steps, mut messages) = timeline(store, &job.key)?;
    // The worker can change job status while we read the harness database.
    let mut current = data::job(db, &job.key)?.ok_or("Investigation is unavailable")?;
    if current.status != job.status || current.updated != job.updated {
        // A terminal status can include steps that arrived during the first read.
        (steps, messages) = timeline(store, &job.key)?;
        current = data::job(db, &job.key)?.ok_or("Investigation is unavailable")?;
    }
    let findings_html = (!current.detail.is_empty()
        && matches!(current.status.as_str(), "completed" | "needs_review"))
    .then(|| {
        let references: Vec<_> = current
            .sources
            .iter()
            .flat_map(|signal| signal.references.iter().map(String::as_str))
            .collect();
        crate::markdown::render_with_sources(&current.detail, &references)
    });
    Ok(View {
        job: current,
        findings_html,
        request,
        trigger,
        trigger_at,
        steps,
        messages,
    })
}

fn timeline(store: &Store, key: &str) -> Result<(Vec<Step>, Vec<Note>)> {
    let mut steps = Vec::new();
    let mut messages = Vec::new();
    if store.session_owner(key)?.as_deref() == Some(OWNER) {
        let cursor = store.event_cursor(key)?;
        for event in store.events_page(key, cursor.saturating_sub(96), 96)? {
            if event.kind == EventKind::Message
                && event.actor.as_deref() == Some(OWNER)
                && event
                    .message_id
                    .as_deref()
                    .is_some_and(|id| id.starts_with("followup-"))
            {
                let text = String::from_utf8(store.payload(&event.payload_digest)?)?;
                messages.push(Note {
                    sequence: event.sequence,
                    text,
                });
            }
            if let Some(step) = step(store, &event)? {
                steps.push(step);
            }
        }
    }
    Ok((steps, messages))
}

fn step(store: &Store, event: &Event) -> Result<Option<Step>> {
    let mut sources = Vec::new();
    let kind = match event.kind {
        EventKind::RunStarted => "run_started",
        EventKind::ModelInput => "model_requested",
        EventKind::ModelRetry => "model_retried",
        EventKind::ToolIntent | EventKind::ToolResult => {
            let Some(id) = &event.action_id else {
                return Ok(None);
            };
            if store
                .turn_action(id)?
                .is_none_or(|action| action.tool != READ)
            {
                return Ok(None);
            }
            if event.kind == EventKind::ToolIntent {
                "reading_sources"
            } else {
                sources = signals(&String::from_utf8_lossy(
                    &store.payload(&event.payload_digest)?,
                ));
                if sources.is_empty() {
                    "source_read_failed"
                } else {
                    "sources_checked"
                }
            }
        }
        EventKind::RunSuspended => "run_paused",
        EventKind::RunEnded => "run_ended",
        _ => return Ok(None),
    };
    Ok(Some(Step {
        sequence: event.sequence,
        at: event.at_ms,
        kind,
        sources,
    }))
}

pub struct FollowUp {
    id: String,
    text: String,
    pub after: Option<i64>,
}

pub fn active(db: &Connection, job: &str) -> Result<Option<FollowUp>> {
    Ok(db
        .query_row(
            "SELECT id,text,after_sequence FROM investigation_messages WHERE job=?1 AND active=1",
            [job],
            |row| {
                Ok(FollowUp {
                    id: row.get(0)?,
                    text: row.get(1)?,
                    after: row.get(2)?,
                })
            },
        )
        .optional()?)
}

pub fn submit(db: &mut Connection, job: &Job, id: &str, text: &str) -> Result<bool> {
    let tx = db.transaction_with_behavior(TransactionBehavior::Immediate)?;
    let saved: Option<String> = tx
        .query_row(
            "SELECT text FROM investigation_messages WHERE job=?1 AND id=?2",
            params![job.key, id],
            |row| row.get(0),
        )
        .optional()?;
    if let Some(saved) = saved {
        return Ok(saved == text);
    }
    if job
        .plan
        .as_ref()
        .is_none_or(|plan| plan.investigation.is_none())
        || !data::transition(&tx, &job.key, "completed", "confirmed")?
    {
        return Ok(false);
    }
    tx.execute(
        "INSERT INTO investigation_messages(job,id,text) VALUES (?1,?2,?3)",
        params![job.key, id, text],
    )?;
    tx.commit()?;
    Ok(true)
}

pub fn dispatch(db: &Connection, store: &mut Store, key: &str, entry: &FollowUp) -> Result<()> {
    if store.session_owner(key)?.as_deref() != Some(OWNER) {
        return Err("Investigation session is unavailable".into());
    }
    if entry.after.is_none() {
        let cursor = store.event_cursor(key)?;
        db.execute("UPDATE investigation_messages SET after_sequence=?3 WHERE job=?1 AND id=?2 AND after_sequence IS NULL",
            params![key,entry.id,cursor])?;
    }
    store.enqueue_owned(
        &Message {
            session: key,
            actor: OWNER,
            id: &format!("followup-{}", entry.id),
            payload: entry.text.as_bytes(),
        },
        now(),
    )?;
    store.activate(key, now())?;
    Ok(())
}

pub fn finish(db: &Connection, key: &str) -> Result<()> {
    db.execute(
        "UPDATE investigation_messages SET active=0 WHERE job=?1 AND active=1",
        [key],
    )?;
    Ok(())
}
