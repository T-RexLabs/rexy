//! Reconstruct private implementation inputs without rebasing a saved proposal.

use super::{io, patch, Plan, Workspace};
use crate::{workspace::Snapshot, Failure};
use harness_runtime::gateway::MAX_PAYLOAD_BYTES;
use serde::{Deserialize, Serialize};
use serde_json::Value;

/// Saved by the host from the authorized directory, never supplied by a model.
/// The stamp covers the filtered staged tree, not the entire live checkout.
#[derive(Clone, Deserialize, Eq, PartialEq, Serialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct Base {
    directory: String,
    stamp: String,
    // Legacy assignments require an exact workspace match even for approval.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub(super) scoped: bool,
}

/// A reviewable plan and the private workspace base it was prepared against.
#[derive(Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct Proposal {
    pub(super) base: Base,
    pub(super) plan: Plan,
}

impl Proposal {
    pub(crate) fn patch_schema() -> Value {
        let mut schema = patch::schema();
        schema["properties"]["patch"]["description"] = Value::from(
            "One complete proposal of at most 16,384 UTF-8 bytes including headers and up to eight assigned files.",
        );
        schema
    }

    pub(crate) fn validate_patch(arguments: &Value) -> Result<(), &'static str> {
        patch::Arguments::parse(arguments).map(|_| ())
    }

    /// Called under the live edit lock, before any approval or file write.
    pub(crate) fn check_targets(&self, workspace: &Workspace) -> Result<(), Failure> {
        self.check_write_paths()?;
        if !self.base.scoped {
            self.base.restore(workspace, None, &|| false)?;
        } else if !self.base.same_directory(workspace) {
            return Err("The implementation directory changed.".into());
        }
        if !self.plan.matches_base(workspace)? {
            return Err(
                "A sub-agent patch target changed. Review the current files before retrying."
                    .into(),
            );
        }
        Ok(())
    }

    pub(crate) fn paths(&self) -> impl Iterator<Item = &str> {
        self.plan.files().iter().map(|file| file.path.as_str())
    }

    pub(crate) fn snapshot_for_test(
        &self,
        workspace: &Workspace,
        retained: Option<&Snapshot>,
        stop: &impl Fn() -> bool,
    ) -> Result<Snapshot, Failure> {
        self.base
            .replay_for_test(workspace, retained, &self.plan, stop)
    }

    /// Prepares one complete patch against the original base, not against an earlier patch.
    pub(crate) fn prepare(
        base: &Base,
        workspace: &Workspace,
        retained: Option<&Snapshot>,
        arguments: &Value,
        files: &[String],
        stop: &impl Fn() -> bool,
    ) -> Result<Value, Failure> {
        let arguments = patch::Arguments::parse(arguments)?;
        let snapshot = base.restore(workspace, retained, stop)?;
        let private = Workspace::open(snapshot.path())?;
        let plan = arguments.private_plan(&private)?;
        // Older saved assignments predate file ownership and have no list.
        if !files.is_empty() && plan.files().iter().any(|file| !files.contains(&file.path)) {
            return Err("Patch outside assigned files".into());
        }
        let proposal = Self {
            base: base.clone(),
            plan,
        };
        let output = serde_json::to_value(proposal)?;
        Self::from_patch_result(&serde_json::to_vec(&output)?, base)?;
        check_stop(stop)?;
        Ok(output)
    }

    /// The caller loads these bytes from a successful patch action, not from tool arguments.
    pub(crate) fn from_patch_result(bytes: &[u8], base: &Base) -> Result<Self, Failure> {
        if bytes.len() > MAX_PAYLOAD_BYTES {
            return Err("The sub-agent patch exceeds the saved result limit.".into());
        }
        let (proposal, _) =
            Self::for_review(bytes).ok_or("The sub-agent patch cannot be displayed for review.")?;
        if proposal.base != *base {
            return Err("The sub-agent patch does not match the assigned base.".into());
        }
        proposal.check_write_paths()?;
        Ok(proposal)
    }

    pub(super) fn for_review(bytes: &[u8]) -> Option<(Self, String)> {
        if bytes.len() > super::MAX_PROPOSAL_BYTES {
            return None;
        }
        let proposal: Self = serde_json::from_slice(bytes).ok()?;
        let files = proposal.plan.files();
        if files.is_empty() {
            return None;
        }
        let diff = files.iter().map(super::proposal_diff).collect::<String>();
        (diff.len() <= super::MAX_PROPOSAL_BYTES).then_some((proposal, diff))
    }

    pub(super) fn check_write_paths(&self) -> Result<(), &'static str> {
        if self
            .plan
            .files()
            .iter()
            .any(|file| !crate::workspace::automatic_write_path(&file.path))
        {
            return Err("The sub-agent proposal edits a protected path.");
        }
        Ok(())
    }
}

impl Base {
    pub(crate) fn same_directory(&self, workspace: &Workspace) -> bool {
        workspace
            .directory_identity()
            .is_ok_and(|identity| identity == self.directory)
    }

    pub(crate) fn capture(
        workspace: &Workspace,
        stop: &impl Fn() -> bool,
    ) -> io::Result<(Self, Snapshot)> {
        let directory = workspace.directory_identity()?;
        let snapshot = stage(workspace, stop)?;
        let base = Self {
            directory,
            stamp: snapshot.stamp().to_owned(),
            scoped: true,
        };
        Ok((base, snapshot))
    }

    /// The caller must resolve the authorized scope afresh before restoring.
    pub(crate) fn restore(
        &self,
        workspace: &Workspace,
        retained: Option<&Snapshot>,
        stop: &impl Fn() -> bool,
    ) -> io::Result<Snapshot> {
        if workspace.directory_identity()? != self.directory {
            return Err(io::Error::other("The implementation directory changed."));
        }

        // Each operation gets a verified copy. No tool or configured check
        // receives the retained tree itself. Recovery requires an exact match.
        let snapshot = match retained {
            Some(original) => stage(&Workspace::open(original.path())?, stop)?,
            None => stage(workspace, stop)?,
        };
        if snapshot.stamp() != self.stamp {
            return Err(io::Error::other("The staged implementation base changed."));
        }
        Ok(snapshot)
    }

    /// Replay the host's immutable plan into a new owned tree. Nothing from this
    /// tree is read back into the plan, even if a test changes its files.
    pub(in crate::edits) fn replay_for_test(
        &self,
        workspace: &Workspace,
        retained: Option<&Snapshot>,
        plan: &Plan,
        stop: &impl Fn() -> bool,
    ) -> Result<Snapshot, Failure> {
        let snapshot = self.restore(workspace, retained, stop)?;
        plan.apply_to_snapshot(&snapshot)?;
        check_stop(stop)?;
        #[cfg(target_os = "macos")]
        let snapshot = snapshot.into_disposable();
        Ok(snapshot)
    }
}

fn stage(workspace: &Workspace, stop: &impl Fn() -> bool) -> io::Result<Snapshot> {
    check_stop(stop)?;
    let snapshot = workspace.stage(stop)?;
    check_stop(stop)?;
    Ok(snapshot)
}

fn check_stop(stop: &impl Fn() -> bool) -> io::Result<()> {
    if stop() {
        return Err(io::Error::new(
            io::ErrorKind::Interrupted,
            "Implementation staging was interrupted.",
        ));
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::workspace::{Image, Patch};
    use harness_store::ParentLink;
    use rexy_protocol::EditState;
    use std::{fs, sync::Arc};

    fn proposal() -> Plan {
        let image = |text: &str| Image {
            text: text.into(),
            executable: false,
        };
        Plan::Single(Patch {
            path: "source.txt".into(),
            before: Some(image("original\n")),
            after: Some(image("proposed\n")),
        })
    }

    struct Review {
        root: tempfile::TempDir,
        workspace: Arc<Workspace>,
        parent: ParentLink,
        bytes: Vec<u8>,
        digest: String,
    }

    impl Review {
        fn new(plan: Plan) -> Result<Self, Failure> {
            Self::with_scope(plan, true)
        }

        fn with_scope(plan: Plan, scoped: bool) -> Result<Self, Failure> {
            let root = tempfile::tempdir()?;
            let project = root.path().join("project");
            fs::create_dir(&project)?;
            fs::write(project.join("source.txt"), "original\n")?;
            let workspace = Arc::new(Workspace::open(&project)?);
            let (mut base, _) = Base::capture(&workspace, &|| false)?;
            base.scoped = scoped;
            let bytes = serde_json::to_vec(&Proposal { base, plan })?;
            let (digest, _) = super::super::inspect_proposal(&bytes).ok_or("invalid proposal")?;
            let parent = ParentLink {
                session: "parent".into(),
                goal_id: 1,
                attempt: 1,
            };
            Ok(Self {
                root,
                workspace,
                parent,
                bytes,
                digest,
            })
        }

        fn edits(&self) -> Result<super::super::Edits, Failure> {
            let database = self.root.path().join("history.sqlite3");
            super::super::Edits::open(&database, self.workspace.clone())
        }

        fn decision(
            &self,
            edits: &super::super::Edits,
            approve: bool,
        ) -> Result<Option<EditState>, Failure> {
            edits.decide_proposal(
                &self.parent,
                (2, 1),
                &self.bytes,
                &self.digest,
                super::super::ProposalDecision::Operator(approve),
            )
        }
    }

    #[test]
    fn automatic_application_records_its_origin_and_survives_manual_replay() -> Result<(), Failure>
    {
        let review = Review::new(proposal())?;
        let edits = review.edits()?;
        let state = edits.decide_proposal(
            &review.parent,
            (2, 1),
            &review.bytes,
            &review.digest,
            super::super::ProposalDecision::Automatic,
        )?;
        assert_eq!(state, Some(EditState::Applied));
        let (_, edit) = edits.proposal_record(&review.parent, (2, 1), &review.digest)?;
        let edit = edit.ok_or("missing automatic record")?;
        assert!(edit.action.starts_with(super::super::AUTO_PROPOSAL_ACTION));
        assert_eq!(edits.list(&review.parent.session)?[0].id, edit.id);
        assert!(edits.diff(&review.parent.session, edit.id)?.is_some());
        assert!(!edits.decide(&review.parent.session, edit.id, &edit.digest, false)?);
        drop(edits);
        let live = review.workspace.path().join("source.txt");
        fs::write(&live, "external change")?;
        let reopened = review.edits()?;
        assert_eq!(review.decision(&reopened, true)?, Some(EditState::Applied));
        assert_eq!(review.decision(&reopened, false)?, None);
        assert_eq!(fs::read_to_string(live)?, "external change");
        assert!(matches!(
            reopened.revert(&review.parent.session, edit.id, &"1".repeat(32))?,
            super::super::Revert::Changed(_)
        ));
        Ok(())
    }

    #[test]
    fn reversing_an_automatic_group_needs_review_and_rechecks_every_file() -> Result<(), Failure> {
        use super::super::{ProposalDecision, Revert};
        for changed in [false, true] {
            let Plan::Single(original) = proposal() else {
                return Err("Missing patch".into());
            };
            let added = Patch {
                path: "added.txt".into(),
                before: None,
                after: Some(Image {
                    text: "added".into(),
                    executable: false,
                }),
            };
            let review = Review::new(Plan::Group(vec![original, added]))?;
            let edits = review.edits()?;
            let session = &review.parent.session;
            edits.decide_proposal(
                &review.parent,
                (2, 1),
                &review.bytes,
                &review.digest,
                ProposalDecision::Automatic,
            )?;
            let id = edits.list(session)?[0].id;
            let source = review.workspace.path().join("source.txt");
            let added = review.workspace.path().join("added.txt");
            assert!(matches!(
                edits.revert("other", id, &"0".repeat(32))?,
                Revert::Unavailable
            ));
            let Revert::Prepared(reverse) = edits.revert(session, id, &"0".repeat(32))? else {
                return Err("No reverse diff".into());
            };
            assert_eq!(fs::read_to_string(&source)?, "proposed\n");
            assert!(added.is_file());
            let pending = edits
                .ledger
                .get(session, reverse)?
                .ok_or("Missing reverse")?;
            assert_eq!(pending.state, EditState::Pending);
            if changed {
                fs::write(&source, "later change")?;
            }
            assert!(edits.decide(session, reverse, &pending.digest, true)?);
            assert_eq!(added.exists(), changed);
            assert_eq!(
                fs::read_to_string(source)?,
                if changed {
                    "later change"
                } else {
                    "original\n"
                }
            );
        }
        Ok(())
    }

    #[test]
    fn approval_applies_once_and_does_not_expose_a_legacy_edit() -> Result<(), Failure> {
        let review = Review::new(proposal())?;
        let live = review.workspace.path().join("source.txt");
        let edits = review.edits()?;
        let child = (2, 1);
        assert_eq!(
            edits.proposal_state(&review.parent, child, &review.digest)?,
            EditState::Pending
        );
        assert_eq!(
            edits.decide_proposal(
                &review.parent,
                child,
                &review.bytes,
                "wrong",
                super::super::ProposalDecision::Operator(true)
            )?,
            None
        );
        assert_eq!(fs::read_to_string(&live)?, "original\n");

        assert_eq!(review.decision(&edits, true)?, Some(EditState::Applied));
        assert_eq!(fs::read_to_string(&live)?, "proposed\n");
        let (_, edit) = edits.proposal_record(&review.parent, child, &review.digest)?;
        let edit = edit.ok_or("missing record")?;
        assert!(edits.list(&review.parent.session)?.is_empty());
        assert!(edits.diff(&review.parent.session, edit.id)?.is_none());
        assert!(!edits.decide(&review.parent.session, edit.id, &edit.digest, true)?);
        assert!(matches!(
            edits.revert(&review.parent.session, edit.id, &"0".repeat(32))?,
            super::super::Revert::Unavailable
        ));
        drop(edits);

        fs::write(&live, "new operator edit\n")?;
        let reopened = review.edits()?;
        assert_eq!(review.decision(&reopened, true)?, Some(EditState::Applied));
        assert_eq!(review.decision(&reopened, false)?, None);
        assert_eq!(fs::read_to_string(&live)?, "new operator edit\n");
        Ok(())
    }

    #[test]
    fn changed_target_blocks_the_entire_group_before_any_write() -> Result<(), Failure> {
        let Plan::Single(original) = proposal() else {
            return Err("Missing source patch".into());
        };
        let addition = Patch {
            path: "static/app.js".into(),
            before: None,
            after: Some(Image {
                text: "new file".into(),
                executable: false,
            }),
        };
        for collision in ["source.txt", "static/app.js"] {
            let review = Review::new(Plan::Group(vec![addition.clone(), original.clone()]))?;
            let project = review.workspace.path();
            fs::create_dir(project.join("static"))?;
            fs::write(project.join(collision), "parent change")?;
            let edits = review.edits()?;
            assert_eq!(
                edits.patch_state(&review.parent, (2, 1), &review.bytes)?,
                EditState::Stale
            );
            assert!(review
                .decision(&edits, true)
                .is_err_and(|error| error.to_string().contains("patch target changed")));
            assert_eq!(
                fs::read_to_string(project.join(collision))?,
                "parent change"
            );
            if collision == "source.txt" {
                assert!(!project.join("static/app.js").try_exists()?);
            } else {
                assert_eq!(
                    fs::read_to_string(project.join("source.txt"))?,
                    "original\n"
                );
            }
            assert_eq!(review.decision(&edits, false)?, Some(EditState::Rejected));
        }
        Ok(())
    }

    #[test]
    fn retained_snapshot_keeps_original_dependencies_and_checks_its_digest() -> Result<(), Failure>
    {
        let project = tempfile::tempdir()?;
        let live = project.path();
        fs::write(live.join("source.txt"), "original\n")?;
        fs::write(live.join("dependency.txt"), "before")?;
        let workspace = Workspace::open(live)?;
        let (base, original) = Base::capture(&workspace, &|| false)?;
        fs::write(live.join("dependency.txt"), "parent")?;
        let plan = proposal();
        for _ in 0..2 {
            let test = base.replay_for_test(&workspace, Some(&original), &plan, &|| false)?;
            assert_eq!(
                fs::read_to_string(test.path().join("dependency.txt"))?,
                "before"
            );
            assert_eq!(
                fs::read_to_string(test.path().join("source.txt"))?,
                "proposed\n"
            );
            fs::write(test.path().join("dependency.txt"), "test output")?;
        }
        assert_eq!(fs::read_to_string(live.join("dependency.txt"))?, "parent");
        fs::write(original.path().join("dependency.txt"), "unexpected")?;
        assert!(base
            .restore(&workspace, Some(&original), &|| false)
            .is_err_and(|error| error.to_string() == "The staged implementation base changed."));
        Ok(())
    }

    #[test]
    fn legacy_stale_base_cannot_be_applied_but_can_be_rejected() -> Result<(), Failure> {
        let review = Review::with_scope(proposal(), false)?;
        let live = review.workspace.path().join("source.txt");
        fs::write(review.workspace.path().join("new.txt"), "concurrent\n")?;
        let edits = review.edits()?;
        assert!(review
            .decision(&edits, true)
            .is_err_and(|error| error.to_string() == "The staged implementation base changed."));
        assert_eq!(review.decision(&edits, false)?, Some(EditState::Rejected));
        assert_eq!(review.decision(&edits, false)?, Some(EditState::Rejected));
        assert_eq!(review.decision(&edits, true)?, None);
        assert_eq!(fs::read_to_string(&live)?, "original\n");
        Ok(())
    }

    #[test]
    fn explicit_approval_cannot_apply_a_protected_path() -> Result<(), Failure> {
        let plan = Plan::Single(Patch {
            path: ".rexy/rules.txt".into(),
            before: None,
            after: Some(Image {
                text: "changed\n".into(),
                executable: false,
            }),
        });
        let review = Review::new(plan)?;
        let edits = review.edits()?;
        assert!(review.decision(&edits, true).is_err_and(
            |error| error.to_string() == "The sub-agent proposal edits a protected path."
        ));
        assert!(!review.workspace.path().join(".rexy").try_exists()?);
        Ok(())
    }

    #[test]
    fn private_patch_replays_without_changing_the_live_file() -> Result<(), Failure> {
        let project = tempfile::tempdir()?;
        let live = project.path().join("source.txt");
        fs::write(&live, "original\n")?;
        let workspace = Workspace::open(project.path())?;
        let (base, _) = Base::capture(&workspace, &|| false)?;
        let arguments = serde_json::json!({
            "patch": "*** Begin Patch\n*** Update File: source.txt\n@@\n-original\n+proposed\n*** End Patch\n",
            "revisions": {"source.txt": crate::workspace::text_revision("original\n")},
            "preview": false,
        });
        assert!(Proposal::prepare(
            &base,
            &workspace,
            None,
            &arguments,
            &["other.txt".into()],
            &|| false
        )
        .is_err());
        let output = Proposal::prepare(
            &base,
            &workspace,
            None,
            &arguments,
            &["source.txt".into()],
            &|| false,
        )?;
        let bytes = serde_json::to_vec(&output)?;
        let proposal = Proposal::from_patch_result(&bytes, &base)?;
        let replay = base.replay_for_test(&workspace, None, &proposal.plan, &|| false)?;

        assert_eq!(
            fs::read_to_string(replay.path().join("source.txt"))?,
            "proposed\n"
        );
        assert_eq!(fs::read_to_string(live)?, "original\n");
        Ok(())
    }

    #[test]
    fn private_patch_cannot_use_preview_to_target_protected_paths() -> Result<(), Failure> {
        let project = tempfile::tempdir()?;
        let workspace = Workspace::open(project.path())?;
        let (base, _) = Base::capture(&workspace, &|| false)?;
        let arguments = serde_json::json!({
            "patch": "*** Begin Patch\n*** Add File: .rexy/rules.txt\n+changed\n*** End Patch\n",
            "revisions": {},
            "preview": true,
        });
        assert!(
            Proposal::prepare(&base, &workspace, None, &arguments, &[], &|| false)
                .is_err_and(|error| error.to_string() == "edit_path_protected")
        );
        assert!(!project.path().join(".rexy").try_exists()?);
        Ok(())
    }

    #[test]
    fn refuses_changed_manifest_even_when_edit_preimages_match() -> Result<(), Failure> {
        let project = tempfile::tempdir()?;
        fs::write(project.path().join("source.txt"), "original\n")?;
        let dependency = project.path().join("dependency.txt");
        fs::write(&dependency, "first\n")?;
        let workspace = Workspace::open(project.path())?;
        let (base, _) = Base::capture(&workspace, &|| false)?;

        fs::write(&dependency, "concurrent\n")?;
        let plan = proposal();
        assert!(plan.matches_base(&workspace)?);
        assert!(base
            .replay_for_test(&workspace, None, &plan, &|| false)
            .is_err_and(|error| error.to_string() == "The staged implementation base changed."));
        assert_eq!(fs::read_to_string(&dependency)?, "concurrent\n");
        Ok(())
    }

    #[test]
    fn refuses_replaced_directory_even_with_identical_manifest() -> Result<(), Failure> {
        let root = tempfile::tempdir()?;
        let project = root.path().join("project");
        fs::create_dir(&project)?;
        fs::write(project.join("source.txt"), "original\n")?;
        let (base, original) = Base::capture(&Workspace::open(&project)?, &|| false)?;

        fs::rename(&project, root.path().join("old"))?;
        fs::create_dir(&project)?;
        fs::write(project.join("source.txt"), "original\n")?;
        let replacement = Workspace::open(&project)?;
        assert_eq!(replacement.stage(&|| false)?.stamp(), original.stamp());
        assert!(base
            .restore(&replacement, Some(&original), &|| false)
            .is_err());
        let candidate = Proposal {
            base: base.clone(),
            plan: proposal(),
        };
        assert!(candidate.check_targets(&replacement).is_err());
        assert!(base
            .restore(&replacement, None, &|| false)
            .is_err_and(|error| error.to_string() == "The implementation directory changed."));
        Ok(())
    }

    #[test]
    fn test_output_does_not_change_the_saved_proposal_or_next_replay() -> Result<(), Failure> {
        let project = tempfile::tempdir()?;
        let live = project.path().join("source.txt");
        fs::write(&live, "original\n")?;
        let workspace = Workspace::open(project.path())?;
        let (base, _) = Base::capture(&workspace, &|| false)?;
        let base: Base = serde_json::from_slice(&serde_json::to_vec(&base)?)?;
        let review_bytes = serde_json::to_vec(&proposal())?;
        let plan = serde_json::from_slice(&review_bytes)?;

        let first = base.replay_for_test(&workspace, None, &plan, &|| false)?;
        let input = first.path().join("source.txt");
        assert_eq!(fs::read_to_string(&input)?, "proposed\n");
        fs::write(&input, "generated by test\n")?;
        drop(first);
        assert!(!input.try_exists()?);

        let replay = base.replay_for_test(&workspace, None, &plan, &|| false)?;
        assert_eq!(
            fs::read_to_string(replay.path().join("source.txt"))?,
            "proposed\n"
        );
        assert_eq!(fs::read_to_string(live)?, "original\n");
        assert_eq!(serde_json::to_vec(&plan)?, review_bytes);
        Ok(())
    }

    #[test]
    fn stopped_restore_never_returns_a_snapshot_for_an_empty_tree() -> Result<(), Failure> {
        let project = tempfile::tempdir()?;
        let workspace = Workspace::open(project.path())?;
        let (base, _) = Base::capture(&workspace, &|| false)?;
        assert!(base
            .restore(&workspace, None, &|| true)
            .is_err_and(|error| error.kind() == io::ErrorKind::Interrupted));
        Ok(())
    }
}
