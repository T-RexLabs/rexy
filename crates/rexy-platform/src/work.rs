use crate::{
    auth::OWNER,
    data::{self, Job},
    now,
    sources::{Event as Trigger, Signal},
    worker::{captured_sources, signals, READ},
    workflows, Result,
};
use harness_runtime::model::{Content, Response};
use harness_store::{Event, EventKind, Message, Store};
use rusqlite::{params, Connection, OptionalExtension as _, TransactionBehavior};
use serde::{Deserialize, Serialize};
use std::collections::HashMap;

#[derive(Serialize)]
pub struct View {
    pub job: Job,
    findings_html: Option<String>,
    findings_sources: Vec<Signal>,
    can_follow_up: bool,
    request: Option<String>,
    trigger: Option<Trigger>,
    trigger_at: Option<i64>,
    steps: Vec<Step>,
    messages: Vec<Note>,
    workflow: Option<workflows::Workflow>,
    #[serde(skip_serializing_if = "Option::is_none")]
    brief: Option<crate::brief::Brief>,
}

#[derive(Serialize)]
struct Note {
    id: String,
    sequence: Option<i64>,
    after: Option<i64>,
    text: String,
    reply: Option<RenderedReply>,
}

#[derive(Deserialize, Serialize)]
struct Reply {
    status: String,
    text: String,
    sources: Vec<Signal>,
    #[serde(default)]
    output: Option<OutputKind>,
    #[serde(default)]
    at: Option<i64>,
}

#[derive(Serialize)]
struct RenderedReply {
    status: String,
    html: String,
    sources: Vec<Signal>,
    output: Option<OutputKind>,
    at: Option<i64>,
}

#[derive(Clone, Copy, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum OutputKind {
    Checklist,
    InvestigationRevision,
}

pub fn requested_output(text: &str) -> Option<OutputKind> {
    let words: Vec<_> = text
        .split(|ch: char| !ch.is_alphanumeric())
        .filter(|word| !word.is_empty())
        .map(str::to_lowercase)
        .collect();
    let has = |choices: &[&str]| words.iter().any(|word| choices.contains(&word.as_str()));
    if has(&["not", "never", "don", "without"]) {
        return None;
    }
    if words.first().is_some_and(|word| {
        ["how", "why", "what", "is", "does", "explain", "describe"].contains(&word.as_str())
    }) {
        return None;
    }
    if has(&["checklist"])
        && has(&[
            "make", "create", "draft", "write", "turn", "convert", "prepare",
        ])
    {
        return Some(OutputKind::Checklist);
    }
    if has(&["report", "investigation", "findings"]) && has(&["refresh", "update", "revise"]) {
        return Some(OutputKind::InvestigationRevision);
    }
    None
}

struct SavedMessage {
    id: String,
    text: String,
    after: Option<i64>,
    active: bool,
    reply: Option<String>,
}

#[derive(Serialize)]
struct Step {
    sequence: i64,
    at: i64,
    kind: &'static str,
    sources: Vec<Signal>,
}

pub fn view(db: &Connection, store: &Store, job: &Job) -> Result<View> {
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
    let (mut steps, mut sequences) = timeline(store, &job.key)?;
    // The worker can change job status while we read the harness database.
    let mut current = data::job(db, &job.key)?.ok_or("Investigation is unavailable")?;
    if current.status != job.status || current.updated != job.updated {
        // A terminal status can include steps that arrived during the first read.
        (steps, sequences) = timeline(store, &job.key)?;
        current = data::job(db, &job.key)?.ok_or("Investigation is unavailable")?;
    }
    let saved = saved_messages(db, &current.key)?;
    let request = original_request(db, store, &current)?;
    let can_follow_up = follow_up_allowed(&current.status, !saved.is_empty());
    let (findings_html, findings_sources) = findings(store, &current, &saved)?;
    let messages = render_messages(store, &current, &saved, &sequences)?;
    let workflow = if current.capability == workflows::PROPOSE {
        workflows::get(db, &current.key)?
    } else {
        None
    };
    let brief = if current.capability == crate::brief::PREPARE
        && (current.status == "completed" || !saved.is_empty())
    {
        crate::brief::saved(store, &current.key)?
    } else {
        None
    };
    Ok(View {
        job: current,
        findings_html,
        findings_sources,
        can_follow_up,
        request,
        trigger,
        trigger_at,
        steps,
        messages,
        workflow,
        brief,
    })
}

fn original_request(db: &Connection, store: &Store, job: &Job) -> Result<Option<String>> {
    if job.capability == crate::brief::PREPARE {
        return Ok(data::meeting_brief_request(db, &job.key)?.map(|request| request.text));
    }
    if !matches!(job.capability.as_str(), "chat.respond" | workflows::PROPOSE) {
        return Ok(job.plan.as_ref().and_then(|plan| plan.request.clone()));
    }
    let queued: Option<String> =
        db.query_row("SELECT input FROM jobs WHERE key=?1", [&job.key], |row| {
            row.get(0)
        })?;
    if let Some(queued) = queued {
        return Ok(Some(serde_json::from_str(&queued)?));
    }
    store
        .first_user_message(&job.key)?
        .map(String::from_utf8)
        .transpose()
        .map_err(Into::into)
}

fn timeline(store: &Store, key: &str) -> Result<(Vec<Step>, HashMap<String, i64>)> {
    let mut steps = Vec::new();
    let mut messages = HashMap::new();
    if store.session_owner(key)?.as_deref() == Some(OWNER) {
        let cursor = store.event_cursor(key)?;
        for event in store.events_page(key, cursor.saturating_sub(96), 96)? {
            if event.kind == EventKind::Message && event.actor.as_deref() == Some(OWNER) {
                if let Some(id) = event
                    .message_id
                    .as_deref()
                    .and_then(|id| id.strip_prefix("followup-"))
                {
                    messages.insert(id.to_owned(), event.sequence);
                }
            }
            if let Some(step) = step(store, &event)? {
                steps.push(step);
            }
        }
    }
    Ok((steps, messages))
}

fn saved_messages(db: &Connection, key: &str) -> Result<Vec<SavedMessage>> {
    let mut statement = db.prepare(
        "SELECT m.id,m.text,m.after_sequence,m.active,r.reply
        FROM investigation_messages m LEFT JOIN investigation_replies r USING(job,id)
        WHERE m.job=?1 ORDER BY m.rowid",
    )?;
    let rows = statement.query_map([key], |row| {
        Ok(SavedMessage {
            id: row.get(0)?,
            text: row.get(1)?,
            after: row.get(2)?,
            active: row.get(3)?,
            reply: row.get(4)?,
        })
    })?;
    Ok(rows.collect::<rusqlite::Result<_>>()?)
}

fn render(text: &str, sources: &[Signal]) -> String {
    let references: Vec<_> = sources
        .iter()
        .flat_map(|signal| signal.references.iter().map(String::as_str))
        .collect();
    crate::markdown::render_with_sources(text, &references)
}

fn findings(
    store: &Store,
    job: &Job,
    messages: &[SavedMessage],
) -> Result<(Option<String>, Vec<Signal>)> {
    if let Some(boundary) = messages.iter().find_map(|message| message.after) {
        // Older workers wrote follow-up replies over the original job detail.
        if let Some(report) = replay_reply(store, &job.key, 0, boundary)? {
            return Ok((Some(render(&report.text, &report.sources)), report.sources));
        }
        return Ok((None, Vec::new()));
    }
    let ready = !messages.is_empty() || matches!(job.status.as_str(), "completed" | "needs_review");
    let html = (ready && !job.detail.is_empty()).then(|| render(&job.detail, &job.sources));
    Ok((html, job.sources.clone()))
}

fn render_messages(
    store: &Store,
    job: &Job,
    saved: &[SavedMessage],
    sequences: &HashMap<String, i64>,
) -> Result<Vec<Note>> {
    let mut notes = Vec::new();
    for (index, message) in saved.iter().enumerate() {
        let reply = if let Some(json) = &message.reply {
            Some(serde_json::from_str::<Reply>(json)?)
        } else if message.active {
            None
        } else {
            let later = &saved[index + 1..];
            let last = later.is_empty();
            let replay = if let Some(after) = message.after {
                let until = later
                    .iter()
                    .find_map(|next| next.after)
                    .map_or_else(|| store.event_cursor(&job.key), Ok)?;
                replay_reply(store, &job.key, after, until)?
            } else {
                None
            };
            Some(replay.unwrap_or_else(|| {
                Reply {
                    status: if last && job.status == "stopped" {
                        "stopped"
                    } else {
                        "needs_review"
                    }
                    .to_owned(),
                    text: if last && job.status == "needs_review" {
                        job.detail.clone()
                    } else {
                        String::new()
                    },
                    sources: Vec::new(),
                    output: None,
                    at: None,
                }
            }))
        };
        notes.push(Note {
            sequence: sequences.get(&message.id).copied(),
            after: message.after,
            id: message.id.clone(),
            text: message.text.clone(),
            reply: reply.map(|reply| RenderedReply {
                status: reply.status,
                html: render(&reply.text, &reply.sources),
                sources: reply.sources,
                output: reply.output,
                at: reply.at,
            }),
        });
    }
    Ok(notes)
}

fn replay_reply(store: &Store, key: &str, after: i64, through: i64) -> Result<Option<Reply>> {
    let limit = u32::try_from(through.saturating_sub(after)).unwrap_or(u32::MAX);
    let events = store.events_page(key, after, limit)?;
    let events = &events[..events.partition_point(|event| event.sequence <= through)];
    let Some(event) = events
        .iter()
        .rev()
        .find(|event| matches!(event.kind, EventKind::ModelOutput | EventKind::RunSuspended))
    else {
        return Ok(None);
    };
    if event.kind == EventKind::RunSuspended {
        return Ok(None);
    }
    let response: Response = serde_json::from_slice(&store.payload(&event.payload_digest)?)?;
    let Content::Reply { text } = response.content else {
        return Ok(None);
    };
    Ok(Some(Reply {
        status: "completed".to_owned(),
        text,
        sources: captured_sources(store, events),
        output: None,
        at: Some(event.at_ms),
    }))
}

fn follow_up_allowed(status: &str, has_previous: bool) -> bool {
    status == "completed" || has_previous && matches!(status, "needs_review" | "stopped")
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

impl FollowUp {
    pub fn output(&self) -> Option<OutputKind> {
        requested_output(&self.text)
    }

    pub fn consumed_at(&self, events: &[Event]) -> Option<usize> {
        let id = format!("followup-{}", self.id);
        events.iter().position(|event| {
            event.kind == EventKind::Message
                && event.actor.as_deref() == Some(OWNER)
                && event.message_id.as_deref() == Some(&id)
        })
    }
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

pub fn submitted(db: &Connection, job: &str, id: &str) -> Result<Option<String>> {
    Ok(db
        .query_row(
            "SELECT text FROM investigation_messages WHERE job=?1 AND id=?2",
            params![job, id],
            |row| row.get(0),
        )
        .optional()?)
}

pub fn can_submit(db: &Connection, job: &Job) -> Result<bool> {
    let has_previous = db.query_row(
        "SELECT EXISTS(SELECT 1 FROM investigation_messages WHERE job=?1)",
        [&job.key],
        |row| row.get(0),
    )?;
    Ok(job.is_discussion() && follow_up_allowed(&job.status, has_previous))
}

pub fn submit(db: &mut Connection, job: &Job, id: &str, text: &str) -> Result<bool> {
    let tx = db.transaction_with_behavior(TransactionBehavior::Immediate)?;
    if let Some(saved) = submitted(&tx, &job.key, id)? {
        return Ok(saved == text);
    }
    let current = data::job(&tx, &job.key)?.ok_or("Missing investigation")?;
    if !can_submit(&tx, &current)?
        || !data::transition(&tx, &job.key, &current.status, "confirmed")?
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
    if store.worker_pause_requested(key)? {
        store.resume_worker(key, now())?;
    } else {
        store.activate(key, now())?;
    }
    Ok(())
}

pub fn finish(
    db: &Connection,
    job: &Job,
    status: &str,
    text: &str,
    sources: &[Signal],
) -> Result<bool> {
    let key = &job.key;
    let Some(entry) = active(db, key)? else {
        return Ok(false);
    };
    let output = if job.is_investigation() && status == "completed" && !text.trim().is_empty() {
        entry.output()
    } else {
        None
    };
    let reply = serde_json::json!({"status":status,"text":text,"sources":sources,"output":output,"at":now()});
    db.execute(
        "INSERT INTO investigation_replies(job,id,reply) VALUES (?1,?2,?3)",
        params![key, entry.id, reply.to_string()],
    )?;
    db.execute(
        "UPDATE investigation_messages SET active=0 WHERE job=?1 AND active=1",
        [key],
    )?;
    Ok(true)
}

pub fn stop(db: &Connection, job: &Job) -> Result<bool> {
    let follow_up = finish(db, job, "stopped", "", &[])?;
    data::transition(
        db,
        &job.key,
        &job.status,
        if follow_up { "completed" } else { "stopped" },
    )
}
