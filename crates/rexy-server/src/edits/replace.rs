use crate::workspace::{self, Image, Patch, Workspace};
use serde::Deserialize;
use serde_json::Value;
use std::io;

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct Arguments {
    path: String,
    revision: String,
    expected_text: String,
    replacement: String,
    #[serde(rename = "preview")]
    _preview: Option<bool>,
}

impl Arguments {
    pub(super) fn parse(value: &Value) -> Result<Self, &'static str> {
        let args: Self =
            serde_json::from_value(value.clone()).map_err(|_| "invalid_replace_arguments")?;
        if !workspace::valid_path(&args.path)
            || args.path.chars().any(crate::review_character_is_hidden)
            || args.revision.len() != 64
            || !args
                .revision
                .bytes()
                .all(|byte| byte.is_ascii_digit() || (b'a'..=b'f').contains(&byte))
            || args.expected_text.is_empty()
            || !workspace::valid_text(&args.expected_text)
            || !workspace::valid_text(&args.replacement)
            || args.expected_text.len() + args.replacement.len() > workspace::MAX_EDIT_BYTES
        {
            return Err("invalid_replace_arguments");
        }
        Ok(args)
    }

    pub(super) fn patch(self, workspace: &Workspace) -> Result<Patch, &'static str> {
        let before = workspace
            .replacement_image(&self.path)
            .map_err(|error| {
                if error.kind() == io::ErrorKind::InvalidData {
                    "edit_file_too_large"
                } else {
                    "edit_file_unavailable"
                }
            })?
            .ok_or("edit_file_unavailable")?;
        if workspace::text_revision(&before.text) != self.revision {
            return Err("edit_revision_changed");
        }
        let start = before
            .text
            .find(&self.expected_text)
            .ok_or("edit_text_not_found")?;
        // Start the next search one character later so overlapping matches count.
        let width = self
            .expected_text
            .chars()
            .next()
            .ok_or("invalid_replace_arguments")?
            .len_utf8();
        if before.text[start + width..].contains(&self.expected_text) {
            return Err("edit_text_ambiguous");
        }
        if self.expected_text == self.replacement {
            return Err("edit_has_no_change");
        }
        if before.text.len() - self.expected_text.len() + self.replacement.len()
            > workspace::MAX_REPLACEMENT_FILE_BYTES
        {
            return Err("edit_file_too_large");
        }
        let mut text = before.text.clone();
        text.replace_range(start..start + self.expected_text.len(), &self.replacement);
        let after = Image {
            text,
            executable: before.executable,
        };
        Ok(Patch {
            path: self.path,
            before: Some(before),
            after: Some(after),
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::edits::{stage_edit, Edits};
    use rexy_protocol::EditState;
    use serde_json::json;
    use std::{fs, sync::Arc};

    fn arguments(original: &str, expected: &str, replacement: &str) -> Value {
        json!({
            "path":"file.txt","revision":workspace::text_revision(original),
            "expected_text":expected,"replacement":replacement
        })
    }

    #[test]
    fn checks_revision_and_exact_match_before_staging() -> Result<(), crate::Failure> {
        let root = tempfile::tempdir()?;
        let workspace = Workspace::open(root.path())?;
        let original = "aaa\r\nDeuxième ligne\r\n";
        fs::write(root.path().join("file.txt"), original)?;
        for (revision, expected, replacement, error) in [
            ("old contents", "aaa", "b", "edit_revision_changed"),
            (original, "missing", "b", "edit_text_not_found"),
            (original, "aa", "b", "edit_text_ambiguous"),
            (original, "aaa", "aaa", "edit_has_no_change"),
        ] {
            let result =
                Arguments::parse(&arguments(revision, expected, replacement))?.patch(&workspace);
            assert!(result.is_err_and(|actual| actual == error));
        }
        let patch = Arguments::parse(&arguments(original, "Deuxième", ""))?.patch(&workspace)?;
        assert_eq!(
            patch.after.ok_or("Missing replacement")?.text,
            "aaa\r\n ligne\r\n"
        );
        Ok(())
    }

    #[test]
    fn checks_input_and_file_size_boundaries() -> Result<(), crate::Failure> {
        let root = tempfile::tempdir()?;
        let path = root.path().join("file.txt");
        let workspace = Workspace::open(root.path())?;
        let original = format!("x{}", "a".repeat(workspace::MAX_REPLACEMENT_FILE_BYTES - 1));
        fs::write(&path, &original)?;
        assert!(Arguments::parse(&arguments(&original, "x", "y"))?
            .patch(&workspace)
            .is_ok());
        assert!(Arguments::parse(&arguments(&original, "x", "yy"))?
            .patch(&workspace)
            .is_err_and(|error| error == "edit_file_too_large"));
        fs::write(&path, format!("{original}a"))?;
        assert!(Arguments::parse(&arguments(&original, "x", "y"))?
            .patch(&workspace)
            .is_err_and(|error| error == "edit_file_too_large"));

        let limit = workspace::MAX_EDIT_BYTES;
        assert!(Arguments::parse(&arguments(&original, "x", &"a".repeat(limit - 1))).is_ok());
        assert!(Arguments::parse(&arguments(&original, "x", &"a".repeat(limit))).is_err());
        Ok(())
    }

    #[test]
    fn preview_and_review_use_the_same_targeted_change() -> Result<(), crate::Failure> {
        let root = tempfile::tempdir()?;
        let project = root.path().join("project");
        fs::create_dir(&project)?;
        let file = project.join("file.txt");
        let original = format!("old\n{}", "untouched.\n".repeat(2000));
        let expected = original.replacen("old", "new", 1);
        fs::write(&file, &original)?;
        let workspace = Arc::new(Workspace::open(&project)?);
        let database = root.path().join("workspace-fixture.sqlite3");
        let edits = Edits::open(&database, workspace.clone())?;
        let patch = Arguments::parse(&arguments(&original, "old", "new"))?.patch(&workspace)?;
        let id = edits
            .ledger
            .request("action", "session", &patch)?
            .ok_or("Missing edit")?;
        let snapshot = workspace.stage(&|| false)?;
        stage_edit(&database, "session", Some(id), &snapshot)?;
        assert_eq!(
            fs::read(snapshot.path().join("file.txt"))?,
            expected.as_bytes()
        );
        assert_eq!(fs::read(&file)?, original.as_bytes());

        let rejected = edits
            .ledger
            .request("reject-action", "session", &patch)?
            .ok_or("Missing edit")?;
        let review = edits
            .ledger
            .get("session", rejected)?
            .ok_or("Missing review")?;
        assert!(edits.decide("session", rejected, &review.digest, false)?);
        assert_eq!(
            edits
                .list("session")?
                .iter()
                .find(|edit| edit.id == rejected)
                .map(|edit| edit.state),
            Some(EditState::Rejected)
        );
        assert_eq!(fs::read(&file)?, original.as_bytes());

        let concurrent = format!("{original}a concurrent update\n");
        fs::write(&file, &concurrent)?;
        let review = edits.ledger.get("session", id)?.ok_or("Missing review")?;
        assert!(edits.decide("session", id, &review.digest, true)?);
        assert_eq!(
            edits
                .list("session")?
                .iter()
                .find(|edit| edit.id == id)
                .map(|edit| edit.state),
            Some(EditState::Stale)
        );
        assert_eq!(fs::read(&file)?, concurrent.as_bytes());
        Ok(())
    }
}
