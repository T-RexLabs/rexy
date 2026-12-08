use crate::{
    auth,
    checks::{self, CheckSource},
    connections::{self, Repository},
    data::{self, Job},
    now, random, Result,
};
use rusqlite::{params, Connection, OptionalExtension as _, TransactionBehavior};
use serde::{Deserialize, Serialize};
use std::{collections::BTreeMap, path::Path};

mod delivery;
mod graph;
mod intent;
pub use delivery::{approve, webhook, Accepted as WebhookAccepted, Event as WorkflowEvent};
pub use graph::{offline_proposal, Action, Definition, Invalid, Trigger};
pub use intent::asks_for_draft;

pub const PROPOSE: &str = "workflow.propose";

pub struct Authority {
    members: Connection,
    workspace: &'static str,
}

impl Authority {
    pub fn open(path: &Path, workspace: &'static str) -> Result<Self> {
        Ok(Self {
            members: data::open(path)?,
            workspace,
        })
    }

    fn current(&self) -> Result<bool> {
        auth::workspace_member(&self.members, self.workspace, auth::OWNER)
    }

    fn with_shared_authority<T>(&self, action: impl FnOnce() -> Result<T>) -> Result<T> {
        if self.workspace != auth::SHARED_WORKSPACE {
            return Err(connections::AccessDenied.into());
        }
        let tx =
            rusqlite::Transaction::new_unchecked(&self.members, TransactionBehavior::Immediate)?;
        if !auth::workspace_member(&tx, self.workspace, auth::OWNER)? {
            return Err(connections::AccessDenied.into());
        }
        let result = action()?;
        tx.commit()?;
        Ok(result)
    }
}

#[derive(Debug, thiserror::Error)]
#[error("Workflow revision has changed")]
pub struct Conflict;

#[derive(Debug, thiserror::Error)]
#[error("Workflow or run is unavailable")]
pub struct Missing;

#[derive(Serialize)]
pub struct Workflow {
    pub id: String,
    pub definition: Definition,
    pub draft_revision: u32,
    pub published_revision: Option<u32>,
    pub published_trigger: Option<Trigger>,
}

#[derive(Clone, Copy, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum RunMode {
    Test,
    Published,
}

impl RunMode {
    fn key(self) -> &'static str {
        match self {
            Self::Test => "test",
            Self::Published => "published",
        }
    }
}

#[derive(Serialize)]
pub struct Run {
    id: String,
    workflow: String,
    revision: u32,
    mode: String,
    status: String,
    detail: String,
    created: i64,
    definition: Definition,
    steps: Vec<Trace>,
    waiting_step: Option<String>,
}

#[derive(Serialize)]
pub struct RunReceipt {
    id: String,
    revision: u32,
    mode: String,
    status: String,
    created: i64,
}

#[derive(Deserialize, Serialize)]
struct Trace {
    id: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    result: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    branch: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    heading: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    detail: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    proof: Option<String>,
}

pub fn initialize(db: &Connection) -> Result<()> {
    db.execute_batch(include_str!("workflows/schema.sql"))?;
    Ok(())
}

pub(crate) fn proposal_policy() -> Result<String> {
    graph::proposal_policy()
}

fn saved_proposal_input(db: &Connection, job: &str) -> rusqlite::Result<Option<String>> {
    db.query_row(
        "SELECT prompt FROM workflow_proposal_inputs WHERE job=?1",
        [job],
        |row| row.get(0),
    )
    .optional()
}

pub fn proposal_input(db: &Connection, job: &str, request: &str) -> Result<String> {
    if let Some(prompt) = saved_proposal_input(db, job)? {
        return Ok(prompt);
    }
    let mut repositories: Vec<_> = connections::view(db)?
        .resources
        .into_iter()
        .filter(|item| item.active)
        .map(|item| item.repository)
        .collect();
    repositories.dedup();
    let prompt = graph::proposal_prompt(request, repositories)?;
    db.execute(
        "INSERT OR IGNORE INTO workflow_proposal_inputs VALUES (?1,?2)",
        params![job, prompt],
    )?;
    saved_proposal_input(db, job)?.ok_or_else(|| "Workflow proposal input is unavailable".into())
}

pub fn proposal(db: &mut Connection, job: &Job, response: &str) -> Result<()> {
    let trimmed = response.trim();
    let json = trimmed
        .strip_prefix("```json")
        .and_then(|value| value.strip_suffix("```"))
        .unwrap_or(trimmed);
    let mut definition = serde_json::from_str::<Definition>(json)
        .map_err(|_| Invalid("Rexy could not produce a valid workflow graph."))?;
    definition.validate(false)?;
    let prompt = saved_proposal_input(db, &job.key)?
        .ok_or(Invalid("The saved workflow request is unavailable."))?;
    let input = graph::ProposalInput::parse(&prompt)
        .ok_or(Invalid("The saved workflow request is invalid."))?;

    let tx = db.transaction_with_behavior(TransactionBehavior::Immediate)?;
    for step in &mut definition.steps {
        if let Action::ReadFailedChecks { repository, .. } = &mut step.action {
            if let Some(name) = repository {
                let proposed = Repository::parse(name)?;
                *repository = if input.allows(&proposed)
                    && connections::read_grant(&tx, &proposed)?.is_some()
                {
                    Some(proposed.name().to_owned())
                } else {
                    None
                };
            }
        }
    }
    if !data::transition(&tx, &job.key, "running", "completed")? {
        return Ok(());
    }
    tx.execute(
        "INSERT OR IGNORE INTO workflows(id,draft,draft_revision,updated) VALUES (?1,?2,1,?3)",
        params![job.key, serde_json::to_string(&definition)?, now()],
    )?;
    data::update(&tx, &job.key, "completed", "Workflow draft created.", &[])?;
    tx.commit()?;
    Ok(())
}

pub fn get(db: &Connection, id: &str) -> Result<Option<Workflow>> {
    let row = db
        .query_row(
            "SELECT w.draft,w.draft_revision,w.published_revision,v.definition
             FROM workflows w LEFT JOIN workflow_versions v ON v.workflow=w.id AND v.revision=w.published_revision
             WHERE w.id=?1",
            [id],
            |row| Ok((row.get::<_,String>(0)?, row.get(1)?, row.get(2)?, row.get::<_,Option<String>>(3)?)),
        )
        .optional()?;
    row.map(|(json, draft_revision, published_revision, published)| {
        let published = published
            .as_deref()
            .map(serde_json::from_str::<Definition>)
            .transpose()?;
        Ok(Workflow {
            id: id.to_owned(),
            definition: serde_json::from_str(&json)?,
            draft_revision,
            published_revision,
            published_trigger: published.map(|definition| definition.trigger),
        })
    })
    .transpose()
}

pub fn list(db: &Connection) -> Result<Vec<Workflow>> {
    let mut query =
        db.prepare("SELECT id FROM workflows ORDER BY updated DESC,rowid DESC LIMIT 80")?;
    let keys = query
        .query_map([], |row| row.get::<_, String>(0))?
        .collect::<rusqlite::Result<Vec<_>>>()?;
    let mut definitions = Vec::new();
    for key in keys {
        if let Some(item) = get(db, &key)? {
            definitions.push(item);
        }
    }
    Ok(definitions)
}

pub fn title(db: &Connection, id: &str) -> Result<Option<String>> {
    Ok(get(db, id)?.map(|workflow| workflow.definition.title))
}

pub fn edit(
    db: &mut Connection,
    id: &str,
    revision: u32,
    definition: &Definition,
) -> Result<Workflow> {
    definition.validate(false)?;
    let tx = db.transaction_with_behavior(TransactionBehavior::Immediate)?;
    let changed = tx.execute(
        "UPDATE workflows SET draft=?3,draft_revision=draft_revision+1,updated=?4
         WHERE id=?1 AND draft_revision=?2",
        params![id, revision, serde_json::to_string(definition)?, now()],
    )?;
    if changed == 0 {
        return Err(Conflict.into());
    }
    let updated = get(&tx, id)?.ok_or(Conflict)?;
    tx.commit()?;
    Ok(updated)
}

pub fn publish(
    db: &mut Connection,
    id: &str,
    revision: u32,
    workspace: &str,
    source: &dyn CheckSource,
    caller_allowed: impl FnOnce() -> Result<bool>,
) -> Result<Workflow> {
    let draft = get(db, id)?
        .filter(|item| item.draft_revision == revision)
        .ok_or(Conflict)?;
    let grants = validate_bindings(db, &draft.definition)?;
    let notification =
        delivery::notification_binding(db, workspace, &draft.definition, RunMode::Published)?;
    verify_upstream(db, &grants, source)?;
    if !caller_allowed()? {
        return Err(connections::AccessDenied.into());
    }
    let tx = db.transaction_with_behavior(TransactionBehavior::Immediate)?;
    let current = get(&tx, id)?
        .filter(|item| item.draft_revision == revision)
        .ok_or(Conflict)?;
    if validate_bindings(&tx, &current.definition)? != grants
        || delivery::notification_binding(&tx, workspace, &current.definition, RunMode::Published)?
            != notification
    {
        return Err(connections::AccessDenied.into());
    }
    tx.execute(
        "INSERT OR IGNORE INTO workflow_versions VALUES (?1,?2,?3)",
        params![id, revision, serde_json::to_string(&current.definition)?],
    )?;
    tx.execute(
        "UPDATE workflows SET published_revision=?2,updated=?3 WHERE id=?1",
        params![id, revision, now()],
    )?;
    let published = get(&tx, id)?.ok_or(Conflict)?;
    tx.commit()?;
    Ok(published)
}

fn validate_bindings(db: &Connection, definition: &Definition) -> Result<BTreeMap<String, u32>> {
    definition.validate(true)?;
    let mut bindings = BTreeMap::new();
    for step in &definition.steps {
        if let Action::ReadFailedChecks {
            repository: Some(repository),
            ..
        } = &step.action
        {
            let repository = Repository::parse(repository)?;
            let grant = connections::authorize_read(db, &repository)?;
            bindings.insert(repository.name().to_owned(), grant.revision);
        }
    }
    Ok(bindings)
}

pub fn begin(
    db: &mut Connection,
    id: &str,
    workspace: &str,
    mode: RunMode,
    expected: u32,
) -> Result<Run> {
    let tx = db.transaction_with_behavior(TransactionBehavior::Immediate)?;
    let run = enqueue_run(&tx, id, workspace, mode, Some(expected), Trigger::Manual)?;
    let queued = recorded(&tx, &run)?.ok_or(Missing)?;
    tx.commit()?;
    Ok(queued)
}

fn enqueue_run(
    db: &Connection,
    id: &str,
    workspace: &str,
    mode: RunMode,
    expected: Option<u32>,
    trigger: Trigger,
) -> Result<String> {
    let workflow = get(db, id)?.ok_or(Missing)?;
    let revision = select_revision(mode, workflow.draft_revision, workflow.published_revision)
        .ok_or(Invalid("Publish the workflow before running it."))?;
    if expected.is_some_and(|expected| revision != expected) {
        return Err(Conflict.into());
    }
    let definition = match mode {
        RunMode::Test => workflow.definition,
        RunMode::Published => {
            let json: String = db.query_row(
                "SELECT definition FROM workflow_versions WHERE workflow=?1 AND revision=?2",
                params![id, revision],
                |row| row.get(0),
            )?;
            serde_json::from_str(&json)?
        }
    };
    if mode == RunMode::Published && definition.trigger != trigger {
        return Err(Invalid("Use the trigger defined in the published workflow.").into());
    }
    let grants = validate_bindings(db, &definition)?;
    let notification = delivery::notification_binding(db, workspace, &definition, mode)?;
    let run = random()?;
    let first = definition
        .steps
        .first()
        .ok_or(Invalid("Workflow entry is missing."))?;
    db.execute(
        "INSERT INTO workflow_runs(id,workflow,revision,mode,definition,status,next,created)
         VALUES (?1,?2,?3,?4,?5,'queued',?6,?7)",
        params![
            run,
            id,
            revision,
            mode.key(),
            serde_json::to_string(&definition)?,
            first.id,
            now()
        ],
    )?;
    for (repository, revision) in grants {
        db.execute(
            "INSERT INTO workflow_run_grants VALUES (?1,?2,?3)",
            params![run, repository, revision],
        )?;
    }
    if let Some(revision) = notification {
        db.execute(
            "INSERT INTO workflow_notification_grants VALUES (?1,?2)",
            params![run, revision],
        )?;
    }
    Ok(run)
}

fn select_revision(mode: RunMode, draft: u32, published: Option<u32>) -> Option<u32> {
    match mode {
        RunMode::Test => Some(draft),
        RunMode::Published => published,
    }
}

pub fn recent_runs(db: &Connection, workflow: &str) -> Result<Vec<RunReceipt>> {
    let mut query = db.prepare(
        "WITH recent AS (SELECT id FROM workflow_runs WHERE workflow=?1 ORDER BY created DESC,rowid DESC LIMIT 20)
         SELECT r.id,r.revision,r.mode,
            CASE WHEN r.status='running' AND a.step IS NOT NULL THEN 'waiting' ELSE r.status END,
            r.created FROM workflow_runs r LEFT JOIN workflow_approvals a ON a.run=r.id AND a.approved IS NULL
         WHERE r.workflow=?1 AND (r.id IN recent OR (r.status='running' AND a.step IS NOT NULL))
         ORDER BY (r.status='running' AND a.step IS NOT NULL) DESC,r.created DESC,r.rowid DESC",
    )?;
    let rows = query.query_map([workflow], |row| {
        Ok(RunReceipt {
            id: row.get(0)?,
            revision: row.get(1)?,
            mode: row.get(2)?,
            status: row.get(3)?,
            created: row.get(4)?,
        })
    })?;
    Ok(rows.collect::<rusqlite::Result<Vec<_>>>()?)
}

pub fn inspect(db: &Connection, id: &str, source: &dyn CheckSource) -> Result<Option<Run>> {
    let Some(mut run) = recorded(db, id)? else {
        return Ok(None);
    };
    let mut visible = grants_current(db, id)?;
    if visible && !run.steps.is_empty() {
        let pinned = pinned_grants(db, id)?;
        visible = verify_upstream(db, &pinned, source).is_ok() && grants_current(db, id)?;
    }
    if !visible {
        run.steps.clear();
        if !run.detail.is_empty() {
            run.detail.push(' ');
        }
        if run.waiting_step.is_some() {
            run.detail.push_str(
                "Rexy needs to verify the current connections before you can approve this run.",
            );
        } else {
            run.detail
                .push_str("Run results are unavailable under the current grants.");
        }
    }
    Ok(Some(run))
}

fn recorded(db: &Connection, id: &str) -> Result<Option<Run>> {
    let row = db
        .query_row(
            "SELECT r.workflow,r.revision,r.mode,r.status,r.detail,r.definition,r.created,a.step
             FROM workflow_runs r LEFT JOIN workflow_approvals a ON a.run=r.id AND a.approved IS NULL WHERE r.id=?1",
            [id],
            |row| {
                Ok((
                    row.get(0)?,
                    row.get(1)?,
                    row.get(2)?,
                    row.get(3)?,
                    row.get(4)?,
                    row.get::<_, String>(5)?,
                    row.get(6)?,
                    row.get::<_, Option<String>>(7)?,
                ))
            },
        )
        .optional()?;
    let Some((workflow, revision, mode, mut status, detail, definition, created, waiting)) = row
    else {
        return Ok(None);
    };
    let mut query = db.prepare("SELECT result FROM workflow_steps WHERE run=?1 ORDER BY rowid")?;
    let rows = query.query_map([id], |row| row.get::<_, String>(0))?;
    let mut steps = Vec::new();
    for row in rows {
        steps.push(serde_json::from_str(&row?)?);
    }
    let waiting_step = waiting.filter(|_| status == "running");
    if waiting_step.is_some() {
        "waiting".clone_into(&mut status);
    }
    Ok(Some(Run {
        id: id.to_owned(),
        workflow,
        revision,
        mode,
        status,
        detail,
        created,
        definition: serde_json::from_str(&definition)?,
        steps,
        waiting_step,
    }))
}

fn grants_current(db: &Connection, id: &str) -> Result<bool> {
    let checks_allowed = db.query_row(
        "SELECT NOT EXISTS(SELECT 1 FROM workflow_run_grants pin
         LEFT JOIN connection_grants grant
           ON grant.operation=?2 AND grant.resource=pin.repository
           AND grant.active=1 AND grant.allowed=1 AND grant.revision=pin.revision
         WHERE pin.run=?1 AND grant.resource IS NULL)",
        params![id, connections::READ_FAILED_CHECKS],
        |row| row.get(0),
    )?;
    Ok(checks_allowed && delivery::notification_current(db, id)?)
}

fn pinned_grants(db: &Connection, id: &str) -> Result<BTreeMap<String, u32>> {
    let mut query =
        db.prepare("SELECT repository,revision FROM workflow_run_grants WHERE run=?1")?;
    let rows = query.query_map([id], |row| Ok((row.get(0)?, row.get(1)?)))?;
    Ok(rows
        .collect::<rusqlite::Result<Vec<_>>>()?
        .into_iter()
        .collect())
}

fn verify_upstream(
    db: &Connection,
    pinned: &BTreeMap<String, u32>,
    source: &dyn CheckSource,
) -> Result<()> {
    for (repository, revision) in pinned {
        let grant =
            connections::grant_for(db, &Repository::parse(repository)?, None, Some(*revision))?
                .ok_or(connections::AccessDenied)?;
        source.authorize(&grant)?;
    }
    Ok(())
}

pub fn advance(
    db: &mut Connection,
    source: &dyn CheckSource,
    sources: &crate::sources::Sources,
    authority: &Authority,
) -> Result<()> {
    let member = authority.current()?;
    delivery::expire_revoked_approvals(db, member)?;
    let row: Option<(String, String)> = db
        .query_row(
            "SELECT id,next FROM workflow_runs r WHERE status IN ('queued','running')
         AND NOT EXISTS(SELECT 1 FROM workflow_approvals a WHERE a.run=r.id AND a.approved IS NULL)
         ORDER BY created,rowid LIMIT 1",
            [],
            |row| Ok((row.get(0)?, row.get(1)?)),
        )
        .optional()?;
    let Some((id, next)) = row else { return Ok(()) };
    let run = recorded(db, &id)?.ok_or("Workflow run is unavailable")?;
    let step = run
        .definition
        .steps
        .iter()
        .find(|step| step.id == next)
        .ok_or(Invalid("The next workflow step is unavailable."))?;
    let inputs: BTreeMap<_, _> = run
        .steps
        .iter()
        .filter_map(|step| step.result.as_deref().map(|id| (step.id.as_str(), id)))
        .collect();
    let mut outcome = if member && grants_current(db, &id)? {
        let pinned = pinned_grants(db, &id)?;
        evaluate(
            db,
            &Evaluation {
                source,
                sources,
                authority,
                run: &run,
                inputs,
                pinned,
            },
            step,
        )
    } else {
        Err(connections::AccessDenied.into())
    };
    if outcome.is_ok() && !authority.current()? {
        outcome = Err(connections::AccessDenied.into());
    }
    let notification = match (&step.action, &outcome) {
        (Action::NotifySharedChannel { .. }, Err(_)) => {
            delivery::observe_prior_intent(db, sources, &id, &step.id)?
        }
        (Action::NotifySharedChannel { .. }, Ok((trace, _))) if trace.proof.is_some() => {
            delivery::PriorIntent::Confirmed
        }
        _ => delivery::PriorIntent::Absent,
    };
    let tx = db.transaction_with_behavior(TransactionBehavior::Immediate)?;
    let authorized = grants_current(&tx, &id)?;
    match outcome.and_then(|result| {
        if authorized {
            Ok(result)
        } else {
            Err(connections::AccessDenied.into())
        }
    }) {
        Ok((trace, next)) => persist_step(&tx, &run, step, &trace, next.as_deref())?,
        Err(error) => {
            eprintln!("Workflow run {id}, step {}: {error}", step.id);
            let confirmed = notification == delivery::PriorIntent::Confirmed
                || delivery::has_confirmed_delivery(&tx, &id)?;
            tx.execute(
                "UPDATE workflow_runs SET status='needs_review',detail=?2 WHERE id=?1",
                params![id, if notification == delivery::PriorIntent::Unconfirmed {
                    "The destination might already have received the notification. Check it before starting a new run."
                } else if confirmed {
                    "The destination confirmed the notification. This run needs review."
                } else if error.is::<connections::AccessDenied>() {
                    delivery::GRANT_CHANGED
                } else if matches!(step.action, Action::NotifySharedChannel { .. }) {
                    "Rexy could not confirm the notification. Check the destination before starting a new run."
                } else {
                    "Check the workflow connections and try a new run."
                }],
            )?;
        }
    }
    tx.commit()?;
    Ok(())
}

fn persist_step(
    db: &Connection,
    run: &Run,
    step: &graph::Step,
    trace: &Trace,
    next: Option<&str>,
) -> Result<()> {
    db.execute(
        "INSERT INTO workflow_steps(run,step,result,created) VALUES (?1,?2,?3,?4)",
        params![run.id, step.id, serde_json::to_string(trace)?, now()],
    )?;
    if matches!(step.action, Action::WaitForApproval) && run.mode == RunMode::Published.key() {
        db.execute(
            "INSERT INTO workflow_approvals(run,step,requested) VALUES (?1,?2,?3)",
            params![run.id, step.id, now()],
        )?;
    }
    let status = if next.is_some() {
        "running"
    } else {
        "completed"
    };
    db.execute(
        "UPDATE workflow_runs SET status=?2,next=?3 WHERE id=?1",
        params![run.id, status, next],
    )?;
    Ok(())
}

struct Evaluation<'a> {
    source: &'a dyn CheckSource,
    sources: &'a crate::sources::Sources,
    authority: &'a Authority,
    run: &'a Run,
    inputs: BTreeMap<&'a str, &'a str>,
    pinned: BTreeMap<String, u32>,
}

fn evaluate(
    db: &mut Connection,
    context: &Evaluation<'_>,
    step: &graph::Step,
) -> Result<(Trace, Option<String>)> {
    let mut trace = Trace {
        id: step.id.clone(),
        result: None,
        branch: None,
        heading: None,
        detail: None,
        proof: None,
    };
    let mut next = step.next.clone();
    match &step.action {
        Action::ReadFailedChecks { repository, branch } => {
            let repository = repository.as_ref().ok_or(Invalid("Choose a repository."))?;
            let identity = Repository::parse(repository)?;
            let revision = *context
                .pinned
                .get(identity.name())
                .ok_or(connections::AccessDenied)?;
            let checked = checks::read_pinned(
                db,
                checks::Request {
                    repository: repository.clone(),
                    branch: branch.clone(),
                    connection: None,
                },
                context.source,
                Some(revision),
            )?;
            trace.result = Some(checked.id().to_owned());
        }
        Action::WhenChecksFail {
            from,
            on_failure,
            on_clear,
        } => {
            let id = context
                .inputs
                .get(from.as_str())
                .ok_or(Invalid("The condition needs a saved check result."))?;
            let checked =
                checks::saved(db, id, context.source)?.ok_or(connections::AccessDenied)?;
            let target = if checked.has_failures() {
                on_failure
            } else {
                on_clear
            };
            trace.branch = Some(target.clone());
            next = Some(target.clone());
        }
        Action::PublishSummary { from, heading } => {
            let id = context
                .inputs
                .get(from.as_str())
                .ok_or(Invalid("The summary needs a saved check result."))?;
            checks::saved(db, id, context.source)?.ok_or(connections::AccessDenied)?;
            trace.result = Some((*id).to_owned());
            trace.heading = Some(heading.clone());
        }
        Action::WaitForApproval => {
            if context.run.mode == RunMode::Test.key() {
                trace.detail = Some("Approval simulated for the draft test.".to_owned());
            }
        }
        Action::NotifySharedChannel { from } => {
            let id = context
                .inputs
                .get(from.as_str())
                .ok_or(Invalid("The notification needs a saved check result."))?;
            let checked =
                checks::saved(db, id, context.source)?.ok_or(connections::AccessDenied)?;
            if context.run.mode == RunMode::Test.key() {
                trace.detail = Some("Notification simulated. Nothing was sent.".to_owned());
            } else {
                let proof = delivery::notify(
                    db,
                    context.sources,
                    context.authority,
                    &context.run.id,
                    &step.id,
                    checked.summary(),
                    |db| verify_upstream(db, &context.pinned, context.source),
                )?;
                trace.detail = Some(proof.description);
                trace.proof = Some(proof.reference);
            }
        }
    }
    Ok((trace, next))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn fixture() -> Result<(Connection, Job)> {
        let db = Connection::open_in_memory()?;
        db.execute_batch(include_str!("schema.sql"))?;
        initialize(&db)?;
        connections::initialize(&db, crate::auth::PERSONAL_WORKSPACE)?;
        let job = data::enqueue(
            &db,
            "proposal",
            PROPOSE,
            "Workflow draft",
            data::Input::Chat("Draft failed checks workflow"),
        )?;
        Ok((db, job))
    }

    #[test]
    fn dispatch_retry_uses_the_saved_proposal_input_after_grant_change() -> Result<()> {
        let (db, job) = fixture()?;
        let prompt = proposal_input(&db, &job.key, "Draft failed checks workflow")?;
        connections::change_grant(&db, &Repository::parse("personal-lab/rexy")?, false)?;
        assert_eq!(
            proposal_input(&db, &job.key, "Draft failed checks workflow")?,
            prompt
        );
        Ok(())
    }

    #[test]
    fn proposed_reads_must_match_the_request_snapshot_and_current_grant() -> Result<()> {
        for (request_target, other_offered, returned, revoke, expected) in [
            ("personal-lab/rexy", true, "other/tools", false, None),
            ("other/tools", false, "other/tools", false, None),
            ("personal-lab/rexy", true, "personal-lab/rexy", true, None),
            (
                "Personal-Lab/Rexy",
                true,
                "Personal-Lab/Rexy",
                false,
                Some("personal-lab/rexy"),
            ),
            (
                "for the tooling team",
                true,
                "other/tools",
                false,
                Some("other/tools"),
            ),
        ] {
            let (mut db, job) = fixture()?;
            let add_other = |db: &Connection| {
                connections::initialize_simulation(
                    db,
                    auth::PERSONAL_WORKSPACE,
                    "other",
                    "other-fixture",
                    "other/tools",
                )
            };
            if other_offered {
                add_other(&db)?;
            }
            let request = format!("Draft a workflow for failed checks {request_target}");
            let prompt = proposal_input(&db, &job.key, &request)?;
            if !other_offered {
                add_other(&db)?;
            }
            if revoke {
                connections::change_grant(&db, &Repository::parse(returned)?, false)?;
            }
            let mut definition: Definition =
                serde_json::from_str(&graph::offline_proposal(&prompt).ok_or("Missing proposal")?)?;
            let Action::ReadFailedChecks { repository, .. } = &mut definition.steps[0].action
            else {
                return Err("Missing proposed read".into());
            };
            *repository = Some(returned.to_owned());
            data::transition(&db, &job.key, "queued", "running")?;
            proposal(&mut db, &job, &serde_json::to_string(&definition)?)?;
            let saved = get(&db, &job.key)?.ok_or("Missing saved draft")?;
            let Action::ReadFailedChecks { repository, .. } = &saved.definition.steps[0].action
            else {
                return Err("Missing saved read".into());
            };
            assert_eq!(
                repository.as_deref(),
                expected,
                "requested {request_target}, returned {returned}"
            );
        }
        Ok(())
    }

    #[test]
    fn old_pending_approvals_stay_visible_beyond_the_recent_run_limit() -> Result<()> {
        let (mut db, job) = fixture()?;
        let prompt = proposal_input(&db, &job.key, "Draft failed checks workflow")?;
        let reply = graph::offline_proposal(&prompt).ok_or("Missing proposal output")?;
        assert!(data::transition(&db, &job.key, "queued", "running")?);
        proposal(&mut db, &job, &reply)?;
        let open = begin(
            &mut db,
            &job.key,
            auth::PERSONAL_WORKSPACE,
            RunMode::Test,
            1,
        )?;
        db.execute(
            "UPDATE workflow_runs SET status='running',created=1 WHERE id=?1",
            [&open.id],
        )?;
        db.execute(
            "INSERT INTO workflow_approvals(run,step,requested) VALUES(?1,'waiting',1)",
            [&open.id],
        )?;
        for _ in 0..21 {
            begin(
                &mut db,
                &job.key,
                auth::PERSONAL_WORKSPACE,
                RunMode::Test,
                1,
            )?;
        }
        let receipts = recent_runs(&db, &job.key)?;
        assert_eq!(receipts.len(), 21);
        assert_eq!(receipts[0].id, open.id);
        assert_eq!(receipts[0].status, "waiting");
        Ok(())
    }

    struct RevokedSource;
    impl CheckSource for RevokedSource {
        fn authorize(&self, _: &connections::ReadGrant) -> Result<()> {
            Err(connections::AccessDenied.into())
        }

        fn failures(
            &self,
            grant: &connections::ReadGrant,
            _: Option<&str>,
        ) -> Result<Vec<checks::Check>> {
            self.authorize(grant)?;
            Ok(Vec::new())
        }
    }

    #[test]
    fn upstream_denial_blocks_publish_and_removes_branch_and_result_exposure() -> Result<()> {
        let (mut db, job) = fixture()?;
        let prompt = proposal_input(&db, &job.key, "Draft failed checks workflow")?;
        let reply = graph::offline_proposal(&prompt).ok_or("Missing proposal output")?;
        assert!(data::transition(&db, &job.key, "queued", "running")?);
        proposal(&mut db, &job, &reply)?;
        assert!(publish(
            &mut db,
            &job.key,
            1,
            auth::PERSONAL_WORKSPACE,
            &RevokedSource,
            || Ok(true)
        )
        .is_err());

        let run = begin(
            &mut db,
            &job.key,
            auth::PERSONAL_WORKSPACE,
            RunMode::Test,
            1,
        )?;
        let sources = crate::sources::Sources::new("http://127.0.0.1:1".to_owned(), String::new());
        let mut members = Connection::open_in_memory()?;
        auth::initialize_local_memberships(&mut members)?;
        let authority = Authority {
            members,
            workspace: auth::PERSONAL_WORKSPACE,
        };
        for _ in 0..3 {
            advance(&mut db, &checks::FixtureChecks, &sources, &authority)?;
        }
        assert_eq!(
            inspect(&db, &run.id, &checks::FixtureChecks)?
                .ok_or("Missing run")?
                .steps
                .len(),
            3
        );
        let denied = inspect(&db, &run.id, &RevokedSource)?.ok_or("Missing run")?;
        assert!(denied.steps.is_empty());
        assert!(denied.detail.contains("unavailable"));
        Ok(())
    }

    #[test]
    fn run_modes_pin_the_intended_definition_revision() -> Result<()> {
        for (mode, published, expected) in [
            (RunMode::Test, None, Some(2)),
            (RunMode::Test, Some(1), Some(2)),
            (RunMode::Published, None, None),
            (RunMode::Published, Some(1), Some(1)),
        ] {
            assert_eq!(select_revision(mode, 2, published), expected);
            if let Some(oracle) = std::env::var_os("REXY_WORKFLOW_ORACLE") {
                let label = |revision: Option<u32>| {
                    revision.map_or_else(|| "none".to_owned(), |id| id.to_string())
                };
                let output = std::process::Command::new(oracle)
                    .args([mode.key(), "2", &label(published)])
                    .output()?;
                assert!(output.status.success());
                assert_eq!(std::str::from_utf8(&output.stdout)?.trim(), label(expected));
            }
        }
        Ok(())
    }
}
