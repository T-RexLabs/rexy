use super::Plan;
use crate::workspace::{self, Image, Patch, Workspace};
use serde::Deserialize;
use serde_json::{json, Value};
use std::collections::{BTreeMap, BTreeSet};

const INVALID: &str = "invalid_patch";
const MAX_FILES: usize = 8;
const MAX_PATCH_BYTES: usize = 16 * 1024;
const BEGIN: &str = "*** Begin Patch";
const END: &str = "*** End Patch";
const EOF: &str = "*** End of File";

pub(super) const DESCRIPTION: &str = "Apply related changes in one workspace patch. Use *** Begin Patch and *** End Patch, *** Update File: PATH with @@ hunks (use space for context, - to remove, + to add), *** Add File: PATH with + lines, or *** Delete File: PATH. Pass current revisions from workspace.read or workspace.search with context for every existing target. Every target is checked before any write. Set preview=true to review the full patch first or preview=false to apply it in Work mode. Paths are workspace-relative. Rename by adding and deleting files; parent directories must exist.";

pub(super) fn schema() -> Value {
    json!({
        "type":"object", "additionalProperties":false,
        "required":["patch","revisions","preview"],
        "properties":{
            "patch":{"type":"string"},
            "revisions":{"type":"object","additionalProperties":{"type":"string","pattern":"^[0-9a-f]{64}$"}},
            "preview":{"type":"boolean"}
        }
    })
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct Arguments {
    patch: String,
    revisions: BTreeMap<String, String>,
    preview: bool,
}

impl Arguments {
    pub(super) fn parse(value: &Value) -> Result<Self, &'static str> {
        let args: Self = serde_json::from_value(value.clone()).map_err(|_| INVALID)?;
        if args.patch.len() > MAX_PATCH_BYTES
            || !workspace::valid_text(&args.patch)
            || args.revisions.len() > MAX_FILES
            || args.revisions.values().any(|digest| {
                digest.len() != 64
                    || !digest
                        .bytes()
                        .all(|byte| matches!(byte, b'0'..=b'9' | b'a'..=b'f'))
            })
        {
            return Err(INVALID);
        }
        Ok(args)
    }

    pub(super) fn plan(self, workspace: &Workspace) -> Result<Plan, &'static str> {
        let mut lines = self.patch.lines().peekable();
        if lines.next() != Some(BEGIN) {
            return Err(INVALID);
        }
        let mut revisions = self.revisions;
        let mut seen = BTreeSet::new();
        let mut files = Vec::new();
        loop {
            let header = lines.next().ok_or(INVALID)?;
            if header == END {
                break;
            }
            let (operation, path) = operation(header)?;
            if files.len() == MAX_FILES || !seen.insert(path.to_uppercase()) {
                return Err(INVALID);
            }
            if !self.preview && !workspace::automatic_write_path(path) {
                return Err("edit_path_protected");
            }
            let mut body = Vec::new();
            while let Some(&line) = lines.peek() {
                if line.starts_with("*** ") && line != EOF {
                    break;
                }
                body.push(line);
                lines.next();
            }
            let revision = revisions.remove(path);
            files.push(operation.prepare(workspace, path, &body, revision.as_deref())?);
        }
        if lines.next().is_some() || files.is_empty() || !revisions.is_empty() {
            return Err(INVALID);
        }
        Ok(Plan::Group(files))
    }
}

enum Operation {
    Update,
    Add,
    Delete,
}

fn operation(header: &str) -> Result<(Operation, &str), &'static str> {
    let (label, path) = header.split_once(": ").ok_or(INVALID)?;
    if !workspace::valid_path(path) || path.chars().any(crate::review_character_is_hidden) {
        return Err(INVALID);
    }
    let operation = match label {
        "*** Update File" => Operation::Update,
        "*** Add File" => Operation::Add,
        "*** Delete File" => Operation::Delete,
        _ => return Err(INVALID),
    };
    Ok((operation, path))
}

impl Operation {
    fn prepare(
        &self,
        workspace: &Workspace,
        path: &str,
        body: &[&str],
        revision: Option<&str>,
    ) -> Result<Patch, &'static str> {
        let before = workspace
            .replacement_image(path)
            .map_err(|_| "edit_file_unavailable")?;
        let current = before
            .as_ref()
            .map(|file| workspace::text_revision(&file.text));
        if revision != current.as_deref() {
            return Err("edit_revision_changed");
        }
        let after = match (self, &before) {
            (Self::Update, Some(file)) => Some(Image {
                text: update(&file.text, body)?,
                executable: file.executable,
            }),
            (Self::Add, None) => Some(Image {
                text: add(body)?,
                executable: false,
            }),
            (Self::Delete, Some(_)) if body.is_empty() => None,
            _ => return Err(INVALID),
        };
        if after == before {
            return Err("edit_has_no_change");
        }
        if after
            .as_ref()
            .is_some_and(|file| file.text.len() > workspace::MAX_REPLACEMENT_FILE_BYTES)
        {
            return Err("edit_file_too_large");
        }
        Ok(Patch {
            path: path.into(),
            before,
            after,
        })
    }
}

fn add(lines: &[&str]) -> Result<String, &'static str> {
    let mut text = String::new();
    for line in lines {
        text.push_str(line.strip_prefix('+').ok_or(INVALID)?);
        text.push('\n');
    }
    Ok(text)
}

fn update(original: &str, body: &[&str]) -> Result<String, &'static str> {
    let lines: Vec<_> = original.split_inclusive('\n').collect();
    let newline = if original.contains("\r\n") {
        "\r\n"
    } else {
        "\n"
    };
    let mut output = String::new();
    let mut cursor = 0;
    let mut hunks = body.split(|line| line.starts_with("@@"));
    if body.is_empty() || hunks.next() != Some(&[]) {
        return Err(INVALID);
    }
    let headers = body.iter().filter(|line| line.starts_with("@@"));
    for (header, hunk) in headers.zip(hunks) {
        let anchor = header
            .strip_prefix("@@ ")
            .or_else(|| (*header == "@@").then_some(""))
            .ok_or(INVALID)?;
        let (hunk, eof) = hunk
            .strip_suffix(&[EOF])
            .map_or((hunk, false), |items| (items, true));
        let marks = Hunk::parse(hunk)?;
        let start = marks.locate(&lines, cursor, anchor, eof)?;
        output.extend(lines[cursor..start].iter().copied());
        cursor = start;
        marks.apply(&lines, &mut cursor, &mut output, newline);
    }
    output.extend(lines[cursor..].iter().copied());
    if !original.is_empty() && !original.ends_with('\n') && output.ends_with('\n') {
        output.truncate(output.len() - if output.ends_with("\r\n") { 2 } else { 1 });
    }
    Ok(output)
}

struct Hunk<'a> {
    lines: Vec<(u8, &'a str)>,
    before: Vec<&'a str>,
}

impl<'a> Hunk<'a> {
    fn parse(lines: &[&'a str]) -> Result<Self, &'static str> {
        let mut hunk = Self {
            lines: Vec::new(),
            before: Vec::new(),
        };
        for line in lines {
            let Some(&kind) = line.as_bytes().first() else {
                return Err(INVALID);
            };
            if !matches!(kind, b' ' | b'+' | b'-') {
                return Err(INVALID);
            }
            let text = &line[1..];
            hunk.lines.push((kind, text));
            if kind != b'+' {
                hunk.before.push(text);
            }
        }
        if !hunk.lines.iter().any(|(kind, _)| *kind != b' ') {
            return Err(INVALID);
        }
        Ok(hunk)
    }

    fn locate(
        &self,
        lines: &[&str],
        cursor: usize,
        anchor: &str,
        eof: bool,
    ) -> Result<usize, &'static str> {
        let first = if anchor.is_empty() {
            cursor
        } else {
            let mut hits =
                (cursor..lines.len()).filter(|&i| plain_line(lines[i]).trim() == anchor.trim());
            let found = hits.next().ok_or("edit_text_not_found")?;
            if hits.next().is_some() {
                return Err("edit_text_ambiguous");
            }
            found
        };
        let last = lines
            .len()
            .checked_sub(self.before.len())
            .ok_or("edit_text_not_found")?;
        if self.before.is_empty() {
            return if eof && first <= last {
                Ok(last)
            } else if lines.is_empty() {
                Ok(0)
            } else {
                Err(INVALID)
            };
        }
        let mut hits = (first..=last).filter(|&i| {
            (!eof || i == last)
                && lines[i..i + self.before.len()]
                    .iter()
                    .map(|line| plain_line(line))
                    .eq(self.before.iter().copied())
        });
        let start = hits.next().ok_or("edit_text_not_found")?;
        if hits.next().is_some() {
            return Err("edit_text_ambiguous");
        }
        Ok(start)
    }

    fn apply(&self, source: &[&str], cursor: &mut usize, output: &mut String, newline: &str) {
        for &(kind, text) in &self.lines {
            match kind {
                b' ' => {
                    output.push_str(source[*cursor]);
                    *cursor += 1;
                }
                b'-' => *cursor += 1,
                _ => {
                    if !output.is_empty() && !output.ends_with('\n') {
                        output.push_str(newline);
                    }
                    output.push_str(text);
                    output.push_str(newline);
                }
            }
        }
    }
}

fn plain_line(line: &str) -> &str {
    line.strip_suffix("\r\n")
        .or_else(|| line.strip_suffix('\n'))
        .unwrap_or(line)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::edits::Edits;
    use rexy_protocol::EditState;
    use std::{fs, sync::Arc};

    #[test]
    fn patch_review_checks_all_preimages_before_writing() -> Result<(), crate::Failure> {
        let root = tempfile::tempdir()?;
        let project = root.path().join("project");
        fs::create_dir(&project)?;
        fs::write(project.join("dispatch.rs"), "old\n")?;
        fs::write(project.join("actions.rs"), "old\n")?;
        let workspace = Arc::new(Workspace::open(&project)?);
        let database = root.path().join("session.sqlite3");
        let edits = Edits::open(&database, workspace.clone())?;
        let patch = "*** Begin Patch\n*** Update File: dispatch.rs\n@@\n-old\n+new\n*** Delete File: actions.rs\n*** Add File: view.rs\n+new\n*** End Patch";
        let arguments = json!({
            "patch": patch, "preview": true,
            "revisions": {"dispatch.rs":workspace::text_revision("old\n"),"actions.rs":workspace::text_revision("old\n")}
        });
        let plan = Arguments::parse(&arguments)?.plan(&workspace)?;
        let id = edits
            .ledger
            .request_plan("action", "session", &plan)?
            .ok_or("Missing edit")?;
        let pending = edits
            .ledger
            .get("session", id)?
            .ok_or("Missing pending edit")?;
        let diff = edits.diff("session", id)?.ok_or("Missing diff")?;
        assert!(
            diff.contains("dispatch.rs") && diff.contains("actions.rs") && diff.contains("view.rs")
        );
        assert!(!project.join("view.rs").exists());
        fs::write(project.join("actions.rs"), "concurrent\n")?;
        assert!(edits.decide("session", id, &pending.digest, true)?);
        assert_eq!(edits.list("session")?[0].state, EditState::Stale);
        assert_eq!(fs::read_to_string(project.join("dispatch.rs"))?, "old\n");
        assert_eq!(
            fs::read_to_string(project.join("actions.rs"))?,
            "concurrent\n"
        );
        assert!(!project.join("view.rs").exists());

        fs::write(project.join("actions.rs"), "old\n")?;
        let id = edits
            .ledger
            .request_plan("retry", "session", &plan)?
            .ok_or("Missing edit")?;
        let pending = edits
            .ledger
            .get("session", id)?
            .ok_or("Missing pending edit")?;
        assert!(edits.decide("session", id, &pending.digest, true)?);
        assert_eq!(edits.list("session")?[0].state, EditState::Applied);
        assert_eq!(fs::read_to_string(project.join("dispatch.rs"))?, "new\n");
        assert_eq!(fs::read_to_string(project.join("view.rs"))?, "new\n");
        assert!(!project.join("actions.rs").exists());
        Ok(())
    }

    #[test]
    fn update_rejects_ambiguous_context_and_preserves_line_endings() -> Result<(), crate::Failure> {
        assert_eq!(
            update("old\nold\n", &["@@", "-old", "+new"]),
            Err("edit_text_ambiguous")
        );
        assert_eq!(
            update(
                "fn x() {\r\nold\r\n}\r\ntail",
                &["@@ fn x() {", "-old", "+new", "@@", "-tail", "+end",]
            )?,
            "fn x() {\r\nnew\r\n}\r\nend"
        );
        Ok(())
    }

    #[test]
    fn interrupted_patch_recovers_the_lifted_file_without_reapplying_completed_files(
    ) -> Result<(), crate::Failure> {
        let root = tempfile::tempdir()?;
        let project = root.path().join("project");
        fs::create_dir(&project)?;
        for path in ["one", "two"] {
            fs::write(project.join(path), "old\n")?;
        }
        let workspace = Arc::new(Workspace::open(&project)?);
        let database = root.path().join("session.sqlite3");
        let edits = Edits::open(&database, workspace.clone())?;
        let revision = workspace::text_revision("old\n");
        let plan = Arguments::parse(&json!({
            "patch":"*** Begin Patch\n*** Update File: one\n@@\n-old\n+new\n*** Update File: two\n@@\n-old\n+new\n*** End Patch",
            "revisions":{"one":revision,"two":revision},
            "preview":true,
        }))?.plan(&workspace)?;
        let id = edits
            .ledger
            .request_plan("action", "session", &plan)?
            .ok_or("Missing edit")?;
        let pending = edits
            .ledger
            .get("session", id)?
            .ok_or("Missing pending edit")?;
        assert_eq!(
            edits.ledger.decide("session", id, &pending.digest, true)?,
            Some(true)
        );
        let ticket = edits.ledger.ticket(&pending);
        assert_eq!(
            workspace.apply(&plan.files()[0], &format!("{ticket}-0"))?,
            crate::workspace::Apply::Applied
        );
        let journal = project.join(format!("{ticket}-1"));
        fs::create_dir(&journal)?;
        fs::rename(project.join("two"), journal.join("before"))?;
        drop(edits);

        let reopened = Edits::open(&database, workspace)?;
        let result = &reopened.list("session")?[0];
        assert_eq!(result.state, EditState::Interrupted);
        assert!(result
            .detail
            .as_ref()
            .is_some_and(|detail| detail.contains("Inspect one")));
        assert!(reopened.decide("session", id, &pending.digest, true)?);
        assert_eq!(fs::read_to_string(project.join("one"))?, "new\n");
        assert_eq!(fs::read_to_string(project.join("two"))?, "old\n");
        assert!(!journal.exists());
        Ok(())
    }
}
