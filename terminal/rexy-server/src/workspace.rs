//! Bounded read access through a directory handle selected by the host.

#[cfg(unix)]
use cap_fs_ext::OpenOptionsSyncExt;
use cap_fs_ext::{DirExt, FollowSymlinks, MetadataExt, OpenOptionsFollowExt};
use cap_std::{
    ambient_authority,
    fs::{Dir, Metadata, OpenOptions},
};
use serde::{Deserialize, Serialize};
use std::{
    io::{self, Read},
    path::Path,
};

mod edit;
mod knowledge_files;
pub(crate) use knowledge_files::read_knowledge_prefix;
mod pattern;
mod stage;

pub(crate) use edit::{
    valid_text, Apply, Image, Patch, MAX_EDIT_BYTES, MAX_REPLACEMENT_FILE_BYTES,
};
pub(crate) use pattern::PathPattern;
pub(crate) use stage::{staging_failure, FileDigests, Snapshot};

const MAX_DEPTH: usize = 24;
const MAX_PATH_BYTES: usize = 512;
const MAX_FILE_BYTES: usize = 1024 * 1024;
const MAX_SEARCH_BYTES: usize = 8 * MAX_FILE_BYTES;
const MAX_SCAN_ENTRIES: usize = 4_096;
// An exact lookup compares one name at a time without collecting or sorting
// entries. A file can be beyond the broad search page in filesystem order.
const MAX_LOOKUP_ENTRIES: usize = 65_536;
const MAX_LIST_ITEMS: usize = 500;
const MAX_REFERENCE_ITEMS: usize = 40;
pub(crate) const MAX_READ_LINES: usize = 2_000;
/// Bytes of one line a read returns before it cuts the line and says where to resume.
pub(crate) const MAX_READ_LINE_BYTES: usize = 2_000;
const MAX_SEARCH_HITS: usize = 100;
const MAX_LINE_BYTES: usize = 320;

pub(crate) struct Workspace {
    root: Dir,
    path: std::path::PathBuf,
    scoped: bool,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum Error {
    InvalidPath,
    Unavailable,
    FileTooLarge,
    NotText,
    Interrupted,
    InvalidReadOffset,
    ReadChanged,
}

impl Error {
    pub(crate) fn code(self) -> &'static str {
        match self {
            Self::InvalidPath => "invalid_workspace_path",
            Self::Unavailable => "workspace_path_unavailable",
            Self::FileTooLarge => "workspace_file_too_large",
            Self::NotText => "workspace_file_not_text",
            Self::Interrupted => "workspace_read_interrupted",
            Self::InvalidReadOffset => "invalid_workspace_read_offset",
            Self::ReadChanged => "workspace_read_changed",
        }
    }
}

#[derive(Serialize)]
pub(crate) struct Page<T> {
    pub(crate) items: Vec<T>,
    pub(crate) truncated: bool,
}

#[derive(Clone, Copy, Serialize)]
pub(crate) struct ReadPosition {
    pub(crate) first: usize,
    pub(crate) offset: usize,
}

pub(crate) struct ReadRange {
    pub(crate) start: ReadPosition,
    pub(crate) count: usize,
    pub(crate) revision: Option<String>,
}

#[derive(Serialize)]
pub(crate) struct ReadPage {
    pub(crate) items: Vec<Excerpt>,
    pub(crate) truncated: bool,
    pub(crate) next: Option<ReadPosition>,
    pub(crate) revision: String,
}

#[derive(Clone, Serialize)]
pub(crate) struct Entry {
    pub(crate) path: String,
    pub(crate) directory: bool,
}

#[derive(Serialize)]
pub(crate) struct Excerpt {
    pub(crate) path: String,
    pub(crate) line: usize,
    pub(crate) text: String,
}

/// What a search looks for in each line.
pub(crate) enum Query {
    /// Exact strings, any of which matches.
    Literals(Vec<String>),
    /// A regular expression, already compiled with bounded size.
    Pattern(regex::Regex),
}

impl Query {
    /// Returns the byte position of the earliest match in `line`.
    fn find(&self, line: &str) -> Option<usize> {
        match self {
            Self::Literals(queries) => queries.iter().filter_map(|query| line.find(query)).min(),
            Self::Pattern(pattern) => pattern.find(line).map(|found| found.start()),
        }
    }
}

pub(crate) struct SearchOptions {
    pub(crate) query: Query,
    pub(crate) suffix: Option<String>,
    pub(crate) context: usize,
    pub(crate) pattern: Option<PathPattern>,
    pub(crate) include_ignored: bool,
    pub(crate) after: Option<SearchCursor>,
}

#[derive(Clone, Debug, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct SearchCursor {
    pub(crate) path: String,
    pub(crate) line: usize,
}

#[derive(Serialize)]
pub(crate) struct SearchPage {
    pub(crate) items: Vec<SearchMatch>,
    pub(crate) truncated: bool,
    pub(crate) next: Option<SearchCursor>,
    /// True if a scan or excerpt limit prevented complete coverage.
    pub(crate) incomplete: bool,
}

#[derive(Serialize)]
pub(crate) struct SearchMatch {
    #[serde(flatten)]
    hit: Excerpt,
    #[serde(skip_serializing_if = "Option::is_none")]
    context: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    revision: Option<String>,
}

impl SearchMatch {
    pub(crate) fn cursor(&self) -> SearchCursor {
        SearchCursor {
            path: self.hit.path.clone(),
            line: self.hit.line,
        }
    }
}

pub(crate) type ExternalIdentity = [(u64, u64); 2];

impl Workspace {
    pub(crate) fn external_file(path: &Path) -> io::Result<(Self, String, ExternalIdentity)> {
        let parent = path
            .parent()
            .ok_or_else(|| io::Error::other("Missing external parent"))?;
        let (workspace, parent_id) = Self::external_directory(parent)?;
        let name = path
            .file_name()
            .and_then(|value| value.to_str())
            .filter(|name| automatic_write_path(name))
            .ok_or_else(|| io::Error::other("File is protected"))?;
        require_visible_name(&workspace.root, name, &|| false)
            .map_err(|_| io::Error::other("External file is unavailable"))?;
        let metadata = workspace.root.symlink_metadata(name)?;
        check_regular(&metadata).map_err(|_| io::Error::other("External file is unavailable"))?;
        Ok((
            workspace,
            name.into(),
            [parent_id, (metadata.dev(), metadata.ino())],
        ))
    }

    pub(crate) fn external_directory(path: &Path) -> io::Result<(Self, (u64, u64))> {
        let mut components = path.components();
        if components.next() != Some(std::path::Component::RootDir)
            || path.canonicalize()?.as_os_str() != path.as_os_str()
        {
            return Err(io::Error::other("External path must be canonical"));
        }
        let mut directory = Dir::open_ambient_dir("/", ambient_authority())?;
        for part in components {
            let part = part
                .as_os_str()
                .to_str()
                .filter(|part| {
                    automatic_write_path(part) && !matches!(*part, "dev" | "proc" | "sys")
                })
                .ok_or_else(|| io::Error::other("External directory is protected"))?;
            directory = open_directory(&directory, part)
                .map_err(|_| io::Error::other("External directory is unavailable"))?;
        }
        let metadata = directory.dir_metadata()?;
        Ok((
            Self {
                root: directory,
                path: path.into(),
                scoped: false,
            },
            (metadata.dev(), metadata.ino()),
        ))
    }

    pub(crate) fn path(&self) -> &Path {
        &self.path
    }

    pub(crate) fn directory_identity(&self) -> io::Result<String> {
        let metadata = self.root.dir_metadata()?;
        let created = metadata.created()?.into_std();
        Ok(format!("{}:{}:{created:?}", metadata.dev(), metadata.ino()))
    }

    pub(crate) fn open(path: &Path) -> io::Result<Self> {
        if path.parent().is_none() {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                "select a workspace directory below the filesystem root",
            ));
        }
        let root = Dir::open_ambient_dir(path, ambient_authority())?;
        Ok(Self {
            root,
            path: path.into(),
            scoped: false,
        })
    }

    pub(crate) fn scoped_to(&self, path: &str, stop: &impl Fn() -> bool) -> Result<Self, Error> {
        if !valid_path(path) {
            return Err(Error::InvalidPath);
        }
        Ok(Self {
            root: self.directory(path, stop)?,
            path: self.path.join(path),
            scoped: true,
        })
    }

    pub(crate) fn list(&self, path: &str, stop: &impl Fn() -> bool) -> Result<Page<Entry>, Error> {
        self.matching_entries(path, "", MAX_LIST_ITEMS, stop)
    }

    pub(crate) fn list_matching(
        &self,
        path: &str,
        pattern: &PathPattern,
        stop: &impl Fn() -> bool,
    ) -> Result<Page<Entry>, Error> {
        let directory = self.directory(path, stop)?;
        let mut items = Vec::new();
        let mut remaining = MAX_SCAN_ENTRIES;
        let completed = walk_entries(
            &directory,
            path,
            &mut remaining,
            stop,
            false,
            &|directory| pattern.may_descend(path, directory),
            &mut |_, _, entry| {
                if pattern.matches(path, &entry.path) {
                    if items.len() == MAX_LIST_ITEMS {
                        return Ok(false);
                    }
                    items.push(entry.clone());
                }
                Ok(true)
            },
        )?;
        items.sort_unstable_by(|left, right| left.path.cmp(&right.path));
        Ok(Page {
            items,
            truncated: !completed,
        })
    }

    pub(crate) fn references(&self, prefix: &str) -> Result<Vec<Entry>, Error> {
        if prefix.len() > MAX_PATH_BYTES
            || prefix.starts_with('/')
            || prefix.contains('\\')
            || prefix.chars().any(char::is_control)
        {
            return Err(Error::InvalidPath);
        }
        let (path, name) = prefix.rsplit_once('/').unwrap_or((".", prefix));
        let start = std::time::Instant::now();
        let stop = || start.elapsed() >= std::time::Duration::from_millis(300);
        Ok(self
            .matching_entries(path, name, MAX_REFERENCE_ITEMS, &stop)?
            .items)
    }

    fn matching_entries(
        &self,
        path: &str,
        prefix: &str,
        limit: usize,
        stop: &impl Fn() -> bool,
    ) -> Result<Page<Entry>, Error> {
        let directory = self.directory(path, stop)?;
        let mut truncated = false;
        let mut items = Vec::new();
        let mut entries = directory.entries().map_err(|_| Error::Unavailable)?;
        for entry in entries.by_ref().take(MAX_SCAN_ENTRIES) {
            if stop() {
                return Err(Error::Interrupted);
            }
            if let Some(entry) = entry
                .ok()
                .filter(|entry| entry.file_name().to_string_lossy().starts_with(prefix))
                .and_then(|entry| visible_entry(&directory, path, &entry))
            {
                if items.len() == limit {
                    truncated = true;
                    break;
                }
                items.push(entry);
            }
        }
        truncated |= entries.next().is_some();
        items.sort_unstable_by(|left, right| left.path.cmp(&right.path));
        Ok(Page { items, truncated })
    }

    pub(crate) fn file_digest(&self, path: &str) -> Result<String, Error> {
        let start = std::time::Instant::now();
        self.file_digest_until(path, &|| {
            start.elapsed() >= std::time::Duration::from_millis(300)
        })
    }

    pub(crate) fn file_digest_until(
        &self,
        path: &str,
        stop: &impl Fn() -> bool,
    ) -> Result<String, Error> {
        self.file_text_until(path, stop)
            .map(|text| text_revision(&text))
    }

    /// Reads a visible UTF-8 workspace file within the normal read limits.
    pub(crate) fn file_text(&self, path: &str) -> Result<String, Error> {
        let start = std::time::Instant::now();
        self.file_text_until(path, &|| {
            start.elapsed() >= std::time::Duration::from_millis(300)
        })
    }

    pub(crate) fn file_text_until(
        &self,
        path: &str,
        stop: &impl Fn() -> bool,
    ) -> Result<String, Error> {
        let (parent, name) = split_file(path)?;
        let directory = self.directory(parent, stop)?;
        require_visible_name(&directory, name, stop)?;
        read_text(&directory, name, stop)
    }

    pub(crate) fn read(
        &self,
        path: &str,
        range: &ReadRange,
        stop: &impl Fn() -> bool,
    ) -> Result<ReadPage, Error> {
        let (parent, name) = split_file(path)?;
        let directory = self.directory(parent, stop)?;
        require_visible_name(&directory, name, stop)?;
        let text = read_text(&directory, name, stop)?;
        let revision = text_revision(&text);
        if range
            .revision
            .as_ref()
            .is_some_and(|expected| expected != &revision)
        {
            return Err(Error::ReadChanged);
        }
        let ReadPosition { first, offset } = range.start;
        let mut lines = text.lines().enumerate().skip(first.saturating_sub(1));
        let mut items = Vec::new();
        let mut continuation = None;
        for (number, line) in lines.by_ref().take(range.count.min(MAX_READ_LINES)) {
            if stop() {
                return Err(Error::Interrupted);
            }
            let line_number = number + 1;
            let start = if line_number == first { offset } else { 0 };
            if !line.is_char_boundary(start) {
                return Err(Error::InvalidReadOffset);
            }
            let (text, resume) = capped_line(line, line_number, start);
            items.push(Excerpt {
                path: path.into(),
                line: line_number,
                text,
            });
            if let Some(offset) = resume {
                continuation = Some(ReadPosition {
                    first: line_number,
                    offset,
                });
                break;
            }
        }
        if offset != 0 && items.is_empty() {
            return Err(Error::InvalidReadOffset);
        }
        let next = continuation.or_else(|| {
            lines.next().map(|(number, _)| ReadPosition {
                first: number + 1,
                offset: 0,
            })
        });
        Ok(ReadPage {
            items,
            truncated: next.is_some(),
            next,
            revision,
        })
    }

    pub(crate) fn search(
        &self,
        path: &str,
        options: &SearchOptions,
        stop: &impl Fn() -> bool,
    ) -> Result<SearchPage, Error> {
        let mut search = Search {
            options,
            items: Vec::new(),
            bytes: 0,
            truncated: false,
            incomplete: false,
            stop,
        };
        match self.directory(path, stop) {
            Ok(directory) => {
                // A scoped read must not ask Git to discover a repository above its directory.
                let ignored = (!self.scoped && !options.include_ignored)
                    .then(|| crate::workspace_git::ignored_untracked_paths(self.path(), stop))
                    .flatten();
                let skipped =
                    |entry: &str| ignored.as_ref().is_some_and(|paths| paths.contains(entry));
                let mut remaining = MAX_SCAN_ENTRIES;
                let complete = walk_entries(
                    &directory,
                    path,
                    &mut remaining,
                    stop,
                    true,
                    &|directory| {
                        !skipped(directory)
                            && (options.include_ignored
                                || !directory
                                    .rsplit('/')
                                    .next()
                                    .is_some_and(stage::build_output))
                            && options
                                .pattern
                                .as_ref()
                                .is_none_or(|pattern| pattern.may_descend(path, directory))
                            && options.after.as_ref().is_none_or(|after| {
                                path_order(directory, &after.path).is_ge()
                                    || after
                                        .path
                                        .strip_prefix(directory)
                                        .is_some_and(|suffix| suffix.starts_with('/'))
                            })
                    },
                    &mut |directory, name, entry| {
                        if search.bytes >= MAX_SEARCH_BYTES || search.items.len() == MAX_SEARCH_HITS
                        {
                            return Ok(false);
                        }
                        if !entry.directory
                            && !skipped(&entry.path)
                            && options
                                .after
                                .as_ref()
                                .is_none_or(|after| path_order(&entry.path, &after.path).is_ge())
                            && options
                                .pattern
                                .as_ref()
                                .is_none_or(|pattern| pattern.matches(path, &entry.path))
                        {
                            search.file(directory, name, &entry.path)?;
                        }
                        Ok(true)
                    },
                )?;
                search.truncated |= !complete;
                search.incomplete |= !complete && search.items.len() < MAX_SEARCH_HITS;
            }
            Err(error) if path == "." || error == Error::Interrupted => return Err(error),
            Err(_) => {
                let (parent, name) = split_file(path)?;
                let directory = self.directory(parent, stop)?;
                require_visible_name(&directory, name, stop)?;
                open_regular(&directory, name)?;
                if options
                    .pattern
                    .as_ref()
                    .is_none_or(|pattern| pattern.matches(parent, path))
                {
                    search.file(&directory, name, path)?;
                }
            }
        }
        let next = if search.truncated && search.items.len() == MAX_SEARCH_HITS {
            search.items.last().map(SearchMatch::cursor)
        } else {
            None
        };
        Ok(SearchPage {
            items: search.items,
            truncated: search.truncated,
            next,
            incomplete: search.incomplete,
        })
    }

    pub(crate) fn directory(&self, path: &str, stop: &impl Fn() -> bool) -> Result<Dir, Error> {
        if path == "." {
            return self.root.try_clone().map_err(|_| Error::Unavailable);
        }
        if !valid_path(path) {
            return Err(Error::InvalidPath);
        }
        let mut directory = self.root.try_clone().map_err(|_| Error::Unavailable)?;
        for name in path.split('/') {
            require_visible_name(&directory, name, stop)?;
            directory = open_directory(&directory, name)?;
        }
        Ok(directory)
    }
}

struct Search<'a, F> {
    options: &'a SearchOptions,
    items: Vec<SearchMatch>,
    bytes: usize,
    truncated: bool,
    incomplete: bool,
    stop: &'a F,
}

fn walk_entries(
    directory: &Dir,
    path: &str,
    remaining: &mut usize,
    stop: &impl Fn() -> bool,
    ordered: bool,
    descend: &impl Fn(&str) -> bool,
    visit: &mut impl FnMut(&Dir, &str, &Entry) -> Result<bool, Error>,
) -> Result<bool, Error> {
    let iterator = directory.entries().map_err(|_| Error::Unavailable)?;
    let entries: Box<dyn Iterator<Item = _>> = if ordered {
        // Bound the sort; report incomplete coverage instead of inventing
        // a continuation order for a directory we could not enumerate.
        let mut entries = Vec::new();
        for (index, entry) in iterator.enumerate() {
            if stop() {
                return Err(Error::Interrupted);
            }
            if index == MAX_SCAN_ENTRIES {
                return Ok(false);
            }
            entries.push(entry.map_err(|_| Error::Unavailable)?);
        }
        entries.sort_unstable_by_key(|entry| entry.file_name().to_string_lossy().into_owned());
        Box::new(entries.into_iter().map(Ok))
    } else {
        Box::new(iterator)
    };
    for entry in entries {
        if stop() {
            return Err(Error::Interrupted);
        }
        if *remaining == 0 {
            return Ok(false);
        }
        *remaining -= 1;
        let Ok(entry) = entry else { continue };
        let Some(visible) = visible_entry(directory, path, &entry) else {
            continue;
        };
        let name = entry.file_name();
        let Some(name) = name.to_str() else { continue };
        if !visit(directory, name, &visible)? {
            return Ok(false);
        }
        if visible.directory && descend(&visible.path) {
            if let Ok(child) = open_directory(directory, name) {
                if !walk_entries(
                    &child,
                    &visible.path,
                    remaining,
                    stop,
                    ordered,
                    descend,
                    visit,
                )? {
                    return Ok(false);
                }
            }
        }
    }
    Ok(true)
}

pub(crate) fn path_order(left: &str, right: &str) -> std::cmp::Ordering {
    left.split('/').cmp(right.split('/'))
}

impl<F: Fn() -> bool> Search<'_, F> {
    fn file(&mut self, directory: &Dir, name: &str, path: &str) -> Result<(), Error> {
        if self
            .options
            .suffix
            .as_ref()
            .is_some_and(|suffix| !path.ends_with(suffix))
        {
            return Ok(());
        }
        let text = match read_text(directory, name, self.stop) {
            Ok(text) => text,
            Err(Error::Interrupted) => return Err(Error::Interrupted),
            Err(Error::FileTooLarge) => {
                self.truncated = true;
                self.incomplete = true;
                return Ok(());
            }
            Err(_) => return Ok(()),
        };
        self.bytes += text.len();
        let revision = (self.options.context > 0).then(|| text_revision(&text));
        let lines: Vec<_> = text.lines().collect();
        for (number, line) in lines.iter().enumerate() {
            if (self.stop)() {
                return Err(Error::Interrupted);
            }
            if self
                .options
                .after
                .as_ref()
                .is_some_and(|after| after.path == path && number < after.line)
            {
                continue;
            }
            if let Some(at) = self.options.query.find(line) {
                if self.items.len() == MAX_SEARCH_HITS {
                    self.truncated = true;
                    return Ok(());
                }
                let (text, clipped) = excerpt(line, at);
                self.truncated |= clipped;
                self.incomplete |= clipped;
                self.items.push(SearchMatch {
                    context: revision
                        .as_ref()
                        .map(|_| search_context(&lines, number, at, self.options.context)),
                    revision: revision.clone(),
                    hit: Excerpt {
                        path: path.into(),
                        line: number + 1,
                        text,
                    },
                });
            }
        }
        Ok(())
    }
}

/// Returns the line from `start`, cut at the per-line limit with the position to resume from.
fn capped_line(line: &str, number: usize, start: usize) -> (String, Option<usize>) {
    let rest = &line[start..];
    let mut end = rest.len().min(MAX_READ_LINE_BYTES);
    while !rest.is_char_boundary(end) {
        end -= 1;
    }
    if end == rest.len() {
        return (rest.to_owned(), None);
    }
    (
        format!(
            "{}… [{} more bytes; read first={number} offset={} to continue]",
            &rest[..end],
            rest.len() - end,
            start + end
        ),
        Some(start + end),
    )
}

fn search_context(lines: &[&str], number: usize, at: usize, context: usize) -> String {
    use std::fmt::Write as _;
    let first = number.saturating_sub(context);
    let last = (number + context + 1).min(lines.len());
    let mut output = String::new();
    for (index, line) in lines[first..last].iter().enumerate() {
        let index = first + index;
        let (text, clipped) = excerpt(line, if index == number { at } else { 0 });
        let marker = if clipped { " (excerpt)" } else { "" };
        let _ = writeln!(output, "{}{marker}: {text}", index + 1);
    }
    output
}

pub(crate) fn valid_path(path: &str) -> bool {
    !path.is_empty()
        && path.len() <= MAX_PATH_BYTES
        && path.split('/').count() <= MAX_DEPTH
        && path.split('/').all(allowed_name)
}

pub(crate) fn automatic_write_path(path: &str) -> bool {
    valid_path(path)
        && !path
            .split('/')
            .any(|part| matches!(part.to_ascii_lowercase().as_str(), ".agents" | ".rexy"))
}

fn allowed_name(name: &str) -> bool {
    if name.is_empty()
        || name.ends_with(['.', ' '])
        || name
            .chars()
            .any(|ch| ch.is_control() || matches!(ch, ':' | '\\' | '~'))
    {
        return false;
    }
    let lower = name.to_uppercase().to_lowercase();
    let before_dot = lower.split('.').next().unwrap_or_default();
    let dos_device = matches!(
        before_dot,
        "con" | "prn" | "aux" | "nul" | "conin$" | "conout$"
    ) || (before_dot.starts_with("com") || before_dot.starts_with("lpt"))
        && before_dot[3..].chars().count() == 1
        && before_dot[3..]
            .chars()
            .all(|ch| ch.is_ascii_digit() || matches!(ch, '¹' | '²' | '³'));
    if dos_device
        || matches!(lower.as_str(), ".env" | ".envrc")
        || lower.starts_with(".env.")
        || lower.starts_with(".env-")
    {
        return false;
    }
    let private_name = matches!(
        lower.as_str(),
        ".aws"
            | ".codex"
            | ".docker"
            | ".git"
            | ".git-credentials"
            | ".rexy-input"
            | ".gnupg"
            | ".kube"
            | ".netrc"
            | ".npmrc"
            | ".pypirc"
            | ".ssh"
            | "credentials"
            | "credentials.json"
            | "secrets.json"
            | "secrets.yaml"
            | "secrets.yml"
            | "id_dsa"
            | "id_ecdsa"
            | "id_ed25519"
            | "id_rsa"
    );
    let private_extension = Path::new(&lower).extension().is_some_and(|extension| {
        ["env", "pem", "key", "p12", "pfx"]
            .iter()
            .any(|candidate| extension.eq_ignore_ascii_case(candidate))
    });
    let rexy_state = (lower.starts_with("offline-") || lower.starts_with("workspace-"))
        && lower.split_once('-').is_some_and(|(_, suffix)| {
            suffix.len() >= 72
                && suffix.as_bytes()[..64].iter().all(u8::is_ascii_hexdigit)
                && suffix[64..].starts_with(".sqlite3")
        });
    let shared_state = [
        "offline.sqlite3",
        "workspace.sqlite3",
        "rexy-shares-offline.sqlite3",
        "rexy-shares-workspace.sqlite3",
    ]
    .iter()
    .any(|filename| {
        lower == *filename
            || lower
                .strip_prefix(filename)
                .is_some_and(|suffix| matches!(suffix, "-wal" | "-shm" | "-journal"))
    });
    !(private_name
        || shared_state
        || private_extension
        || rexy_state
        || lower.starts_with("rexy-stage-")
        || lower.starts_with("rexy-edit-")
        || lower.starts_with("rexy-vm-")
        || lower.starts_with("rexy-win-")
        || matches!(
            lower.as_str(),
            "rexy-macos-sandbox" | "rexy-macos-dev-sandbox" | "rexy-windows-sandbox"
        ))
}

fn split_file(path: &str) -> Result<(&str, &str), Error> {
    if !valid_path(path) {
        return Err(Error::InvalidPath);
    }
    Ok(path.rsplit_once('/').unwrap_or((".", path)))
}

// Use the name returned by the filesystem. This prevents alternate spellings
// on case- and normalization-insensitive volumes from bypassing exclusions.
fn require_visible_name(parent: &Dir, name: &str, stop: &impl Fn() -> bool) -> Result<(), Error> {
    if stop() {
        return Err(Error::Interrupted);
    }
    parent
        .symlink_metadata(name)
        .map_err(|_| Error::Unavailable)?;
    for entry in parent
        .entries()
        .map_err(|_| Error::Unavailable)?
        .take(MAX_LOOKUP_ENTRIES)
    {
        if stop() {
            return Err(Error::Interrupted);
        }
        if entry.is_ok_and(|entry| entry.file_name() == name) {
            return Ok(());
        }
    }
    Err(Error::Unavailable)
}

fn plain(metadata: &Metadata) -> bool {
    #[cfg(windows)]
    {
        use cap_fs_ext::OsMetadataExt;
        const FILE_ATTRIBUTE_REPARSE_POINT: u32 = 0x0400;
        if metadata.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT != 0 {
            return false;
        }
    }
    !metadata.is_symlink()
}

fn open_directory(parent: &Dir, name: &str) -> Result<Dir, Error> {
    let directory = parent
        .open_dir_nofollow(name)
        .map_err(|_| Error::Unavailable)?;
    let metadata = directory.dir_metadata().map_err(|_| Error::Unavailable)?;
    if !plain(&metadata) {
        return Err(Error::Unavailable);
    }
    Ok(directory)
}

fn visible_entry(directory: &Dir, parent: &str, entry: &cap_std::fs::DirEntry) -> Option<Entry> {
    let name = entry.file_name();
    let name = name.to_str()?;
    let path = if parent == "." {
        name.to_owned()
    } else {
        format!("{parent}/{name}")
    };
    if !valid_path(&path) {
        return None;
    }
    let metadata = directory.symlink_metadata(name).ok()?;
    if !plain(&metadata) || !(metadata.is_dir() || metadata.is_file() && metadata.nlink() == 1) {
        return None;
    }
    Some(Entry {
        path,
        directory: metadata.is_dir(),
    })
}

pub(crate) fn text_revision(text: &str) -> String {
    use sha2::{Digest, Sha256};
    format!("{:x}", Sha256::digest(text.as_bytes()))
}

fn read_text(directory: &Dir, name: &str, stop: &impl Fn() -> bool) -> Result<String, Error> {
    let mut budget = MAX_FILE_BYTES + 1;
    read_text_limited(directory, name, &mut budget, stop)
}

pub(crate) fn read_text_limited(
    directory: &Dir,
    name: &str,
    budget: &mut usize,
    stop: &impl Fn() -> bool,
) -> Result<String, Error> {
    if stop() {
        return Err(Error::Interrupted);
    }
    let (file, metadata) = open_regular(directory, name)?;
    let limit = budget.saturating_sub(1).min(MAX_FILE_BYTES);
    if metadata.len() > limit as u64 {
        return Err(Error::FileTooLarge);
    }
    let mut file = file.take(limit as u64 + 1);
    let mut bytes = Vec::new();
    let mut chunk = [0; 8192];
    loop {
        if stop() {
            return Err(Error::Interrupted);
        }
        let count = file.read(&mut chunk).map_err(|_| Error::Unavailable)?;
        *budget -= count;
        if count == 0 {
            break;
        }
        if bytes.len() + count > limit {
            return Err(Error::FileTooLarge);
        }
        bytes.extend_from_slice(&chunk[..count]);
    }
    let text = String::from_utf8(bytes).map_err(|_| Error::NotText)?;
    if text
        .chars()
        .any(|ch| ch.is_control() && !matches!(ch, '\n' | '\r' | '\t'))
    {
        return Err(Error::NotText);
    }
    Ok(text)
}

fn open_regular(directory: &Dir, name: &str) -> Result<(cap_std::fs::File, Metadata), Error> {
    // Verify both the entry and the opened handle before reading any bytes.
    let metadata = directory
        .symlink_metadata(name)
        .map_err(|_| Error::Unavailable)?;
    check_regular(&metadata)?;
    let mut options = OpenOptions::new();
    options.read(true).follow(FollowSymlinks::No);
    #[cfg(unix)]
    options.nonblock(true);
    let file = directory
        .open_with(name, &options)
        .map_err(|_| Error::Unavailable)?;
    let metadata = file.metadata().map_err(|_| Error::Unavailable)?;
    check_regular(&metadata)?;
    Ok((file, metadata))
}

fn check_regular(metadata: &Metadata) -> Result<(), Error> {
    if !plain(metadata) || !metadata.is_file() || metadata.nlink() != 1 {
        return Err(Error::Unavailable);
    }
    Ok(())
}

fn excerpt(line: &str, at: usize) -> (String, bool) {
    let mut begin = at.saturating_sub(MAX_LINE_BYTES / 2);
    while !line.is_char_boundary(begin) {
        begin += 1;
    }
    let mut end = (begin + MAX_LINE_BYTES).min(line.len());
    while !line.is_char_boundary(end) {
        end -= 1;
    }
    (line[begin..end].to_owned(), begin > 0 || end < line.len())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn path_policy_rejects_special_and_private_names() {
        for name in [
            ".", "../src", "/file", "src//file", "src/..", "src/.", "a\\b", "src/data:private",
            ".GiT/config", "src/.ENV", ".env.local", ".aws/profile", ".envrc", "src/id_ed25519",
            "abs.key", "src/CON.txt", "src/NUL.txt", "file.", "file ",
            "OFFLIN~1/notes", "workspace-0000000000000000000000000000000000000000000000000000000000000000.sqlite3-wal",
        ] {
            assert!(!valid_path(name), "{name}");
        }
        assert!(valid_path("src/_example/data.rs"));
        assert!(valid_path("src/filé"));
    }

    #[cfg(unix)]
    #[test]
    fn reads_deny_links_within_and_outside_the_directory() -> io::Result<()> {
        let root = tempfile::tempdir()?;
        let project = root.path().join("project");
        let private = project.join(".ssh");
        std::fs::create_dir_all(&private)?;
        std::fs::write(private.join("file"), "private contents")?;
        std::fs::write(root.path().join("outside"), "outside contents")?;
        std::os::unix::fs::symlink(".ssh", project.join("shared"))?;
        std::os::unix::fs::symlink("../outside", project.join("download.txt"))?;
        std::fs::hard_link(private.join("file"), project.join("copy.txt"))?;
        let workspace = Workspace::open(&project)?;
        for alias in ["shared/file", "download.txt", "copy.txt"] {
            assert!(matches!(
                workspace.read(
                    alias,
                    &ReadRange {
                        start: ReadPosition {
                            first: 1,
                            offset: 0
                        },
                        count: 1,
                        revision: None,
                    },
                    &|| false
                ),
                Err(Error::Unavailable)
            ));
        }
        assert!(workspace
            .list(".", &|| false)
            .map_err(to_io)?
            .items
            .is_empty());
        assert!(workspace
            .list_matching(
                ".",
                &PathPattern::parse("**/*.txt").map_err(io::Error::other)?,
                &|| false
            )
            .map_err(to_io)?
            .items
            .is_empty());
        assert!(workspace
            .search(
                ".",
                &SearchOptions {
                    query: Query::Literals(vec!["contents".into()]),
                    suffix: None,
                    context: 0,
                    pattern: Some(PathPattern::parse("**/*").map_err(io::Error::other)?),
                    include_ignored: false,
                    after: None,
                },
                &|| false
            )
            .map_err(to_io)?
            .items
            .is_empty());
        Ok(())
    }

    #[cfg(unix)]
    fn to_io(error: Error) -> io::Error {
        io::Error::other(error.code())
    }
}
