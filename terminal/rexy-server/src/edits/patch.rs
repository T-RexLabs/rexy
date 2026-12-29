use super::Plan;
use crate::workspace::{self, Image, Patch, Workspace};
use serde::Deserialize;
use serde_json::{json, Value};
use std::collections::{BTreeMap, BTreeSet};

const INVALID: &str = "invalid_patch";
const SIZE_LIMIT: &str = "patch_exceeds_16384_bytes_split_into_smaller_patches";
const FILE_LIMIT: &str = "patch_exceeds_8_files_split_into_smaller_patches";
pub(super) const MAX_FILES: usize = 8;
const MAX_PATCH_BYTES: usize = 16 * 1024;
const MISSING_ANCHOR: [&str; 32] = indexed_codes!("patch_anchor_must_match_a_full_line_hunk_");
const AMBIGUOUS_ANCHOR: [&str; 32] = indexed_codes!("patch_anchor_not_unique_hunk_");
const AMBIGUOUS: [&str; 32] = indexed_codes!("edit_text_ambiguous_hunk_");
const NOT_FOUND: [&str; 32] = indexed_codes!("edit_text_not_found_hunk_");
const CONTEXT_ONLY: [&str; 32] = indexed_codes!("patch_needs_addition_or_removal_in_hunk_");
const BAD_PREFIX: [&str; 32] =
    indexed_codes!("patch_prefix_each_line_with_space_plus_or_minus_in_hunk_");
const BEGIN: &str = "*** Begin Patch";
const END: &str = "*** End Patch";
const EOF: &str = "*** End of File";

pub(super) const DESCRIPTION: &str = "Apply a small coherent workspace patch. Maximum 16,384 UTF-8 bytes total and eight files; split larger work into separately applicable patches, preferably one file or a small related group. Do not generate an entire application in one patch. Use *** Begin Patch and *** End Patch, *** Update File: PATH with @@ hunks (use space for context, - to remove, + to add), *** Add File: PATH with + lines, or *** Delete File: PATH. Each hunk must change at least one line and match exactly once. Use @@ followed by a space and a unique anchor on the same line instead of a separate context-only hunk. For an insertion in a nonempty file, include a space-prefixed neighboring line in the hunk body or append with *** End of File. An anchor must match one complete line after trimming whitespace. It only narrows the search. If it fails, reread the target and use exact context with a bare @@. For ambiguous or missing matches, hunk indexes start at zero and count @@ headers across all files. Pass current revisions from workspace.read or workspace.search with context for every existing target. Every target is checked before any write. Set preview=true to review the full patch first or preview=false to apply it in Work mode. Paths are workspace-relative. Rename by adding and deleting files; missing parent directories are created when new files are applied.";

pub(super) fn schema() -> Value {
    json!({
        "type":"object", "additionalProperties":false,
        "required":["patch","revisions","preview"],
        "properties":{
            "patch":{"type":"string","maxLength":MAX_PATCH_BYTES,"description":"Maximum 16,384 UTF-8 bytes including headers, at most eight files. Split larger work into small independent patches."},
            "revisions":{"type":"object","maxProperties":MAX_FILES,"additionalProperties":{"type":"string","pattern":"^[0-9a-f]{64}$"}},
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
        if args.patch.len() > MAX_PATCH_BYTES {
            return Err(SIZE_LIMIT);
        }
        if args.revisions.len() > MAX_FILES {
            return Err(FILE_LIMIT);
        }
        // Count actual file headers before preparation, including new files without revisions.
        if args
            .patch
            .lines()
            .filter(|line| {
                line.starts_with("*** Add File: ")
                    || line.starts_with("*** Update File: ")
                    || line.starts_with("*** Delete File: ")
            })
            .count()
            > MAX_FILES
        {
            return Err(FILE_LIMIT);
        }
        if !workspace::valid_text(&args.patch) {
            return Err(INVALID);
        }
        if args
            .revisions
            .values()
            .any(|digest| !super::valid_revision(digest))
        {
            return Err(super::INVALID_REVISION);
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
        let mut first_hunk = 0;
        loop {
            let header = lines.next().ok_or(INVALID)?;
            if header == END {
                break;
            }
            let (operation, path) = operation(header)?;
            let key = path.to_uppercase();
            if files.len() == MAX_FILES
                || seen
                    .iter()
                    .any(|prior: &String| ancestor(prior, &key) || ancestor(&key, prior))
                || !seen.insert(key)
            {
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
            files.push(operation.prepare(
                workspace,
                path,
                &body,
                revision.as_deref(),
                first_hunk,
            )?);
            first_hunk += body.iter().filter(|line| line.starts_with("@@")).count();
        }
        if lines.next().is_some() || files.is_empty() || !revisions.is_empty() {
            return Err(INVALID);
        }
        Ok(Plan::Group(files))
    }

    pub(super) fn private_plan(mut self, workspace: &Workspace) -> Result<Plan, &'static str> {
        // A private proposal is still a write candidate, never a preview of a protected path.
        self.preview = false;
        self.plan(workspace)
    }
}

fn ancestor(parent: &str, child: &str) -> bool {
    child
        .strip_prefix(parent)
        .is_some_and(|suffix| suffix.starts_with('/'))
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
        first_hunk: usize,
    ) -> Result<Patch, &'static str> {
        let before = workspace
            .edit_preimage(path, workspace::MAX_REPLACEMENT_FILE_BYTES)
            .map_err(|_| "edit_file_unavailable")?;
        let current = before
            .as_ref()
            .map(|file| workspace::text_revision(&file.text));
        if revision != current.as_deref() {
            return Err("edit_revision_changed");
        }
        let after = match (self, &before) {
            (Self::Update, Some(file)) => Some(Image {
                text: update(&file.text, body, first_hunk)?,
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

fn update(original: &str, body: &[&str], first_hunk: usize) -> Result<String, &'static str> {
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
    for (index, (header, hunk)) in headers.zip(hunks).enumerate() {
        let anchor = header
            .strip_prefix("@@ ")
            .or_else(|| (*header == "@@").then_some(""))
            .ok_or(INVALID)?;
        let (hunk, eof) = hunk
            .strip_suffix(&[EOF])
            .map_or((hunk, false), |items| (items, true));
        let marks = Hunk::parse(hunk, first_hunk + index)?;
        let start = marks.locate(&lines, cursor, anchor, eof).map_err(|code| {
            let position = first_hunk + index;
            match code {
                "patch_anchor_missing" => MISSING_ANCHOR.get(position).copied().unwrap_or(code),
                "patch_anchor_ambiguous" => AMBIGUOUS_ANCHOR.get(position).copied().unwrap_or(code),
                "edit_text_ambiguous" => AMBIGUOUS.get(position).copied().unwrap_or(code),
                "edit_text_not_found" => NOT_FOUND.get(position).copied().unwrap_or(code),
                _ => code,
            }
        })?;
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
    fn parse(lines: &[&'a str], index: usize) -> Result<Self, &'static str> {
        let mut hunk = Self {
            lines: Vec::new(),
            before: Vec::new(),
        };
        for line in lines {
            let Some(&kind @ (b' ' | b'+' | b'-')) = line.as_bytes().first() else {
                return Err(BAD_PREFIX
                    .get(index)
                    .copied()
                    .unwrap_or("patch_invalid_line_prefix"));
            };
            let text = &line[1..];
            hunk.lines.push((kind, text));
            if kind != b'+' {
                hunk.before.push(text);
            }
        }
        if !hunk.lines.iter().any(|(kind, _)| *kind != b' ') {
            return Err(CONTEXT_ONLY
                .get(index)
                .copied()
                .unwrap_or("patch_needs_addition_or_removal"));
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
            let found = hits.next().ok_or("patch_anchor_missing")?;
            if hits.next().is_some() {
                return Err("patch_anchor_ambiguous");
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
                Err("patch_insertion_needs_context_line_or_end_of_file")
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
    use std::{fmt::Write as _, fs, sync::Arc};

    #[test]
    fn malformed_patches_identify_the_repair() {
        for size in [62, 70] {
            let input = json!({"patch":"*** Begin Patch\n*** End Patch","preview":false,
                "revisions":{"file":"a".repeat(size)}});
            assert_eq!(
                Arguments::parse(&input).err(),
                Some(super::super::INVALID_REVISION)
            );
        }
        assert_eq!(
            update("first\nlast", &["@@", " first", "@@", "-last", "+end"], 3),
            Err("patch_needs_addition_or_removal_in_hunk_3")
        );
        assert_eq!(update("first", &["@@", "first"], 2), Err(BAD_PREFIX[2]));
        assert_eq!(
            update("first\nlast", &["@@ first", "-last", "+end"], 0).as_deref(),
            Ok("first\nend")
        );
    }

    #[test]
    fn patch_anchor_errors_identify_the_exact_hunk() {
        let original = "first line\nlast\nlast\n";
        assert_eq!(
            update(original, &["@@ first", "-last", "+end"], 1),
            Err(MISSING_ANCHOR[1])
        );
        assert_eq!(
            update(original, &["@@ last", "-last", "+end"], 1),
            Err(AMBIGUOUS_ANCHOR[1])
        );
        assert_eq!(
            update(original, &["@@ first line", "-missing", "+end"], 1),
            Err(NOT_FOUND[1])
        );
    }

    #[test]
    fn anchored_insertions_identify_the_missing_context() {
        let original = "first\nlast\n";
        assert_eq!(
            update(original, &["@@ last", "+added"], 0),
            Err("patch_insertion_needs_context_line_or_end_of_file")
        );
        assert_eq!(
            update(original, &["@@ last", "+added", " last"], 0).as_deref(),
            Ok("first\nadded\nlast\n")
        );
        assert_eq!(
            update(original, &["@@ last", "+added", EOF], 0).as_deref(),
            Ok("first\nlast\nadded\n")
        );
    }

    #[test]
    fn patch_limits_match_the_advertised_contract() {
        let header = "*** Begin Patch\n*** Add File: test.txt\n+";
        let tail = "\n*** End Patch";
        let size = MAX_PATCH_BYTES - header.len() - tail.len();
        let input = |content: &str| json!({"patch":format!("{header}{content}{tail}"),"revisions":{},"preview":false});
        assert!(Arguments::parse(&input(&"x".repeat(size))).is_ok());
        assert_eq!(
            Arguments::parse(&input(&"x".repeat(size + 1))).err(),
            Some(SIZE_LIMIT)
        );
        assert_eq!(
            Arguments::parse(&input(&"é".repeat(size))).err(),
            Some(SIZE_LIMIT)
        );
        let mut too_many = String::new();
        for index in 0..=MAX_FILES {
            let _ = writeln!(too_many, "*** Add File: file{index}.txt\n+x");
        }
        let arguments = json!({"patch":format!("*** Begin Patch\n{too_many}*** End Patch"),"revisions":{},"preview":false});
        assert_eq!(Arguments::parse(&arguments).err(), Some(FILE_LIMIT));
        assert_eq!(
            schema()["properties"]["patch"]["maxLength"],
            MAX_PATCH_BYTES
        );
    }

    #[test]
    fn nested_creation_is_read_only_until_approval() -> Result<(), crate::Failure> {
        let root = tempfile::tempdir()?;
        let project = root.path().join("project");
        fs::create_dir(&project)?;
        let workspace = Arc::new(Workspace::open(&project)?);
        let edits = Edits::open(&root.path().join("session.sqlite3"), workspace.clone())?;
        let arguments = json!({
            "patch": "*** Begin Patch\n*** Add File: src/module/mod.rs\n+first\n*** Add File: src/module/tests.rs\n+second\n*** End Patch",
            "preview": true, "revisions": {}
        });
        let plan = Arguments::parse(&arguments)?.plan(&workspace)?;
        assert!(!project.join("src").exists());
        let id = edits
            .ledger
            .request_plan("nested", "session", &plan)?
            .ok_or("Missing edit")?;
        let pending = edits
            .ledger
            .get("session", id)?
            .ok_or("Missing pending edit")?;
        assert!(edits.decide("session", id, &pending.digest, true)?);
        assert_eq!(
            fs::read_to_string(project.join("src/module/mod.rs"))?,
            "first\n"
        );
        assert_eq!(
            fs::read_to_string(project.join("src/module/tests.rs"))?,
            "second\n"
        );
        assert_eq!(
            edits
                .ledger
                .get("session", id)?
                .ok_or("Missing edit")?
                .state,
            EditState::Applied
        );
        Ok(())
    }

    #[cfg(unix)]
    #[test]
    fn nested_creation_refuses_an_ancestor_replaced_with_a_symlink() -> Result<(), crate::Failure> {
        let root = tempfile::tempdir()?;
        let project = root.path().join("project");
        let outside = root.path().join("outside");
        fs::create_dir(&project)?;
        fs::create_dir(&outside)?;
        let workspace = Arc::new(Workspace::open(&project)?);
        let edits = Edits::open(&root.path().join("session.sqlite3"), workspace.clone())?;
        let arguments = json!({
            "patch": "*** Begin Patch\n*** Add File: src/module/mod.rs\n+first\n*** End Patch",
            "preview": true, "revisions": {}
        });
        let plan = Arguments::parse(&arguments)?.plan(&workspace)?;
        let id = edits
            .ledger
            .request_plan("nested", "session", &plan)?
            .ok_or("Missing edit")?;
        let pending = edits
            .ledger
            .get("session", id)?
            .ok_or("Missing pending edit")?;
        std::os::unix::fs::symlink(&outside, project.join("src"))?;
        edits.decide("session", id, &pending.digest, true)?;
        assert_ne!(
            edits
                .ledger
                .get("session", id)?
                .ok_or("Missing edit")?
                .state,
            EditState::Applied
        );
        assert!(!outside.join("module").exists());
        Ok(())
    }

    #[test]
    fn patch_rejects_file_directory_conflict_before_writing() -> Result<(), crate::Failure> {
        let root = tempfile::tempdir()?;
        let workspace = Workspace::open(root.path())?;
        for patch in [
            "*** Begin Patch\n*** Add File: src\n+file\n*** Add File: src/module.rs\n+child\n*** End Patch",
            "*** Begin Patch\n*** Add File: src/module.rs\n+child\n*** Add File: SRC\n+file\n*** End Patch",
        ] {
            let arguments = json!({"patch":patch,"preview":false,"revisions":{}});
            assert!(Arguments::parse(&arguments)?.plan(&workspace).is_err());
            assert!(!root.path().join("src").exists());
        }
        Ok(())
    }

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
    fn patch_prepared_in_snapshot_preserves_the_original_base() -> Result<(), crate::Failure> {
        let project = tempfile::tempdir()?;
        let path = project.path().join("note.txt");
        fs::write(&path, "original\n")?;
        let workspace = Workspace::open(project.path())?;
        let snapshot = workspace.stage(&|| false)?;
        let staging = Workspace::open(snapshot.path())?;
        fs::write(&path, "concurrent\n")?;

        let arguments = json!({
            "patch": "*** Begin Patch\n*** Update File: note.txt\n@@\n-original\n+proposed\n*** End Patch",
            "preview": false,
            "revisions": {"note.txt": workspace::text_revision("original\n")},
        });
        let plan = Arguments::parse(&arguments)?.plan(&staging)?;
        plan.apply_to_snapshot(&snapshot)?;
        assert_eq!(
            fs::read_to_string(snapshot.path().join("note.txt"))?,
            "proposed\n"
        );
        assert_eq!(fs::read_to_string(&path)?, "concurrent\n");
        assert!(!plan.matches_base(&workspace)?);
        Ok(())
    }

    #[test]
    fn staged_patch_checks_every_base_before_writing() -> Result<(), crate::Failure> {
        let root = tempfile::tempdir()?;
        let project = root.path().join("project");
        fs::create_dir(&project)?;
        fs::write(project.join("first.txt"), "first\n")?;
        fs::write(project.join("second.txt"), "second\n")?;
        let workspace = Arc::new(Workspace::open(&project)?);
        let database = root.path().join("session.sqlite3");
        let edits = Edits::open(&database, workspace.clone())?;
        let arguments = json!({
            "patch": "*** Begin Patch\n*** Delete File: first.txt\n*** Delete File: second.txt\n*** End Patch",
            "preview": true,
            "revisions": {
                "first.txt": workspace::text_revision("first\n"),
                "second.txt": workspace::text_revision("second\n"),
            },
        });
        let plan = Arguments::parse(&arguments)?.plan(&workspace)?;
        let id = edits
            .ledger
            .request_plan("action", "session", &plan)?
            .ok_or("Missing edit")?;

        fs::write(project.join("second.txt"), "concurrent\n")?;
        let snapshot = workspace.stage(&|| false)?;
        let result = super::super::stage_edit(&database, "session", Some(id), &snapshot);
        assert!(result.is_err_and(
            |error| error.to_string() == "The proposed edit no longer matches the staged file."
        ));
        assert_eq!(
            fs::read_to_string(snapshot.path().join("first.txt"))?,
            "first\n"
        );
        assert_eq!(fs::read_to_string(project.join("first.txt"))?, "first\n");
        assert_eq!(
            fs::read_to_string(project.join("second.txt"))?,
            "concurrent\n"
        );
        assert_eq!(edits.list("session")?[0].state, EditState::Pending);
        Ok(())
    }

    #[test]
    fn ambiguous_hunk_identifies_its_index_across_files_without_writing(
    ) -> Result<(), crate::Failure> {
        let project = tempfile::tempdir()?;
        let workspace = Workspace::open(project.path())?;
        let original = "first\nold\nold\n";
        for path in ["one", "two"] {
            fs::write(project.path().join(path), original)?;
        }
        let revision = workspace::text_revision(original);
        let arguments = json!({
            "patch": "*** Begin Patch\n*** Update File: one\n@@\n-first\n+new\n*** Update File: two\n@@\n-first\n+new\n@@\n-old\n+new\n*** End Patch",
            "revisions": {"one": revision, "two": revision},
            "preview": false
        });
        let result = Arguments::parse(&arguments)?.plan(&workspace);
        assert_eq!(result.err(), Some("edit_text_ambiguous_hunk_2"));
        for path in ["one", "two"] {
            assert_eq!(fs::read_to_string(project.path().join(path))?, original);
        }
        Ok(())
    }

    #[test]
    fn update_rejects_ambiguous_context_and_preserves_line_endings() -> Result<(), crate::Failure> {
        assert_eq!(
            update("old\nold\n", &["@@", "-old", "+new"], 0),
            Err("edit_text_ambiguous_hunk_0")
        );
        assert_eq!(
            update(
                "fn x() {\r\nold\r\n}\r\ntail",
                &["@@ fn x() {", "-old", "+new", "@@", "-tail", "+end",],
                0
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
