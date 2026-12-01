use crate::{
    digest, now,
    sources::{Effect, Event, Proof, Signal},
    Result,
};
use rusqlite::{params, Connection, OptionalExtension, Row};
use serde::{Deserialize, Serialize};
use std::{path::Path, time::Duration};

pub const VERSION: &str = "1";

#[derive(Clone, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct Policy {
    pub auto_rsvp: bool,
    pub auto_investigate: bool,
    pub notification: Notification,
}

#[derive(Clone, Copy, Deserialize, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Notification {
    StartPage,
    MockChannel,
}

#[derive(Clone, Deserialize, Serialize)]
pub struct Investigation {
    pub team: String,
    pub services: Vec<String>,
    pub environment: String,
}

#[derive(Clone, Deserialize, Serialize)]
pub struct Plan {
    pub decision: String,
    pub policy: String,
    pub effects: Vec<Effect>,
    pub investigation: Option<Investigation>,
    pub sources: Vec<Signal>,
    pub detail: String,
    #[serde(default)]
    pub prediction: Option<crate::decision::Prediction>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub request: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub booking: Option<crate::calendar::BookingReceipt>,
}

impl Plan {
    pub fn new(decision: &str, policy: &Policy, detail: &str) -> Result<Self> {
        Ok(Self {
            decision: decision.to_owned(),
            policy: digest(&serde_json::to_vec(policy)?),
            effects: Vec::new(),
            investigation: None,
            sources: Vec::new(),
            detail: detail.to_owned(),
            prediction: None,
            request: None,
            booking: None,
        })
    }
}

#[derive(Serialize)]
pub struct Job {
    pub key: String,
    pub capability: String,
    pub version: String,
    pub title: String,
    pub status: String,
    pub detail: String,
    pub proofs: Vec<Proof>,
    pub sources: Vec<Signal>,
    pub updated: i64,
    pub plan: Option<Plan>,
}

impl Job {
    pub fn is_investigation(&self) -> bool {
        self.plan
            .as_ref()
            .is_some_and(|plan| plan.investigation.is_some())
            && self.status != "linked"
    }

    pub fn is_discussion(&self) -> bool {
        matches!(
            self.capability.as_str(),
            "chat.respond" | crate::workflows::PROPOSE | crate::brief::PREPARE
        ) || self.is_investigation()
    }
}

pub fn open(path: &Path) -> Result<Connection> {
    let db = Connection::open(path)?;
    db.busy_timeout(Duration::from_secs(2))?;
    db.pragma_update(None, "foreign_keys", true)?;
    Ok(db)
}

pub fn initialize(path: &Path) -> Result<Connection> {
    let db = open(path)?;
    db.execute_batch(include_str!("schema.sql"))?;
    Ok(db)
}

pub fn policy(db: &Connection) -> Result<Policy> {
    let (auto_rsvp, auto_investigate, notification) = db.query_row(
        "SELECT auto_rsvp,auto_investigate,notification FROM settings",
        [],
        |row| Ok((row.get(0)?, row.get(1)?, row.get::<_, String>(2)?)),
    )?;
    Ok(Policy {
        auto_rsvp,
        auto_investigate,
        notification: if notification == "mock_channel" {
            Notification::MockChannel
        } else {
            Notification::StartPage
        },
    })
}

pub fn set_policy(db: &Connection, policy: &Policy) -> Result<()> {
    let channel = match policy.notification {
        Notification::StartPage => "start_page",
        Notification::MockChannel => "mock_channel",
    };
    db.execute(
        "UPDATE settings SET auto_rsvp=?1,auto_investigate=?2,notification=?3",
        params![policy.auto_rsvp, policy.auto_investigate, channel],
    )?;
    Ok(())
}

const COLUMNS: &str = "key,capability,version,title,status,detail,proofs,updated,plan,sources";

fn read_job(row: &Row<'_>) -> rusqlite::Result<Job> {
    Ok(Job {
        key: row.get(0)?,
        capability: row.get(1)?,
        version: row.get(2)?,
        title: row.get(3)?,
        status: row.get(4)?,
        detail: row.get(5)?,
        proofs: parse(6, &row.get::<_, String>(6)?)?,
        updated: row.get(7)?,
        sources: parse(9, &row.get::<_, String>(9)?)?,
        plan: row
            .get::<_, Option<String>>(8)?
            .map(|text| parse(8, &text))
            .transpose()?,
    })
}

fn parse<T: serde::de::DeserializeOwned>(index: usize, text: &str) -> rusqlite::Result<T> {
    serde_json::from_str(text).map_err(|error| {
        rusqlite::Error::FromSqlConversionFailure(
            index,
            rusqlite::types::Type::Text,
            Box::new(error),
        )
    })
}

pub fn job(db: &Connection, key: &str) -> Result<Option<Job>> {
    Ok(db
        .query_row(
            &format!("SELECT {COLUMNS} FROM jobs WHERE key=?1"),
            [key],
            read_job,
        )
        .optional()?)
}

pub fn jobs(db: &Connection) -> Result<Vec<Job>> {
    let mut statement = db.prepare(&format!(
        "SELECT {COLUMNS} FROM jobs ORDER BY updated DESC, rowid DESC LIMIT 80"
    ))?;
    let entries = statement
        .query_map([], read_job)?
        .collect::<rusqlite::Result<_>>()?;
    Ok(entries)
}

#[derive(Debug, thiserror::Error)]
#[error("This request ID already identifies a different input")]
pub struct Collision;

#[derive(Clone, Copy)]
pub enum Input<'a> {
    Event(&'a Event),
    Plan(&'a Plan),
    Chat(&'a str),
    MeetingBrief(&'a crate::brief::Request),
}

pub fn enqueue(
    db: &Connection,
    key: &str,
    capability: &str,
    title: &str,
    input: Input<'_>,
) -> Result<Job> {
    let (event, plan, status) = match input {
        Input::Event(event) => (Some(serde_json::to_string(event)?), None, "received"),
        Input::Plan(plan) => (
            None,
            Some(serde_json::to_string(plan)?),
            if plan.decision == "confirmed" {
                "confirmed"
            } else {
                "queued"
            },
        ),
        Input::Chat(text) => (Some(serde_json::to_string(text)?), None, "queued"),
        Input::MeetingBrief(request) => (Some(serde_json::to_string(request)?), None, "queued"),
    };
    let fingerprint = match input {
        Input::Plan(plan) => digest(&serde_json::to_vec(&(
            capability,
            &plan.effects,
            &plan.investigation,
        ))?),
        _ => digest(&serde_json::to_vec(&(capability, &event))?),
    };
    db.execute("INSERT INTO jobs(key,fingerprint,capability,version,title,input,plan,status,created,updated)
        VALUES (?1,?2,?3,?4,?5,?6,?7,?8,?9,?9) ON CONFLICT(key) DO NOTHING",
        params![key,fingerprint,capability,VERSION,title,event,plan,status,now()])?;
    let old: String = db.query_row("SELECT fingerprint FROM jobs WHERE key=?1", [key], |row| {
        row.get(0)
    })?;
    if old != fingerprint {
        return Err(Collision.into());
    }
    job(db, key)?.ok_or_else(|| "Missing saved job".into())
}

pub fn next(db: &Connection) -> Result<Option<(Job, Option<String>)>> {
    let Some(key): Option<String> = db.query_row(
        "SELECT key FROM jobs WHERE status IN ('received','queued','confirmed','starting') ORDER BY created,rowid LIMIT 1",
        [], |row| row.get(0)).optional()? else { return Ok(None) };
    let input = db.query_row("SELECT input FROM jobs WHERE key=?1", [&key], |row| {
        row.get(0)
    })?;
    Ok(job(db, &key)?.map(|job| (job, input)))
}

pub fn meeting_brief_request(db: &Connection, key: &str) -> Result<Option<crate::brief::Request>> {
    let input: Option<String> = db
        .query_row(
            "SELECT input FROM jobs WHERE key=?1 AND capability=?2",
            params![key, crate::brief::PREPARE],
            |row| row.get::<_, Option<String>>(0),
        )
        .optional()?
        .flatten();
    input
        .map(|text| serde_json::from_str(&text).map_err(Into::into))
        .transpose()
}

pub fn save_plan(db: &Connection, key: &str, plan: &Plan, status: &str) -> Result<()> {
    db.execute(
        "UPDATE jobs SET plan=?2,status=?3,detail=?4,updated=?5 WHERE key=?1 AND status='received'",
        params![
            key,
            serde_json::to_string(plan)?,
            status,
            plan.detail,
            now()
        ],
    )?;
    Ok(())
}

pub fn update(
    db: &Connection,
    key: &str,
    status: &str,
    detail: &str,
    proofs: &[Proof],
) -> Result<()> {
    db.execute("UPDATE jobs SET status=?2,detail=?3,proofs=?4,updated=?5,
        input=CASE WHEN capability='chat.respond' AND ?2 IN ('completed','stopped','needs_review') THEN NULL ELSE input END
        WHERE key=?1 AND status NOT IN ('stopping','stopped')",
        params![key,status,detail,serde_json::to_string(proofs)?,now()])?;
    Ok(())
}

pub fn transition(db: &Connection, key: &str, from: &str, to: &str) -> Result<bool> {
    Ok(db.execute(
        "UPDATE jobs SET status=?3,updated=?4 WHERE key=?1 AND status=?2",
        params![key, from, to, now()],
    )? == 1)
}

pub fn investigation_jobs(db: &Connection) -> Result<Vec<Job>> {
    let mut statement = db.prepare(&format!(
        "SELECT {COLUMNS} FROM jobs WHERE status IN ('running','stopping')"
    ))?;
    let entries = statement
        .query_map([], read_job)?
        .collect::<rusqlite::Result<_>>()?;
    Ok(entries)
}

pub fn save_sources(db: &Connection, key: &str, sources: &[Signal]) -> Result<()> {
    db.execute(
        "UPDATE jobs SET sources=?2 WHERE key=?1 AND status='running'",
        params![key, serde_json::to_string(sources)?],
    )?;
    Ok(())
}
