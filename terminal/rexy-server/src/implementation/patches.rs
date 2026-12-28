//! Integrate private proposals on the parent worker, after inbox commit.
//! Reading a transcript or reopening a session must never publish an edit.

use super::{Assignment, Policy, Proposal, Workspace};
use crate::{
    app::ACTOR,
    delegation,
    edits::{proposal_digest, Edits},
    Failure,
};
use harness_runtime::gateway::Gateway;
use harness_store::{ChildStatus, ParentLink, Store};
use rexy_protocol::{DelegationMode, EditState};
use serde_json::{json, Value};
use std::{path::Path, rc::Rc, sync::Arc};

pub(crate) fn install(
    gateway: &mut Gateway<'_>,
    database: &Path,
    workspace: &Arc<Workspace>,
    implementation: Option<Arc<Policy>>,
    delegation: delegation::Policy,
) -> Result<Rc<Edits>, Failure> {
    let edits = Rc::new(Edits::open(database, workspace.clone())?);
    let Some(policy) = implementation.filter(|_| !delegation.review_patches) else {
        return Ok(edits);
    };
    let writer = edits.clone();
    gateway.set_inbox_handler(move |store, session, imported| {
        for child in delegation::current_children(store, session)? {
            if !child
                .proposal_sequence
                .is_some_and(|seq| imported.contains(&seq))
                || child.proposal_attempt.is_none()
                || store.worker_pause_requested(session)?
                || store.user_message_pending(session)?
                || delegation.mode(store, session)? == DelegationMode::Off
                || !policy.authorizes(store, &child.session)?
            {
                continue;
            }
            // A lock conflict or interrupted write must remain visible for review.
            // Never replay it on a later delivery.
            if let Err(error) = integrate(store, session, &writer, &child) {
                eprintln!(
                    "Sub-agent {} patch was not integrated: {error}",
                    child.goal_id
                );
            }
        }
        Ok(())
    });
    Ok(edits)
}

fn integrate(
    store: &Store,
    session: &str,
    edits: &Edits,
    child: &ChildStatus,
) -> Result<(), Failure> {
    let Some(assignment) = assignment(store, child)? else {
        return Ok(());
    };
    if !assignment.auto_apply || assignment.files.is_empty() {
        return Ok(());
    }
    let Some(attempt) = child.proposal_attempt else {
        return Ok(());
    };
    let parent = parent(session, child);
    let bytes = store
        .implementation_proposal(&parent, ACTOR, child.goal_id, attempt)?
        .ok_or("Missing implementation proposal")?;
    // A previous server may have settled this result before the upgrade.
    if super::delivery::issue(store, &child.session, Some(&bytes))?.is_some() {
        return Ok(());
    }
    let proposal = Proposal::from_patch_result(&bytes, &assignment.base)?;
    if !proposal
        .paths()
        .all(|path| assignment.files.iter().any(|file| file == path))
    {
        return Err("Proposal outside the assigned files".into());
    }
    let digest = proposal_digest(&bytes);
    let key = (child.goal_id, attempt);
    if edits.proposal_state(&parent, key, &digest)? == EditState::Pending {
        edits
            .decide_proposal(
                &parent,
                key,
                &bytes,
                &digest,
                crate::edits::ProposalDecision::Automatic,
            )?
            .ok_or("Proposal unavailable")?;
    }
    Ok(())
}

fn assignment(store: &Store, child: &ChildStatus) -> Result<Option<Assignment>, Failure> {
    Ok(store
        .implementation_request(&child.session)?
        .map(|bytes| serde_json::from_slice(&bytes))
        .transpose()?)
}

fn parent(session: &str, child: &ChildStatus) -> ParentLink {
    ParentLink {
        session: session.to_owned(),
        goal_id: child.parent_goal,
        attempt: child.parent_attempt,
    }
}

pub(crate) fn state(
    store: &Store,
    session: &str,
    edits: &Edits,
    child: &ChildStatus,
) -> Result<Option<EditState>, Failure> {
    let Some(attempt) = child.proposal_attempt else {
        return Ok(None);
    };
    let parent = parent(session, child);
    let key = (child.goal_id, attempt);
    if let Some(digest) = child
        .proposal_payload
        .as_deref()
        .and_then(|id| id.strip_prefix("sha256:"))
    {
        let state = edits.proposal_state(&parent, key, digest)?;
        if state != EditState::Pending {
            return Ok(Some(state));
        }
    }
    store
        .implementation_proposal(&parent, ACTOR, child.goal_id, attempt)?
        .map(|bytes| edits.patch_state(&parent, key, &bytes))
        .transpose()
}

/// Keep the parent from replacing a private change during the same request.
/// Once a worker stops without a proposal, the parent can take over its files.
pub(crate) fn guard_write(
    store: &Store,
    session: &str,
    edits: &Edits,
    paths: &[crate::workspace::Patch],
) -> Result<(), &'static str> {
    const UNKNOWN: &str = "subagent_assignment_unavailable";
    for child in delegation::current_children(store, session).map_err(|_| UNKNOWN)? {
        let Some(assignment) = assignment(store, &child).map_err(|_| UNKNOWN)? else {
            continue;
        };
        if !paths.iter().any(|change| {
            assignment
                .files
                .iter()
                .any(|file| delegation::overlapping_paths(file, &change.path))
        }) {
            continue;
        }
        match state(store, session, edits, &child).map_err(|_| UNKNOWN)? {
            Some(EditState::Applied) => {}
            Some(EditState::Pending) => return Err("subagent_patch_pending"),
            Some(EditState::Rejected) => return Err("subagent_patch_rejected"),
            Some(_) => return Err("subagent_patch_conflict"),
            None if working(&child) => return Err("subagent_files_assigned"),
            None => {}
        }
    }
    Ok(())
}

fn working(child: &ChildStatus) -> bool {
    child.suspension.is_none()
        && matches!(
            child.status,
            harness_store::GoalStatus::Queued | harness_store::GoalStatus::Running
        )
}

pub(crate) fn describe(
    store: &Store,
    session: &str,
    edits: &Edits,
    children: &[ChildStatus],
    status: &mut Value,
) {
    let mut patches = Vec::new();
    for child in children {
        let Ok(Some(assignment)) = assignment(store, child) else {
            continue;
        };
        if let Some(issue) = &child.patch_issue {
            patches.push(json!({
                "goal_id": child.goal_id,
                "files": assignment.files,
                "state": issue,
                "reason": child.reply,
            }));
            continue;
        }
        let state = match state(store, session, edits, child) {
            Ok(Some(state)) => json!(state),
            Ok(None) if child.suspension.is_some() => json!("suspended"),
            Ok(None) if working(child) => json!("working"),
            Ok(None) => json!("no_patch"),
            Err(_) => json!("unavailable"),
        };
        patches.push(json!({
            "goal_id": child.goal_id,
            "files": assignment.files,
            "state": state,
        }));
    }
    if !patches.is_empty() {
        status["patches"] = json!(patches);
        status["patch_guidance"] = Value::from(concat!(
            "Files are assignments. Verify applied changes in the workspace. ",
            "Wait for active assignments. Pending requires operator review. ",
            "Do not duplicate pending, rejected or conflicting changes. ",
            "patch_failed or check_failed means nothing was published. Take over those files and verify the repair. ",
            "Report suspensions, conflicts and replacement work. ",
            "Credit only patches actually used."
        ));
    }
}
