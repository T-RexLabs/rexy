//! Recognize a paste consisting entirely of local file names.

use crate::{
    images::{self, Paste},
    references::Target,
};
use rexy_protocol::{paths::valid_path, Reference, MAX_MESSAGE_BYTES};
use std::{
    io,
    path::{Path, PathBuf},
};

enum File {
    Workspace(String),
    ExternalImage(PathBuf),
}

pub(crate) fn files(root: &Path, text: &str) -> Option<io::Result<Paste>> {
    let paths = paths(root, text)?;
    Some(prepare(root, paths))
}

fn prepare(root: &Path, paths: Vec<File>) -> io::Result<Paste> {
    let mut paste = Paste::default();
    for file in paths {
        match file {
            File::Workspace(path) if images::supported(Path::new(&path)) => {
                paste.push_image(images::file(root, Path::new(&path))?)?;
            }
            File::ExternalImage(path) => {
                let base = path
                    .ancestors()
                    .last()
                    .ok_or_else(|| io::Error::other("Missing root"))?;
                let relative = path.strip_prefix(base).map_err(io::Error::other)?;
                paste.push_image(images::file(base, relative)?)?;
            }
            File::Workspace(path) => {
                paste.text.push_str(&Target::insertion(&Reference {
                    path,
                    directory: false,
                }));
                continue;
            }
        }
        paste.text.push(' ');
    }
    Ok(paste)
}

fn paths(root: &Path, text: &str) -> Option<Vec<File>> {
    if text.len() > MAX_MESSAGE_BYTES || text.trim().is_empty() {
        return None;
    }
    let mut files = Vec::new();
    for line in text.trim().lines() {
        // Try the literal name first. Finder can also quote or escape spaces.
        if let Some(path) = pasted_file(root, line) {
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
                files.push(pasted_file(root, &word)?);
            }
        }
        if files.len() > 32 {
            return None;
        }
    }
    Some(files)
}

fn pasted_file(root: &Path, name: &str) -> Option<File> {
    let decoded;
    let path = if name.starts_with("file://") {
        decoded = crate::editor::link_path(name)?;
        Path::new(decoded.as_ref())
    } else {
        Path::new(name)
    };
    let relative = if path.is_absolute() {
        if let Ok(relative) = path.strip_prefix(root) {
            relative
        } else {
            if !images::supported(path) || !path.is_file() {
                return None;
            }
            let canonical = path.canonicalize().ok()?;
            let relative = canonical.strip_prefix(canonical.ancestors().last()?).ok()?;
            let value = relative.to_str()?.replace(std::path::MAIN_SEPARATOR, "/");
            if !valid_path(&value) || path.symlink_metadata().ok()?.is_symlink() {
                return None;
            }
            return Some(File::ExternalImage(canonical));
        }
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
    Some(File::Workspace(value))
}
