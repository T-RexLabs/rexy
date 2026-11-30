use super::{
    enqueue_run, grants_current, pinned_grants, verify_upstream, Authority, CheckSource, Conflict,
    Definition, Invalid, RunMode, Trigger,
};
use crate::{
    auth, connections, digest, now,
    sources::{Apply, Effect, Proof, Sources},
    worker, Result,
};
use rusqlite::{params, Connection, OptionalExtension as _, TransactionBehavior};
use serde::{Deserialize, Serialize};

const DESTINATION: &str = "mock-channel";
pub const GRANT_CHANGED: &str =
    "A workflow grant changed. Start a new run with the current grants.";

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Event {
    id: String,
    pub workflow: String,
    // The sender can include context. It has no authority to change the graph or its bindings.
    #[serde(default, rename = "payload")]
    _payload: serde_json::Value,
}

#[derive(Serialize)]
pub struct Accepted {
    id: String,
}

pub fn webhook(
    db: &mut Connection,
    workspace: &str,
    event: &Event,
    fingerprint: &str,
) -> Result<Accepted> {
    if event.id.is_empty()
        || event.id.len() > 140
        || !event
            .id
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || b"_-.".contains(&byte))
    {
        return Err(Invalid("Use a short, stable event ID.").into());
    }
    let tx = db.transaction_with_behavior(TransactionBehavior::Immediate)?;
    let existing: Option<(String, String)> = tx
        .query_row(
            "SELECT digest,run FROM workflow_webhook_deliveries WHERE workflow=?1 AND event=?2",
            params![event.workflow, event.id],
            |row| Ok((row.get(0)?, row.get(1)?)),
        )
        .optional()?;
    if let Some((old, id)) = existing {
        return duplicate(&old, fingerprint)
            .map(|()| Accepted { id })
            .map_err(Into::into);
    }
    let id = enqueue_run(
        &tx,
        &event.workflow,
        workspace,
        RunMode::Published,
        None,
        Trigger::Webhook,
    )?;
    tx.execute(
        "INSERT INTO workflow_webhook_deliveries VALUES (?1,?2,?3,?4)",
        params![event.workflow, event.id, fingerprint, id],
    )?;
    tx.commit()?;
    Ok(Accepted { id })
}

fn duplicate(previous: &str, received: &str) -> std::result::Result<(), Conflict> {
    if previous == received {
        Ok(())
    } else {
        Err(Conflict)
    }
}

pub fn notification_binding(
    db: &Connection,
    workspace: &str,
    definition: &Definition,
    mode: RunMode,
) -> Result<Option<u32>> {
    if mode == RunMode::Test || !definition.sends_notification() {
        return Ok(None);
    }
    if workspace != auth::SHARED_WORKSPACE {
        return Err(Invalid("Shared notifications require a shared workspace.").into());
    }
    db.query_row(
        "SELECT p.revision FROM workflow_notification_policy p JOIN settings s ON s.id=p.id
         WHERE s.notification='mock_channel'",
        [],
        |row| row.get(0),
    )
    .optional()?
    .map(Some)
    .ok_or_else(|| Invalid("Enable the mock channel in workspace Settings.").into())
}

pub fn notification_current(db: &Connection, run: &str) -> Result<bool> {
    Ok(db.query_row(
        "SELECT NOT EXISTS(SELECT 1 FROM workflow_notification_grants g
         LEFT JOIN workflow_notification_policy p ON p.revision=g.revision
         LEFT JOIN settings s ON s.id=p.id AND s.notification='mock_channel'
         WHERE g.run=?1 AND s.id IS NULL)",
        [run],
        |row| row.get(0),
    )?)
}

pub fn expire_revoked_approvals(db: &Connection, member: bool) -> Result<()> {
    let mut waiting = db.prepare(
        "SELECT r.id FROM workflow_runs r JOIN workflow_approvals a ON a.run=r.id
         WHERE r.status='running' AND a.approved IS NULL",
    )?;
    let ids = waiting
        .query_map([], |row| row.get::<_, String>(0))?
        .collect::<rusqlite::Result<Vec<_>>>()?;
    drop(waiting);
    for id in ids {
        if !member || !grants_current(db, &id)? {
            db.execute(
                "UPDATE workflow_runs SET status='needs_review',detail=?2 WHERE id=?1
                 AND status='running' AND EXISTS(SELECT 1 FROM workflow_approvals WHERE run=?1 AND approved IS NULL)",
                params![id,GRANT_CHANGED],
            )?;
        }
    }
    Ok(())
}

pub fn approve(
    db: &mut Connection,
    id: &str,
    step: &str,
    source: &dyn CheckSource,
    caller_allowed: impl FnOnce() -> Result<bool>,
) -> Result<()> {
    match approval(db, id, step)? {
        Some(true) => return Ok(()),
        Some(false) => {}
        None => return Err(Conflict.into()),
    }
    let pinned = pinned_grants(db, id)?;
    let verified = grants_current(db, id)? && verify_upstream(db, &pinned, source).is_ok();
    if !caller_allowed()? {
        return Err(connections::AccessDenied.into());
    }
    let tx = db.transaction_with_behavior(TransactionBehavior::Immediate)?;
    if !verified || !grants_current(&tx, id)? {
        tx.execute(
            "UPDATE workflow_runs SET status='needs_review',detail=?2 WHERE id=?1 AND status='running'
             AND EXISTS(SELECT 1 FROM workflow_approvals WHERE run=?1 AND step=?3 AND approved IS NULL)",
            params![id, GRANT_CHANGED, step],
        )?;
        tx.commit()?;
        return Err(connections::AccessDenied.into());
    }
    let changed = tx.execute(
        "UPDATE workflow_approvals SET approved=?3,actor=?4
         WHERE run=?1 AND step=?2 AND approved IS NULL
         AND EXISTS(SELECT 1 FROM workflow_runs WHERE id=?1 AND status='running')",
        params![id, step, now(), auth::OWNER],
    )?;
    if changed == 0 && approval(&tx, id, step)? != Some(true) {
        return Err(Conflict.into());
    }
    tx.commit()?;
    Ok(())
}

fn approval(db: &Connection, id: &str, step: &str) -> Result<Option<bool>> {
    Ok(db.query_row(
        "SELECT a.approved IS NOT NULL FROM workflow_approvals a JOIN workflow_runs r ON r.id=a.run
         WHERE a.run=?1 AND a.step=?2 AND (r.status='running' OR a.approved IS NOT NULL)",
        params![id,step], |row| row.get(0),
    ).optional()?)
}

pub fn notify(
    db: &mut Connection,
    sources: &Sources,
    authority: &Authority,
    run: &str,
    step: &str,
    message: String,
    authorize_upstream: impl FnOnce(&Connection) -> Result<()>,
) -> Result<Proof> {
    let input = Apply {
        id: format!("workflow-{}", digest(format!("{run}/{step}").as_bytes())),
        effect: Effect::Notify {
            destination: DESTINATION.to_owned(),
            message,
        },
    };
    let prior = saved_input(db, run, step)?;
    if prior.as_ref().is_some_and(|prior| prior != &input) {
        return Err(Conflict.into());
    }
    let observed = if prior.is_some() {
        worker::existing_proof(sources, &input)?
    } else {
        None
    };
    // Look for an earlier delivery before admitting a new attempt. The last authorization
    // check and the intent commit happen immediately before the outgoing request.
    let proof = if let Some(proof) = observed {
        proof
    } else {
        authorize_upstream(db)?;
        authority.with_shared_authority(|| admit_intent(db, run, step, &input))?;
        worker::apply_and_confirm(sources, &input)?
    };
    record_proof(db, run, step, &proof)?;
    Ok(proof)
}

fn admit_intent(db: &mut Connection, run: &str, step: &str, input: &Apply) -> Result<()> {
    let tx = db.transaction_with_behavior(TransactionBehavior::Immediate)?;
    let approved = tx.query_row(
        "SELECT EXISTS(SELECT 1 FROM workflow_approvals WHERE run=?1 AND approved IS NOT NULL)
          AND EXISTS(SELECT 1 FROM workflow_notification_grants WHERE run=?1)",
        [run],
        |row| row.get::<_, bool>(0),
    )?;
    if !can_send(approved, grants_current(&tx, run)?) {
        return Err(connections::AccessDenied.into());
    }
    tx.execute(
        "INSERT OR IGNORE INTO workflow_notification_intents(run,step,input) VALUES (?1,?2,?3)",
        params![run, step, serde_json::to_string(input)?],
    )?;
    if saved_input(&tx, run, step)?.as_ref() != Some(input) {
        return Err(Conflict.into());
    }
    tx.commit()?;
    Ok(())
}

fn saved_input(db: &Connection, run: &str, step: &str) -> Result<Option<Apply>> {
    let stored = db
        .query_row(
            "SELECT input FROM workflow_notification_intents WHERE run=?1 AND step=?2",
            params![run, step],
            |row| row.get::<_, String>(0),
        )
        .optional()?;
    Ok(stored.as_deref().map(serde_json::from_str).transpose()?)
}

#[derive(Eq, PartialEq)]
pub enum PriorIntent {
    Absent,
    Confirmed,
    Unconfirmed,
}

pub fn has_confirmed_delivery(db: &Connection, run: &str) -> Result<bool> {
    Ok(db.query_row(
        "SELECT EXISTS(SELECT 1 FROM workflow_notification_intents WHERE run=?1 AND proof IS NOT NULL)",
        [run], |row| row.get(0),
    )?)
}

pub fn observe_prior_intent(
    db: &Connection,
    sources: &Sources,
    run: &str,
    step: &str,
) -> Result<PriorIntent> {
    let saved = db.query_row(
        "SELECT input,proof IS NOT NULL FROM workflow_notification_intents WHERE run=?1 AND step=?2",
        params![run,step],
        |row| Ok((row.get::<_,String>(0)?, row.get::<_,bool>(1)?)),
    ).optional()?;
    match saved {
        None => Ok(PriorIntent::Absent),
        Some((_, true)) => Ok(PriorIntent::Confirmed),
        Some((input, false)) => {
            let input: Apply = serde_json::from_str(&input)?;
            if let Ok(Some(proof)) = worker::existing_proof(sources, &input) {
                record_proof(db, run, step, &proof)?;
                Ok(PriorIntent::Confirmed)
            } else {
                Ok(PriorIntent::Unconfirmed)
            }
        }
    }
}

fn record_proof(db: &Connection, run: &str, step: &str, proof: &Proof) -> Result<()> {
    db.execute(
        "UPDATE workflow_notification_intents SET proof=?3 WHERE run=?1 AND step=?2",
        params![run, step, serde_json::to_string(proof)?],
    )?;
    Ok(())
}

fn can_send(approved: bool, current_grants: bool) -> bool {
    approved && current_grants
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn delivery_preserves_the_event_identity_and_requires_current_approval_and_grants() -> Result<()>
    {
        fn oracle(kind: &str, left: &str, right: &str, expected: &str) -> Result<()> {
            if let Some(oracle) = std::env::var_os("REXY_DELIVERY_ORACLE") {
                let output = std::process::Command::new(oracle)
                    .args([kind, left, right])
                    .output()?;
                assert!(output.status.success());
                assert_eq!(std::str::from_utf8(&output.stdout)?.trim(), expected);
            }
            Ok(())
        }
        for (previous, received, expected) in [("alpha", "alpha", true), ("alpha", "beta", false)] {
            assert_eq!(duplicate(previous, received).is_ok(), expected);
            oracle(
                "duplicate",
                previous,
                received,
                if expected { "reuse" } else { "conflict" },
            )?;
        }
        for (approval, grant, expected) in [
            (false, false, false),
            (false, true, false),
            (true, false, false),
            (true, true, true),
        ] {
            assert_eq!(can_send(approval, grant), expected);
            oracle(
                "send",
                if approval { "yes" } else { "no" },
                if grant { "yes" } else { "no" },
                if expected { "send" } else { "deny" },
            )?;
        }
        Ok(())
    }
}
