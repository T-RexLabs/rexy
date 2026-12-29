//! Conversation comparisons use recorded images, never the worktree as a baseline.
use super::{Edits, Patch, Plan};
use crate::workspace::{self, Image};
use rexy_protocol::{EditState, UndoTarget, WorkspaceMode};
use serde_json::{json, Value};
use sha2::{Digest, Sha256};
use similar::TextDiff;
use std::{collections::BTreeMap, time::Duration};

struct Change {
    patch: Patch,
    gap: bool,
    checkout: bool,
}

const CHANGED: &str = "The file or checkout changed. Refresh Changes and check the current file.";
const UNAVAILABLE: &str = "This change is no longer available. Refresh Changes.";
const LIMIT: &str = "Resolve pending edits before undoing another change.";
const MAX_BYTES: usize = 2 * 1024 * 1024;

fn reverse(file: &Patch) -> Patch {
    Patch {
        path: file.path.clone(),
        before: file.after.clone(),
        after: file.before.clone(),
    }
}

fn text(image: Option<&Image>) -> &str {
    image.map_or("", |file| file.text.as_str())
}

// Visit newest first. An intervening outside change breaks the chain,
// even if the latest file still matches the recorded result.
fn combine_inverse(files: &mut BTreeMap<String, Patch>, plan: &Plan) -> bool {
    for patch in plan.files().iter().rev() {
        if let Some(inverse) = files.get_mut(&patch.path) {
            if inverse.after != patch.after {
                return false;
            }
            inverse.after.clone_from(&patch.before);
        } else {
            if files.len() == super::patch::MAX_FILES {
                return false;
            }
            files.insert(patch.path.clone(), reverse(patch));
        }
    }
    true
}

impl Change {
    // Bind block indices to the actual rendered diff as well as both images.
    // A different diff after a timeout must never reverse the wrong block.
    fn blocks(&self, section: Option<usize>) -> Result<(Value, Option<Patch>), crate::Failure> {
        let old = text(self.patch.before.as_ref());
        let new = text(self.patch.after.as_ref());
        let diff = TextDiff::configure()
            .timeout(Duration::from_millis(150))
            .diff_lines(old, new);
        let mut blocks = Vec::new();
        let mut inverse = reverse(&self.patch);
        let mut found = section.is_none();
        let mut hash = Sha256::new();
        hash.update(serde_json::to_vec(&self.patch)?);
        for (index, hunk) in diff
            .unified_diff()
            .context_radius(0)
            .iter_hunks()
            .enumerate()
        {
            let block = hunk.to_string();
            hash.update(block.as_bytes());
            blocks.push(block);
            if section != Some(index) {
                continue;
            }
            if let (Some(first), Some(last), Some(after), Some(_)) = (
                hunk.ops().first(),
                hunk.ops().last(),
                inverse.after.as_mut(),
                &inverse.before,
            ) {
                let left = first.old_range().start..last.old_range().end;
                let right = first.new_range().start..last.new_range().end;
                after.text = diff.new_slices()[..right.start].concat();
                after.text.extend(diff.old_slices()[left].iter().copied());
                after
                    .text
                    .extend(diff.new_slices()[right.end..].iter().copied());
                found = after.text.len() <= workspace::MAX_REPLACEMENT_FILE_BYTES;
            }
        }
        let status = match (&self.patch.before, &self.patch.after) {
            (None, _) => "created",
            (_, None) => "deleted",
            _ => "modified",
        };
        let report = json!({"path": self.patch.path, "digest": format!("{:x}", hash.finalize()),
            "blocks": blocks, "status": status});
        Ok((report, found.then_some(inverse)))
    }
}

impl Edits {
    fn combined(
        &self,
        session: &str,
        base: &Value,
    ) -> Result<BTreeMap<String, Change>, crate::Failure> {
        let mut files = BTreeMap::<String, Change>::new();
        let mut total = 0_usize;
        self.ledger.applied(session, |plan, metadata| {
            let checkout =
                serde_json::from_str::<Value>(metadata.as_deref().unwrap_or("null"))? == *base;
            for patch in plan.files() {
                let growth = text(patch.after.as_ref()).len();
                if let Some(change) = files.get_mut(&patch.path) {
                    total -= text(change.patch.after.as_ref()).len();
                    change.gap |= change.patch.after != patch.before;
                    change.checkout &= checkout;
                    change.patch.after.clone_from(&patch.after);
                } else {
                    total += text(patch.before.as_ref()).len();
                    files.insert(
                        patch.path.clone(),
                        Change {
                            patch: patch.clone(),
                            gap: false,
                            checkout,
                        },
                    );
                }
                total += growth;
                if total > 16 * MAX_BYTES || files.len() > 512 {
                    return Err("Conversation comparison exceeds the size limit".into());
                }
            }
            Ok(())
        })?;
        files.retain(|_, change| change.gap || change.patch.before != change.patch.after);
        Ok(files)
    }

    pub(crate) fn changes(&self, session: &str) -> Result<Value, crate::Failure> {
        let files = self.combined(session, &self.review_base())?;
        let mut result = Vec::new();
        let mut remaining = MAX_BYTES;
        for change in files.into_values() {
            let path = &change.patch.path;
            if change.gap || !change.checkout {
                result.push(json!({"path":path,"blocked":"Separate file versions. Review individual edits."}));
                continue;
            }
            let (mut row, _) = change.blocks(None)?;
            if self
                .workspace
                .edit_preimage(path, workspace::MAX_REPLACEMENT_FILE_BYTES)
                .as_ref()
                .ok()
                != Some(&change.patch.after)
            {
                row["blocked"] = json!("The file changed outside this chat.");
            }
            let size = serde_json::to_vec(&row)?.len();
            if size > remaining {
                result.push(
                    json!({"path":path,"blocked":"Comparison too large. Review individual edits."}),
                );
            } else {
                remaining -= size;
                result.push(row);
            }
        }
        Ok(json!(result))
    }

    fn request_inverse(
        &self,
        session: &str,
        source: i64,
        ids: &[i64],
    ) -> Result<Option<Plan>, crate::Failure> {
        let task = self.task_list(session, source, None)?;
        let applied = task
            .edits
            .iter()
            .filter(|edit| edit.state == EditState::Applied);
        if task.before.is_some() || !applied.map(|edit| edit.id).eq(ids.iter().copied()) {
            return Ok(None);
        }
        let latest = self
            .ledger
            .latest_applications(session, u16::try_from(ids.len())?)?;
        if latest.len() != ids.len() || !latest.iter().all(|id| ids.contains(id)) {
            return Ok(None);
        }

        let mut files = BTreeMap::new();
        for id in latest {
            let Some(edit) = self.ledger.ordinary_edit(session, id)? else {
                return Ok(None);
            };
            if !self.same_checkout(id)? || !combine_inverse(&mut files, &edit.plan) {
                return Ok(None);
            }
        }
        files.retain(|_, patch| patch.before != patch.after);
        Ok((!files.is_empty()).then(|| Plan::Group(files.into_values().collect())))
    }

    fn inverse(
        &self,
        session: &str,
        target: &UndoTarget,
        base: &Value,
    ) -> Result<Option<Plan>, crate::Failure> {
        match target {
            UndoTarget::Request { source, ids } => self.request_inverse(session, *source, ids),
            UndoTarget::Edit { id, digest } => {
                let Some(edit) = self.ledger.ordinary_edit(session, *id)? else {
                    return Ok(None);
                };
                if edit.state != EditState::Applied
                    || edit.digest != *digest
                    || !self.same_checkout(*id)?
                {
                    return Ok(None);
                }
                Ok(Some(Plan::Group(
                    edit.plan.files().iter().rev().map(reverse).collect(),
                )))
            }
            UndoTarget::File {
                path,
                digest,
                section,
            } => {
                let Some(change) = self.combined(session, base)?.remove(path) else {
                    return Ok(None);
                };
                if change.gap || !change.checkout {
                    return Ok(None);
                }
                let (report, file) = change.blocks(*section)?;
                Ok(file
                    .filter(|_| report["digest"].as_str() == Some(digest))
                    .map(Plan::Single))
            }
        }
    }

    pub(crate) fn undo(
        &self,
        session: &str,
        target: &UndoTarget,
        request: &str,
        mode: WorkspaceMode,
    ) -> Result<Result<Value, &'static str>, crate::Failure> {
        if request.len() != 32 || !request.bytes().all(|c| c.is_ascii_hexdigit()) {
            return Ok(Err(UNAVAILABLE));
        }
        let action = match target {
            UndoTarget::Edit { id, .. } => format!("desktop-undo-edit-{id}-{session}-{request}"),
            UndoTarget::Request { ids, .. } => {
                if !(2..=32).contains(&ids.len()) || ids.iter().any(|id| *id <= 0) {
                    return Ok(Err(UNAVAILABLE));
                }
                let keys = ids.iter().map(i64::to_string).collect::<Vec<_>>().join(".");
                format!("desktop-undo-request-{keys}-{session}-{request}")
            }
            UndoTarget::File { .. } => format!("desktop-undo-file-{session}-{request}"),
        };
        let Some(_lock) = self.try_lock()? else {
            return Ok(Err("Another edit is in progress."));
        };
        self.recover()?;
        if let Some(id) = self.ledger.find_action(&action)? {
            return Ok(Ok(json!({"id":id})));
        }
        let base = self.review_base();
        let Some(plan) = self.inverse(session, target, &base)? else {
            return Ok(Err(CHANGED));
        };
        if !plan
            .files()
            .iter()
            .all(|p| workspace::automatic_write_path(&p.path))
            || !plan.matches_base(&self.workspace).unwrap_or(false)
        {
            return Ok(Err(CHANGED));
        }
        let Some(id) = self.ledger.request_review(&action, session, &plan, &base)? else {
            return Ok(Err(LIMIT));
        };
        if mode == WorkspaceMode::EditFiles
            && plan.files().iter().all(|p| p.after.is_some())
            && self.same_checkout(id)?
        {
            let edit = self.ledger.ordinary_edit(session, id)?.ok_or(UNAVAILABLE)?;
            self.decide_locked(session, &edit, true)?;
        }
        Ok(Ok(json!({"id":id})))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn request_undo_keeps_the_earliest_image_and_refuses_gaps() {
        let image = |s: &str| {
            Some(Image {
                text: s.to_owned(),
                executable: false,
            })
        };
        let change = |path: &str, before: &str, after: &str| {
            Plan::Single(Patch {
                path: path.into(),
                before: image(before),
                after: image(after),
            })
        };
        let mut files = BTreeMap::new();
        assert!(combine_inverse(&mut files, &change("a", "second", "third")));
        assert!(combine_inverse(&mut files, &change("b", "old", "new")));
        assert!(!combine_inverse(
            &mut files,
            &change("a", "first", "external")
        ));
        assert!(combine_inverse(&mut files, &change("a", "first", "second")));
        assert_eq!(files.len(), 2);
        assert_eq!(files["a"].before, image("third"));
        assert_eq!(files["a"].after, image("first"));
    }

    #[test]
    fn a_partial_reversal_preserves_other_blocks_and_line_endings() -> Result<(), crate::Failure> {
        let image = |s: &str| {
            Some(Image {
                text: s.to_owned(),
                executable: true,
            })
        };
        let file = Change {
            patch: Patch {
                path: "script".into(),
                before: image("first\r\nkeep\r\nend"),
                after: image("keep\r\ninserted\r\nend"),
            },
            gap: false,
            checkout: true,
        };
        let (report, left) = file.blocks(Some(0))?;
        assert_eq!(report["blocks"].as_array().map(Vec::len), Some(2));
        assert_eq!(
            left.and_then(|file| file.after),
            image("first\r\nkeep\r\ninserted\r\nend")
        );
        let (_, right) = file.blocks(Some(1))?;
        assert_eq!(right.and_then(|file| file.after), image("keep\r\nend"));
        assert!(file.blocks(Some(2))?.1.is_none());
        Ok(())
    }
}
