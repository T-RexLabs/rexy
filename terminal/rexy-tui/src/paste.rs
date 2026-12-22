//! Recognize a paste consisting entirely of local file names.

use crate::references::Target;
use rexy_protocol::{paths::valid_path, Reference, MAX_MESSAGE_BYTES};
use std::path::Path;

pub(crate) fn references(root: &Path, text: &str) -> Option<String> {
    let paths = paths(root, text)?;
    Some(
        paths
            .into_iter()
            .map(|path| {
                Target::insertion(&Reference {
                    path,
                    directory: false,
                })
            })
            .collect(),
    )
}

fn paths(root: &Path, text: &str) -> Option<Vec<String>> {
    if text.len() > MAX_MESSAGE_BYTES || text.trim().is_empty() {
        return None;
    }
    let mut files = Vec::new();
    for line in text.trim().lines() {
        // Try the literal name first. Finder can also quote or escape spaces.
        if let Some(path) = workspace_file(root, line) {
            files.push(path);
        } else {
            if line.contains('#') {
                return None;
            }
            let words = shlex::split(line)?;
            if words.is_empty() || words.len() + files.len() > 32 {
                return None;
            }
            for word in words {
                files.push(workspace_file(root, &word)?);
            }
        }
        if files.len() > 32 {
            return None;
        }
    }
    Some(files)
}

fn workspace_file(root: &Path, name: &str) -> Option<String> {
    let decoded;
    let path = if name.starts_with("file://") {
        decoded = crate::editor::link_path(name)?;
        Path::new(decoded.as_ref())
    } else {
        Path::new(name)
    };
    let relative = if path.is_absolute() {
        path.strip_prefix(root).ok()?
    } else {
        path.strip_prefix(".").unwrap_or(path)
    };
    let value = relative.to_str()?.replace(std::path::MAIN_SEPARATOR, "/");
    if !valid_path(&value)
        || value.contains('"')
        || !value.contains(['/', '.']) && !path.is_absolute()
    {
        return None;
    }
    let candidate = root.join(relative);
    if candidate.canonicalize().ok()? != candidate || !candidate.is_file() {
        return None;
    }
    Some(value)
}
