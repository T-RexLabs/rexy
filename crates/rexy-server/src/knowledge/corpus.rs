#[cfg(test)]
mod tests;

use super::Citation;
use crate::workspace::{self, Workspace};
use rusqlite::{params, Connection};
use serde_json::{json, Value};
use std::{collections::BTreeSet, io::ErrorKind};

const ROOTS: [&str; 4] = ["docs", "adr", "adrs", "runbooks"];
pub(super) const PASSAGE_LINES: usize = 8;
const MAX_PASSAGE_BYTES: usize = 4096;
const MAX_SOURCE_BYTES: usize = 8 * 1024 * 1024;
const MAX_PASSAGES: usize = 8192;
const INDEX_ERROR: &str = "knowledge_index_unavailable";
const UNAVAILABLE: &str = "knowledge_source_unavailable";

// Ignored directories from git ls-files stand for their entire subtree.
struct Access {
    ignored: BTreeSet<String>,
}

impl Access {
    fn current(ws: &Workspace, stop: &impl Fn() -> bool) -> Result<Self, &'static str> {
        let ignored = match ws
            .directory(".", stop)
            .map_err(workspace::Error::code)?
            .symlink_metadata(".git")
        {
            Ok(_) => {
                crate::workspace_git::ignored_untracked_paths(ws.path(), stop).ok_or(UNAVAILABLE)?
            }
            Err(err) if err.kind() == ErrorKind::NotFound => BTreeSet::new(),
            Err(_) => return Err(UNAVAILABLE),
        };
        Ok(Self { ignored })
    }

    fn allowed(&self, path: &str) -> bool {
        workspace::valid_path(path)
            && !path.split('/').any(|p| {
                p.starts_with('.') || matches!(p, "target" | "node_modules" | "build" | "dist")
            })
            && !self.ignored.contains(path)
            && !path
                .match_indices('/')
                .any(|(i, _)| self.ignored.contains(&path[..i]))
    }

    fn document(&self, path: &str) -> bool {
        self.allowed(path)
            && (path == "README.md"
                || path.split_once('/').is_some_and(|(root, _)| {
                    ROOTS.contains(&root)
                        && std::path::Path::new(path)
                            .extension()
                            .is_some_and(|ext| ext.eq_ignore_ascii_case("md"))
                }))
            && !path.rsplit('/').next().is_some_and(|name| {
                ["AGENTS.md", "SKILL.md", "CLAUDE.md"]
                    .iter()
                    .any(|entry| name.eq_ignore_ascii_case(entry))
            })
    }
}

fn nested_repository(ws: &Workspace, path: &str, stop: &impl Fn() -> bool) -> bool {
    !ws.directory(path, stop).is_ok_and(|dir| {
        dir.symlink_metadata(".git")
            .is_err_and(|e| e.kind() == ErrorKind::NotFound)
    })
}

fn document_text(
    ws: &Workspace,
    access: &Access,
    path: &str,
    stop: &impl Fn() -> bool,
) -> Result<String, &'static str> {
    if !access.document(path)
        || path
            .match_indices('/')
            .any(|(i, _)| nested_repository(ws, &path[..i], stop))
    {
        return Err(UNAVAILABLE);
    }
    ws.file_text_until(path, stop)
        .map_err(workspace::Error::code)
}

pub(super) fn open(
    ws: &Workspace,
    citation: &Citation,
    stop: &impl Fn() -> bool,
) -> Result<Value, &'static str> {
    let access = Access::current(ws, stop)?;
    let source = document_text(ws, &access, &citation.path, stop)?;
    if workspace::text_revision(&source) != citation.revision {
        return Err("knowledge_revision_changed");
    }
    let count = citation.last - citation.first + 1;
    let lines: Vec<_> = source
        .split_inclusive('\n')
        .skip(citation.first - 1)
        .take(count)
        .collect();
    if lines.len() != count
        || lines.iter().map(|line| line.len()).sum::<usize>() > MAX_PASSAGE_BYTES
    {
        return Err("invalid_knowledge_range");
    }
    Ok(json!({"citation":citation,"text":lines.concat()}))
}

struct Index {
    db: Connection,
    bytes: usize,
    passages: usize,
    directories: usize,
    incomplete: bool,
}

impl Index {
    fn new() -> Result<Self, &'static str> {
        let db = Connection::open_in_memory().map_err(|_| INDEX_ERROR)?;
        db.execute_batch("CREATE VIRTUAL TABLE passage USING fts5(body,path UNINDEXED,revision UNINDEXED,first UNINDEXED,last UNINDEXED)").map_err(|_| INDEX_ERROR)?;
        Ok(Self {
            db,
            bytes: 0,
            passages: 0,
            directories: 0,
            incomplete: false,
        })
    }

    fn add(
        &mut self,
        path: &str,
        source: &str,
        stop: &impl Fn() -> bool,
    ) -> Result<(), &'static str> {
        if source.len() > MAX_SOURCE_BYTES - self.bytes {
            self.incomplete = true;
            return Ok(());
        }
        self.bytes += source.len();
        let revision = workspace::text_revision(source);
        let mut insert = self
            .db
            .prepare_cached("INSERT INTO passage VALUES (?1,?2,?3,?4,?5)")
            .map_err(|_| INDEX_ERROR)?;
        let mut lines = source.split_inclusive('\n').enumerate().peekable();
        while let Some((offset, line)) = lines.next() {
            if stop() {
                return Err("knowledge_interrupted");
            }
            if line.len() > MAX_PASSAGE_BYTES {
                self.incomplete = true;
                continue;
            }
            if line.trim().is_empty() {
                continue;
            }
            if self.passages == MAX_PASSAGES {
                self.incomplete = true;
                break;
            }
            let first = offset + 1;
            let mut last = first;
            let mut body = line.to_owned();
            while let Some((index, next)) = lines.next_if(|(_, next)| {
                last - first + 1 < PASSAGE_LINES
                    && !next.trim().is_empty()
                    && body.len() + next.len() <= MAX_PASSAGE_BYTES
            }) {
                body.push_str(next);
                last = index + 1;
            }
            insert
                .execute(params![
                    body,
                    path,
                    revision,
                    u32::try_from(first).map_err(|_| INDEX_ERROR)?,
                    u32::try_from(last).map_err(|_| INDEX_ERROR)?
                ])
                .map_err(|_| INDEX_ERROR)?;
            self.passages += 1;
        }
        Ok(())
    }

    fn populate(
        &mut self,
        ws: &Workspace,
        access: &Access,
        stop: &impl Fn() -> bool,
    ) -> Result<(), &'static str> {
        let mut pending = vec![String::from(".")];
        while let Some(directory) = pending.pop() {
            if stop() {
                return Err("knowledge_interrupted");
            }
            if self.directories >= 128 {
                self.incomplete = true;
                break;
            }
            self.directories += 1;
            let page = ws.list(&directory, stop).map_err(workspace::Error::code)?;
            self.incomplete |= page.truncated;
            for entry in page.items {
                let path = &entry.path;
                if entry.directory {
                    if (directory != "." || ROOTS.contains(&path.as_str()))
                        && access.allowed(path)
                        && !nested_repository(ws, path, stop)
                    {
                        pending.push(entry.path);
                    }
                } else if access.document(path) {
                    if self.passages == MAX_PASSAGES || self.bytes == MAX_SOURCE_BYTES {
                        self.incomplete = true;
                        return Ok(());
                    }
                    match document_text(ws, access, path, stop) {
                        Ok(source) => self.add(path, &source, stop)?,
                        Err(_) => self.incomplete = true,
                    }
                }
            }
        }
        Ok(())
    }
}

pub(super) fn search(
    ws: &Workspace,
    query: &str,
    literal: &str,
    stop: &impl Fn() -> bool,
) -> Result<Value, &'static str> {
    let access = Access::current(ws, stop)?;
    let mut index = Index::new()?;
    index.db.execute_batch("BEGIN").map_err(|_| INDEX_ERROR)?;
    index.populate(ws, &access, stop)?;
    index.db.execute_batch("COMMIT").map_err(|_| INDEX_ERROR)?;
    let mut stmt = index.db.prepare("SELECT path,revision,first,last FROM passage WHERE passage MATCH ?1 ORDER BY (instr(lower(body),lower(?2)) > 0) DESC,rank,path,first LIMIT 11").map_err(|_| INDEX_ERROR)?;
    let rows = stmt
        .query_map([query, literal], |r| {
            Ok(Citation {
                path: r.get(0)?,
                revision: r.get(1)?,
                first: r.get::<_, u32>(2)? as usize,
                last: r.get::<_, u32>(3)? as usize,
            })
        })
        .map_err(|_| INDEX_ERROR)?;
    // Never serve stored prose: a hit is evidence only if its file is still accessible and unchanged.
    let current = Access::current(ws, stop)?;
    let mut citations = Vec::new();
    let mut truncated = false;
    for row in rows {
        if stop() {
            return Err("knowledge_interrupted");
        }
        let citation = row.map_err(|_| INDEX_ERROR)?;
        if !document_text(ws, &current, &citation.path, stop)
            .is_ok_and(|text| workspace::text_revision(&text) == citation.revision)
        {
            index.incomplete = true;
            continue;
        }
        if citations.len() == 10 {
            truncated = true;
            break;
        }
        citations.push(citation);
    }
    Ok(json!({"citations":citations,"incomplete":index.incomplete,"truncated":truncated}))
}
