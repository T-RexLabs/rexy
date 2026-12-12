use crate::workspace::{self, Image, Patch, Workspace};
use serde::Deserialize;
use serde_json::Value;
use std::io;

/// The most replacements one call may carry.
pub(super) const MAX_ENTRIES: usize = 32;

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Raw {
    path: String,
    revision: String,
    expected_text: Option<String>,
    replacement: Option<String>,
    edits: Option<Vec<Entry>>,
    #[serde(rename = "preview")]
    _preview: Option<bool>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Entry {
    expected_text: String,
    replacement: String,
}

pub(super) struct Arguments {
    path: String,
    revision: String,
    entries: Vec<Entry>,
    /// The call used the single `expected_text` form, whose diagnostics carry no index.
    single_form: bool,
}

/// Why one entry of a replacement call was refused.
#[derive(Clone, Copy)]
enum EntryFailure {
    Invalid,
    NotFound,
    Ambiguous,
    NoChange,
}

macro_rules! entry_table {
    ($prefix:literal) => {
        entry_table!($prefix; 0 1 2 3 4 5 6 7 8 9 10 11 12 13 14 15 16 17 18 19 20 21 22 23 24 25 26 27 28 29 30 31)
    };
    ($prefix:literal; $($index:literal)*) => { [$(concat!($prefix, $index)),*] };
}

const INVALID_CODES: [&str; MAX_ENTRIES] = entry_table!("invalid_replace_entry_");
const NOT_FOUND_CODES: [&str; MAX_ENTRIES] = entry_table!("edit_text_not_found_entry_");
const AMBIGUOUS_CODES: [&str; MAX_ENTRIES] = entry_table!("edit_text_ambiguous_entry_");
const NO_CHANGE_CODES: [&str; MAX_ENTRIES] = entry_table!("edit_has_no_change_entry_");

/// Finds the only occurrence of `expected`, counting overlapping matches.
fn unique_match(text: &str, expected: &str) -> Result<usize, EntryFailure> {
    let start = text.find(expected).ok_or(EntryFailure::NotFound)?;
    // Start the next search one character later so overlapping matches count.
    let width = expected
        .chars()
        .next()
        .ok_or(EntryFailure::Invalid)?
        .len_utf8();
    if text[start + width..].contains(expected) {
        return Err(EntryFailure::Ambiguous);
    }
    Ok(start)
}

fn valid_revision(revision: &str) -> bool {
    revision.len() == 64
        && revision
            .bytes()
            .all(|byte| byte.is_ascii_digit() || (b'a'..=b'f').contains(&byte))
}

impl Arguments {
    pub(super) fn parse(value: &Value) -> Result<Self, &'static str> {
        let raw: Raw =
            serde_json::from_value(value.clone()).map_err(|_| "invalid_replace_arguments")?;
        let (entries, single_form) = match (raw.expected_text, raw.replacement, raw.edits) {
            (Some(expected_text), Some(replacement), None) => (
                vec![Entry {
                    expected_text,
                    replacement,
                }],
                true,
            ),
            (None, None, Some(edits)) if !edits.is_empty() && edits.len() <= MAX_ENTRIES => {
                (edits, false)
            }
            _ => return Err("invalid_replace_arguments"),
        };
        let args = Self {
            path: raw.path,
            revision: raw.revision,
            entries,
            single_form,
        };
        args.check()?;
        Ok(args)
    }

    /// Names the failing entry in a static diagnostic, or the plain code for the single form.
    fn diagnostic(&self, failure: EntryFailure, index: usize) -> &'static str {
        if self.single_form {
            return match failure {
                EntryFailure::Invalid => "invalid_replace_arguments",
                EntryFailure::NotFound => "edit_text_not_found",
                EntryFailure::Ambiguous => "edit_text_ambiguous",
                EntryFailure::NoChange => "edit_has_no_change",
            };
        }
        let table = match failure {
            EntryFailure::Invalid => &INVALID_CODES,
            EntryFailure::NotFound => &NOT_FOUND_CODES,
            EntryFailure::Ambiguous => &AMBIGUOUS_CODES,
            EntryFailure::NoChange => &NO_CHANGE_CODES,
        };
        table
            .get(index)
            .copied()
            .unwrap_or("invalid_replace_arguments")
    }

    fn check(&self) -> Result<(), &'static str> {
        if !workspace::valid_path(&self.path)
            || self.path.chars().any(crate::review_character_is_hidden)
        {
            return Err("invalid_replace_arguments");
        }
        if !valid_revision(&self.revision) {
            return Err("invalid_revision_use_64_lowercase_hex_from_workspace.read");
        }
        let mut total = 0;
        for (index, entry) in self.entries.iter().enumerate() {
            if entry.expected_text.is_empty()
                || !workspace::valid_text(&entry.expected_text)
                || !workspace::valid_text(&entry.replacement)
            {
                return Err(self.diagnostic(EntryFailure::Invalid, index));
            }
            total += entry.expected_text.len() + entry.replacement.len();
        }
        if total > workspace::MAX_EDIT_BYTES {
            return Err("invalid_replace_arguments");
        }
        Ok(())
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
        let text = self.apply(&before.text)?;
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

    /// Applies every entry in order to the evolving text, or fails naming the entry.
    fn apply(&self, original: &str) -> Result<String, &'static str> {
        let mut text = original.to_owned();
        for (index, entry) in self.entries.iter().enumerate() {
            let start = unique_match(&text, &entry.expected_text)
                .map_err(|failure| self.diagnostic(failure, index))?;
            if entry.expected_text == entry.replacement {
                return Err(self.diagnostic(EntryFailure::NoChange, index));
            }
            if text.len() - entry.expected_text.len() + entry.replacement.len()
                > workspace::MAX_REPLACEMENT_FILE_BYTES
            {
                return Err("edit_file_too_large");
            }
            text.replace_range(start..start + entry.expected_text.len(), &entry.replacement);
        }
        if text == original {
            return Err("edit_has_no_change");
        }
        Ok(text)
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
    fn malformed_revision_requests_the_complete_lowercase_hex_revision() {
        for revision in ["a".repeat(57), "G".repeat(64), "A".repeat(64)] {
            let mut call = arguments("old", "old", "new");
            call["revision"] = json!(revision);
            assert_eq!(
                Arguments::parse(&call).err(),
                Some("invalid_revision_use_64_lowercase_hex_from_workspace.read")
            );
        }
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
    fn applies_three_replacements_atomically_and_names_the_failing_entry(
    ) -> Result<(), crate::Failure> {
        let root = tempfile::tempdir()?;
        let workspace = Workspace::open(root.path())?;
        let original = "alpha\nbeta\ngamma\nbeta\n";
        fs::write(root.path().join("file.txt"), original)?;
        let call = |edits: Value| json!({"path":"file.txt","revision":workspace::text_revision(original),"edits":edits});

        let patch = Arguments::parse(&call(json!([
            {"expected_text":"alpha","replacement":"one"},
            {"expected_text":"gamma","replacement":"three"},
            {"expected_text":"one\nbeta","replacement":"one\ntwo"},
        ])))?
        .patch(&workspace)?;
        assert_eq!(
            patch.after.ok_or("Missing replacement")?.text,
            "one\ntwo\nthree\nbeta\n"
        );

        for (edits, error) in [
            (
                json!([
                    {"expected_text":"alpha","replacement":"one"},
                    {"expected_text":"gamma","replacement":"three"},
                    {"expected_text":"beta","replacement":"two"},
                ]),
                "edit_text_ambiguous_entry_2",
            ),
            (
                json!([
                    {"expected_text":"alpha","replacement":"one"},
                    {"expected_text":"alpha","replacement":"two"},
                ]),
                "edit_text_not_found_entry_1",
            ),
            (
                json!([{"expected_text":"alpha","replacement":"alpha"}]),
                "edit_has_no_change_entry_0",
            ),
        ] {
            let result = Arguments::parse(&call(edits))?.patch(&workspace);
            assert!(result.is_err_and(|actual| actual == error));
        }
        assert_eq!(fs::read_to_string(root.path().join("file.txt"))?, original);
        Ok(())
    }

    #[test]
    fn rejects_mixed_empty_and_oversized_edit_lists() {
        let entry = json!({"expected_text":"a","replacement":"b"});
        let revision = workspace::text_revision("a");
        for edits in [
            json!([]),
            Value::Array(vec![entry.clone(); MAX_ENTRIES + 1]),
            json!([{"expected_text":"","replacement":"b"}]),
            json!([{"expected_text":"a","replacement":"b".repeat(workspace::MAX_EDIT_BYTES)}]),
        ] {
            let value = json!({"path":"file.txt","revision":revision,"edits":edits});
            assert!(Arguments::parse(&value).is_err());
        }
        let mixed = json!({
            "path":"file.txt","revision":revision,
            "expected_text":"a","replacement":"b","edits":[entry.clone()]
        });
        assert!(Arguments::parse(&mixed).is_err());
        let full = json!({
            "path":"file.txt","revision":revision,
            "edits":vec![entry; MAX_ENTRIES]
        });
        assert!(Arguments::parse(&full).is_ok());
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
