use crate::{composer::Composer, images::Attachment};
use rexy_protocol::MAX_MESSAGE_BYTES;
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::{
    fs::{self, File, OpenOptions, TryLockError},
    io::{self, Read, Write},
    path::{Path, PathBuf},
};

pub(crate) struct Store {
    root: PathBuf,
    target: PathBuf,
    mode: &'static str,
}

#[derive(Debug, Deserialize, PartialEq, Serialize)]
pub(crate) struct Saved {
    pub(crate) text: String,
    pub(crate) cursor: usize,
    pub(crate) pending_id: Option<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub(crate) images: Vec<Attachment>,
}

impl Saved {
    pub(crate) fn current(editor: &Composer, pending: Option<&(String, String)>) -> Option<Self> {
        if editor.text.is_empty() {
            return None;
        }
        Some(Self {
            text: editor.text.clone(),
            cursor: editor.cursor,
            images: editor.images.clone(),
            pending_id: pending
                .filter(|(_, text)| text == &editor.text)
                .map(|(id, _)| id.clone()),
        })
    }
}

impl Store {
    pub(crate) fn new(state: Option<&Path>, target: &Path, mode: &'static str) -> io::Result<Self> {
        let root = state.map_or_else(rexy_protocol::state::default_state_dir, |path| {
            Ok(path.into())
        })?;
        let target = target
            .canonicalize()
            .or_else(|_| std::path::absolute(target))?;
        Ok(Self {
            root: root.join("drafts"),
            target,
            mode,
        })
    }

    /// Returns the state directory, target, and connection mode of this store.
    pub(crate) fn scope(&self) -> (&Path, &Path, &'static str) {
        let state = self.root.parent().unwrap_or(&self.root);
        (state, &self.target, self.mode)
    }

    pub(crate) fn load(&self, workspace: &str, session: &str) -> io::Result<Option<Saved>> {
        let path = self.path(workspace, session);
        let Some(mut draft) = read(&path)? else {
            return Ok(None);
        };
        let mut remaining = rexy_protocol::MAX_IMAGE_BYTES;
        for image in &mut draft.images {
            let file = File::open(path.with_extension(&image.digest))?;
            let mut url = String::new();
            file.take(remaining as u64 + 1).read_to_string(&mut url)?;
            if url.len() > remaining
                || format!("{:x}", Sha256::digest(url.as_bytes())) != image.digest
            {
                return Err(io::Error::other("Invalid saved image data"));
            }
            remaining -= url.len();
            image.url = std::rc::Rc::new(url);
        }
        Ok(Some(draft))
    }

    pub(crate) fn save(
        &self,
        workspace: &str,
        session: &str,
        expected: Option<&Saved>,
        draft: Option<&Saved>,
    ) -> io::Result<()> {
        let mut directory = fs::DirBuilder::new();
        directory.recursive(true);
        #[cfg(unix)]
        {
            use std::os::unix::fs::DirBuilderExt;
            directory.mode(0o700);
        }
        directory.create(&self.root)?;

        let path = self.path(workspace, session);
        let lock = OpenOptions::new()
            .create(true)
            .truncate(false)
            .write(true)
            .open(path.with_extension("lock"))?;
        lock.try_lock().map_err(|error| match error {
            TryLockError::WouldBlock => {
                io::Error::other("Another Rexy window is saving this draft")
            }
            TryLockError::Error(error) => error,
        })?;
        let result = self.save_locked(&path, expected, draft);
        // A child process can briefly hold a duplicate file descriptor. Release
        // the advisory lock here so the next keystroke can save immediately.
        lock.unlock()?;
        result
    }

    fn save_locked(
        &self,
        path: &Path,
        expected: Option<&Saved>,
        draft: Option<&Saved>,
    ) -> io::Result<()> {
        if read(path)?.as_ref() != expected {
            return Err(io::Error::other("Another Rexy window changed this draft"));
        }
        // Publish new snapshots before the draft refers to them. Ordinary typing
        // rewrites only the small draft record, even for large screenshots.
        let old = expected.map_or(&[][..], |saved| saved.images.as_slice());
        let new = draft.map_or(&[][..], |saved| saved.images.as_slice());
        for image in new {
            if !old.iter().any(|a| a.digest == image.digest) {
                let mut file = tempfile::NamedTempFile::new_in(&self.root)?;
                file.write_all(image.url.as_bytes())?;
                file.persist(path.with_extension(&image.digest))
                    .map_err(|error| error.error)?;
            }
        }
        if let Some(draft) = draft {
            let mut file = tempfile::NamedTempFile::new_in(&self.root)?;
            serde_json::to_writer(&mut file, draft)?;
            file.flush()?;
            file.persist(path).map_err(|error| error.error)?;
        } else {
            fs::remove_file(path)?;
        }
        for image in old {
            if !new.iter().any(|a| a.digest == image.digest) {
                let _ = fs::remove_file(path.with_extension(&image.digest));
            }
        }
        Ok(())
    }

    fn path(&self, workspace: &str, session: &str) -> PathBuf {
        let mut digest = Sha256::new();
        digest.update(self.mode);
        digest.update([0]);
        digest.update(self.target.as_os_str().as_encoded_bytes());
        digest.update([0]);
        digest.update(workspace);
        digest.update([0]);
        digest.update(session);
        self.root.join(format!("{:x}.json", digest.finalize()))
    }
}

fn read(path: &Path) -> io::Result<Option<Saved>> {
    const READ_LIMIT: usize = MAX_MESSAGE_BYTES * 6 + 1_024;
    let metadata = match fs::symlink_metadata(path) {
        Ok(metadata) => metadata,
        Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(None),
        Err(error) => return Err(error),
    };
    if !metadata.is_file() {
        return Err(io::Error::other("Draft is not a regular file"));
    }
    let file = match File::open(path) {
        Ok(file) => file,
        Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(None),
        Err(error) => return Err(error),
    };
    let draft: Saved = serde_json::from_reader(file.take(READ_LIMIT as u64))?;
    if draft.text.len() > MAX_MESSAGE_BYTES
        || !draft.text.is_char_boundary(draft.cursor)
        || draft
            .pending_id
            .as_ref()
            .is_some_and(|id| id.len() != 32 || !id.bytes().all(|byte| byte.is_ascii_hexdigit()))
    {
        return Err(io::Error::other("Invalid saved prompt draft"));
    }
    if draft.images.len() > rexy_protocol::MAX_IMAGES {
        return Err(io::Error::other("Too many saved images"));
    }
    let mut end = 0;
    for (index, image) in draft.images.iter().enumerate() {
        let marker = format!("[Image #{}]", index + 1);
        if image.digest.len() != 64
            || !image.digest.bytes().all(|b| b.is_ascii_hexdigit())
            || image.start < end
            || image.start > draft.text.len()
            || draft.text.get(image.start..image.end()) != Some(marker.as_str())
            || (image.start < draft.cursor && draft.cursor < image.end())
        {
            return Err(io::Error::other("Invalid saved image reference"));
        }
        end = image.end();
    }
    Ok(Some(draft))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn recovering_drafts_preserves_workspace_scope_and_rejects_stale_writes() -> io::Result<()> {
        let root = tempfile::tempdir()?;
        let draft = Saved {
            text: "ö\nDraft".into(),
            cursor: 2,
            pending_id: None,
            images: Vec::new(),
        };
        Store::new(Some(root.path()), root.path(), "offline")?.save(
            "/one",
            "main",
            None,
            Some(&draft),
        )?;
        let reopened = Store::new(Some(root.path()), root.path(), "offline")?;
        assert_eq!(reopened.load("/one", "main")?.as_ref(), Some(&draft));
        assert!(reopened.load("/two", "main")?.is_none());
        assert!(reopened.load("/one", "other")?.is_none());
        assert!(reopened.save("/one", "main", None, Some(&draft)).is_err());
        reopened.save("/one", "main", Some(&draft), None)?;
        assert!(reopened.load("/one", "main")?.is_none());
        Ok(())
    }
}
