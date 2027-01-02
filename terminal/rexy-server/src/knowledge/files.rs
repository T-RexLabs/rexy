use super::{
    cache::Documents,
    document::{Metadata, MAX_FRONTMATTER_BYTES},
    roots::{markdown, visible_path, Root},
    List, Outline, Read, Search, WriteContent, INTERRUPTED,
};
use crate::{
    workspace::{self, Apply, Image, Patch, Workspace},
    workspace_git,
};
use harness_runtime::gateway::{escaped_prefix, Outcome};
use serde::Serialize;
use serde_json::{json, Value};
use std::collections::BTreeSet;

const UNAVAILABLE: &str = "knowledge_source_unavailable";
const CHANGED: &str = "knowledge_revision_changed";
const MAX_HITS: usize = 32;
const MAX_LISTED: usize = 64;
const MAX_METADATA_ITEMS: usize = 8;
const MAX_OUTLINE_ITEMS: usize = 24;
const MAX_TARGETED_READ_BYTES: usize = 8 * 1024;
const MAX_SEARCH_BYTES: usize = 8 * 1024 * 1024;

pub(super) struct Collection<'a> {
    directory: Workspace,
    project: Option<Project<'a>>,
    documents: &'a Documents,
}

struct Project<'a> {
    workspace: &'a Workspace,
    prefix: &'a str,
    git: bool,
}

impl<'a> Collection<'a> {
    pub(super) fn open(
        root: &'a Root,
        workspace: &'a Workspace,
        documents: &'a Documents,
        stop: &impl Fn() -> bool,
    ) -> Result<Self, &'static str> {
        let project = if root.path.is_relative() {
            let prefix = root.path.to_str().ok_or(UNAVAILABLE)?;
            if !workspace
                .knowledge_repo_path(prefix, false, stop)
                .map_err(workspace::Error::code)?
            {
                return Err(UNAVAILABLE);
            }
            Some(Project {
                workspace,
                prefix,
                git: workspace.has_git_marker().map_err(workspace::Error::code)?,
            })
        } else {
            None
        };
        Ok(Self {
            directory: root.open(workspace)?,
            project,
            documents,
        })
    }

    pub(super) fn identity(&self, name: &str) -> Result<String, &'static str> {
        let (device, inode) = self
            .directory
            .knowledge_directory_id()
            .map_err(|_| UNAVAILABLE)?;
        Ok(workspace::text_revision(&format!(
            "{name}:{device}:{inode}"
        )))
    }

    fn check_path(
        &self,
        path: &str,
        create: bool,
        stop: &impl Fn() -> bool,
    ) -> Result<(), &'static str> {
        if let Some(project) = &self.project {
            if let Some((parent, _)) = path.rsplit_once('/') {
                if !self
                    .directory
                    .knowledge_repo_path(parent, create, stop)
                    .map_err(workspace::Error::code)?
                {
                    return Err(UNAVAILABLE);
                }
            }
            if project.git {
                let path = project.path(path);
                if workspace_git::is_ignored(project.workspace.path(), &path, stop) != Some(false) {
                    return Err(UNAVAILABLE);
                }
            }
        }
        Ok(())
    }

    pub(super) fn list(
        &self,
        args: &List,
        stop: &impl Fn() -> bool,
    ) -> Result<Value, &'static str> {
        let scope = args.directory.as_deref().unwrap_or(".");
        if args.include_metadata {
            return self.list_metadata(args, scope, stop);
        }
        let mut items = Vec::new();
        let complete = self.scan(scope, stop, |path, _, _| {
            if items.len() == MAX_LISTED {
                return Ok(false);
            }
            items.push(path.to_owned());
            Ok(true)
        })?;
        Ok(json!({"name": args.name, "items": items, "truncated": !complete}))
    }

    fn list_metadata(
        &self,
        args: &List,
        scope: &str,
        stop: &impl Fn() -> bool,
    ) -> Result<Value, &'static str> {
        let mut items = Vec::new();
        let mut has_next = false;
        let complete = self.scan(scope, stop, |path, directory, file| {
            if args
                .after
                .as_deref()
                .is_some_and(|after| !workspace::path_order(path, after).is_gt())
            {
                return Ok(true);
            }
            if items.len() == MAX_METADATA_ITEMS {
                has_next = true;
                return Ok(false);
            }
            if stop() {
                return Err(workspace::Error::Interrupted);
            }
            let metadata =
                workspace::read_knowledge_prefix(directory, file, MAX_FRONTMATTER_BYTES + 1)
                    .ok()
                    .and_then(|bytes| Metadata::from_prefix(&bytes));
            let item = match metadata {
                Some(metadata) => json!({"path": path, "metadata": metadata}),
                None => json!({"path": path}),
            };
            items.push(item);
            Ok(true)
        })?;
        let next_after = if has_next {
            items.last().and_then(|item| item["path"].as_str())
        } else {
            None
        };
        Ok(json!({
            "name": args.name,
            "items": items,
            "truncated": !complete,
            "next_after": next_after,
        }))
    }

    pub(super) fn search(
        &self,
        args: &Search,
        stop: &impl Fn() -> bool,
    ) -> Result<Value, &'static str> {
        let mut matches = Matches::default();
        if let Some(path) = &args.path {
            self.check_path(path, false, stop)?;
            let text = self
                .directory
                .file_text_until(path, stop)
                .map_err(workspace::Error::code)?;
            let complete = matches.add(path, &text, &args.query);
            return Ok(matches.result(&args.name, complete));
        }

        let scope = args.directory.as_deref().unwrap_or(".");
        let mut budget = MAX_SEARCH_BYTES;
        let complete = self.scan(scope, stop, |path, directory, file| {
            if budget == 0 || matches.items.len() >= MAX_HITS {
                return Ok(false);
            }
            match workspace::read_text_limited(directory, file, &mut budget, stop) {
                Ok(text) => Ok(matches.add(path, &text, &args.query)),
                Err(workspace::Error::Interrupted) => Err(workspace::Error::Interrupted),
                Err(_) => {
                    matches.incomplete = true;
                    Ok(true)
                }
            }
        })?;
        Ok(matches.result(&args.name, complete))
    }

    fn scan(
        &self,
        scope: &str,
        stop: &impl Fn() -> bool,
        visit: impl FnMut(&str, &cap_std::fs::Dir, &str) -> Result<bool, workspace::Error>,
    ) -> Result<bool, &'static str> {
        let ignored = self
            .project
            .as_ref()
            .map(|project| project.ignored(stop))
            .transpose()?
            .unwrap_or_default();
        let in_scope = |path: &str| {
            self.project
                .as_ref()
                .is_none_or(|project| !ignored_path(&ignored, &project.path(path)))
        };
        let scan_path = if scope == "." { "" } else { scope };
        if !in_scope(scan_path) || !self.can_descend(scan_path, stop) {
            return Err(UNAVAILABLE);
        }
        self.directory
            .visit_knowledge_files(
                scope,
                stop,
                &|path| visible_path(path) && in_scope(path) && self.can_descend(path, stop),
                &|path| markdown(path) && in_scope(path),
                visit,
            )
            .map_err(workspace::Error::code)
    }

    fn can_descend(&self, path: &str, stop: &impl Fn() -> bool) -> bool {
        path.is_empty()
            || self.project.is_none()
            || self.directory.knowledge_repo_path(path, false, stop) == Ok(true)
    }

    fn load(
        &self,
        path: &str,
        expected: Option<&str>,
        stop: &impl Fn() -> bool,
    ) -> Result<(String, String), &'static str> {
        self.check_path(path, false, stop)?;
        let content = self
            .directory
            .file_text_until(path, stop)
            .map_err(workspace::Error::code)?;
        let revision = workspace::text_revision(&content);
        if expected.is_some_and(|expected| expected != revision) {
            return Err(CHANGED);
        }
        Ok((content, revision))
    }

    pub(super) fn outline(
        &self,
        args: &Outline,
        stop: &impl Fn() -> bool,
    ) -> Result<Value, &'static str> {
        let (content, revision) = self.load(&args.path, args.revision.as_deref(), stop)?;
        if args
            .at_byte
            .is_some_and(|byte| byte >= content.len() || !content.is_char_boundary(byte))
        {
            return Err("knowledge_invalid_offset");
        }
        let document = self.documents.get(&revision, &content, stop)?;
        let (items, next_offset) = if let Some(byte) = args.at_byte {
            (document.entries_at(byte), None)
        } else {
            let offset = args.offset.unwrap_or_default();
            document.page(offset, MAX_OUTLINE_ITEMS)?
        };
        Ok(json!({
            "name": args.name,
            "path": args.path,
            "revision": revision,
            "items": items,
            "next_offset": next_offset,
        }))
    }

    pub(super) fn read(
        &self,
        args: &Read,
        stop: &impl Fn() -> bool,
    ) -> Result<Value, &'static str> {
        let (content, revision) = self.load(&args.path, args.revision.as_deref(), stop)?;
        let mut budget = 24 * 1024;
        let selected = if let Some(selector) = &args.selector {
            budget = MAX_TARGETED_READ_BYTES;
            let range = self
                .documents
                .get(&revision, &content, stop)?
                .range(selector)?;
            &content[range]
        } else {
            &content
        };
        let offset = args.offset;
        let tail = selected.get(offset..).ok_or("knowledge_invalid_offset")?;
        let length = escaped_prefix(tail, budget);
        let next_offset = (length < tail.len()).then_some(offset + length);
        let mut result = json!({
            "name": args.name,
            "path": args.path,
            "revision": revision,
            "content": &tail[..length],
            "next_offset": next_offset,
        });
        if let Some(selector) = &args.selector {
            result["selector"] = json!(selector);
        }
        Ok(result)
    }

    pub(super) fn write(
        &self,
        name: &str,
        path: String,
        content: WriteContent,
        expected: Option<&str>,
        action: &str,
        stop: &impl Fn() -> bool,
    ) -> Outcome {
        let change = match self.prepare(path, content, expected, stop) {
            Ok(change) => change,
            Err(code) => return Outcome::Failed(code),
        };
        if stop() {
            return Outcome::Failed(INTERRUPTED);
        }
        let ticket = format!("rexy-edit-{}", workspace::text_revision(action));
        match self.directory.apply(&change, &ticket) {
            Ok(Apply::Applied) => Outcome::Succeeded(json!({
                "name": name,
                "path": change.path,
                "revision": change.after.as_ref().map(|image| workspace::text_revision(&image.text)),
                "created": change.before.is_none(),
            })),
            Ok(Apply::Stale) => Outcome::Failed(CHANGED),
            Ok(Apply::Interrupted(_)) | Err(_) => Outcome::Unknown("knowledge_save_interrupted"),
        }
    }

    fn prepare(
        &self,
        path: String,
        content: WriteContent,
        expected: Option<&str>,
        stop: &impl Fn() -> bool,
    ) -> Result<Patch, &'static str> {
        self.check_path(&path, expected.is_none(), stop)?;
        let before = self
            .directory
            .edit_preimage(&path, content.file_limit())
            .map_err(|_| UNAVAILABLE)?;
        let revision = before
            .as_ref()
            .map(|image| workspace::text_revision(&image.text));
        if expected != revision.as_deref() {
            return Err(CHANGED);
        }
        let content = match content {
            WriteContent::Whole(content) => content,
            WriteContent::Selected {
                selector,
                operation,
                content,
            } => {
                let before = before.as_ref().ok_or(CHANGED)?;
                let revision = revision.as_deref().ok_or(CHANGED)?;
                let range = self
                    .documents
                    .get(revision, &before.text, stop)?
                    .range(&selector)?;
                operation.splice(&before.text, range, content.as_deref().unwrap_or_default())?
            }
        };
        let executable = before.as_ref().is_some_and(|image| image.executable);
        Ok(Patch {
            path,
            before,
            after: Some(Image {
                text: content,
                executable,
            }),
        })
    }
}

impl Project<'_> {
    fn ignored(&self, stop: &impl Fn() -> bool) -> Result<BTreeSet<String>, &'static str> {
        if self.git {
            workspace_git::ignored_untracked_paths(self.workspace.path(), stop).ok_or(UNAVAILABLE)
        } else {
            Ok(BTreeSet::new())
        }
    }

    fn path(&self, path: &str) -> String {
        if path.is_empty() {
            self.prefix.to_owned()
        } else {
            format!("{}/{path}", self.prefix)
        }
    }
}

fn ignored_path(ignored: &BTreeSet<String>, path: &str) -> bool {
    ignored.contains(path)
        || path
            .match_indices('/')
            .any(|(index, _)| ignored.contains(&path[..index]))
}

#[derive(Default)]
struct Matches {
    items: Vec<Hit>,
    incomplete: bool,
}

#[derive(Serialize)]
struct Hit {
    path: String,
    line: usize,
    offset: usize,
    match_offset: usize,
    text: String,
    revision: String,
}

impl Matches {
    fn result(self, name: &str, complete: bool) -> Value {
        json!({
            "name": name,
            "items": self.items,
            "truncated": !complete,
            "incomplete": !complete || self.incomplete,
        })
    }

    fn add(&mut self, path: &str, text: &str, query: &str) -> bool {
        let mut revision = None;
        let mut offset = 0;
        for (index, raw) in text.split_inclusive('\n').enumerate() {
            let line_start = offset;
            offset += raw.len();
            let line = raw.trim_end_matches(['\r', '\n']);
            let Some(at) = line.find(query) else {
                continue;
            };
            if self.items.len() == MAX_HITS {
                return false;
            }
            let mut start = at.saturating_sub(80);
            while !line.is_char_boundary(start) {
                start -= 1;
            }
            let excerpt = &line[start..];
            self.items.push(Hit {
                path: path.into(),
                line: index + 1,
                offset: line_start + start,
                match_offset: line_start + at,
                text: excerpt[..escaped_prefix(excerpt, 320)].into(),
                revision: revision
                    .get_or_insert_with(|| workspace::text_revision(text))
                    .clone(),
            });
        }
        true
    }
}
