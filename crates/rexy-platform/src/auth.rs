use crate::{digest, random, Result};
use hmac::{Hmac, Mac};
use serde::{Deserialize, Serialize};
use sha2::Sha256;
use std::{fs, io::Write as _, path::Path};
use subtle::ConstantTimeEq as _;

pub const OWNER: &str = "local:owner";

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
