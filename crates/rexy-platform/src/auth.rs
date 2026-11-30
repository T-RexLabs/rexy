use crate::{digest, random, Result};
use hmac::{Hmac, Mac};
use rusqlite::{params, Connection};
use serde::{Deserialize, Serialize};
use sha2::Sha256;
use std::{collections::HashSet, fs, io::Write as _, path::Path, sync::Mutex};
use subtle::ConstantTimeEq as _;

pub const OWNER: &str = "local:owner";
pub const PERSONAL_WORKSPACE: &str = "personal";
pub const SHARED_WORKSPACE: &str = "checkout";
pub const SHARED_PATH: &str = "/w/checkout";
pub const OPERATOR_HEADER: &str = "x-rexy-operator";

pub struct Operator {
    key: String,
    sessions: Mutex<HashSet<String>>,
}

impl Operator {
    pub fn initialize(directory: &Path) -> Result<Self> {
        let path = directory.join("operator-key");
        if !path.try_exists()? {
            let mut options = fs::OpenOptions::new();
            options.write(true).create_new(true);
            #[cfg(unix)]
            {
                use std::os::unix::fs::OpenOptionsExt as _;
                options.mode(0o600);
            }
            let mut file = options.open(&path)?;
            writeln!(file, "{}", random()?)?;
            file.sync_all()?;
        }
        let metadata = path.symlink_metadata()?;
        if !metadata.is_file() {
            return Err("Operator key must be a regular file".into());
        }
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt as _;
            if metadata.permissions().mode() & 0o077 != 0 {
                return Err("Operator key must be readable only by its owner".into());
            }
        }
        let key = fs::read_to_string(&path)?.trim().to_owned();
        if key.len() != 64 || !key.bytes().all(|byte| byte.is_ascii_hexdigit()) {
            return Err("Operator key is invalid".into());
        }
        Ok(Self {
            key,
            sessions: Mutex::default(),
        })
    }

    pub fn sign_in(&self, key: &str) -> Result<Option<String>> {
        if !secret_matches(&self.key, key.trim()) {
            return Ok(None);
        }
        let session = random()?;
        let mut sessions = self
            .sessions
            .lock()
            .map_err(|_| "Operator sessions are unavailable")?;
        if sessions.len() >= 32 {
            sessions.clear();
        }
        sessions.insert(session.clone());
        Ok(Some(session))
    }

    pub fn valid_session(&self, session: Option<&str>) -> bool {
        session.is_some_and(|value| {
            self.sessions
                .lock()
                .is_ok_and(|sessions| sessions.contains(value))
        })
    }

    pub fn sign_out(&self, session: Option<&str>) {
        if let Some(value) = session {
            if let Ok(mut sessions) = self.sessions.lock() {
                sessions.remove(value);
            }
        }
    }
}

pub fn require_private_directory(path: &Path) -> Result<()> {
    let metadata = path.symlink_metadata()?;
    if !metadata.is_dir() {
        return Err("Live connections require a private state directory".into());
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt as _;
        if metadata.permissions().mode() & 0o077 != 0 {
            return Err("Live connections require owner-only state directory permissions".into());
        }
    }
    Ok(())
}

pub fn initialize_local_memberships(db: &mut Connection) -> Result<()> {
    let transaction = db.transaction()?;
    transaction.execute_batch(
        "CREATE TABLE IF NOT EXISTS workspace_memberships (
            workspace TEXT NOT NULL, actor TEXT NOT NULL,
            active INTEGER NOT NULL CHECK(active IN (0, 1)),
            PRIMARY KEY(workspace,actor)
        );",
    )?;
    for workspace in [PERSONAL_WORKSPACE, SHARED_WORKSPACE] {
        transaction.execute(
            "INSERT OR IGNORE INTO workspace_memberships VALUES (?1, ?2, 1)",
            params![workspace, OWNER],
        )?;
    }
    transaction.commit()?;
    Ok(())
}

pub fn workspace_member(db: &Connection, workspace: &str, actor: &str) -> Result<bool> {
    Ok(db.query_row(
        "SELECT EXISTS(SELECT 1 FROM workspace_memberships
            WHERE workspace=?1 AND actor=?2 AND active=1)",
        params![workspace, actor],
        |row| row.get(0),
    )?)
}

#[derive(Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct Credentials {
    api: String,
    webhook: String,
    source: String,
}

impl Credentials {
    pub fn load(directory: &Path) -> Result<Self> {
        Ok(serde_json::from_slice(&fs::read(
            directory.join("connected-credentials.json"),
        )?)?)
    }

    pub fn initialize(directory: &Path) -> Result<Self> {
        let file = directory.join("connected-credentials.json");
        if file.try_exists()? {
            return Self::load(directory);
        }
        let credentials = Self {
            api: random()?,
            webhook: random()?,
            source: random()?,
        };
        let temporary = directory.join("connected-credentials.tmp");
        let mut options = fs::OpenOptions::new();
        options.write(true).create_new(true);
        #[cfg(unix)]
        {
            use std::os::unix::fs::OpenOptionsExt as _;
            options.mode(0o600);
        }
        match fs::remove_file(&temporary) {
            Err(error) if error.kind() != std::io::ErrorKind::NotFound => return Err(error.into()),
            _ => {}
        }
        let mut writer = options.open(&temporary)?;
        writer.write_all(&serde_json::to_vec(&credentials)?)?;
        writer.sync_all()?;
        drop(writer);
        fs::rename(temporary, file)?;
        Ok(credentials)
    }

    pub fn webhook(&self) -> &str {
        &self.webhook
    }
    pub fn source(&self) -> &str {
        &self.source
    }
    pub fn api_allowed(&self, token: &str) -> bool {
        secret_matches(&self.api, token)
    }
}

pub fn secret_matches(expected: &str, supplied: &str) -> bool {
    digest(expected.as_bytes())
        .as_bytes()
        .ct_eq(digest(supplied.as_bytes()).as_bytes())
        .into()
}

fn mac(key: &str, body: &[u8]) -> Result<Hmac<Sha256>> {
    let mut mac = Hmac::<Sha256>::new_from_slice(key.as_bytes())?;
    mac.update(body);
    Ok(mac)
}

pub fn sign(key: &str, body: &[u8]) -> Result<String> {
    Ok(hex::encode(mac(key, body)?.finalize().into_bytes()))
}

pub fn verifies(key: &str, signature: &str, body: &[u8]) -> bool {
    let Ok(bytes) = hex::decode(signature) else {
        return false;
    };
    mac(key, body).is_ok_and(|mac| mac.verify_slice(&bytes).is_ok())
}
