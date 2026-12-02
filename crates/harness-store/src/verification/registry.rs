use super::{Contract, Error, SCHEMA};
use crate::{history::payload_digest, ContractPin};
use serde::Deserialize;
use std::{
    collections::{BTreeMap, BTreeSet},
    fs::File,
    io::Read,
    path::{Component, Path, PathBuf},
};

const REGISTRY_MAX_BYTES: u64 = 131_072;
const EXECUTABLE_MAX_BYTES: u64 = 67_108_864;

/// A host-owned set of approved revisions loaded from a trusted directory.
pub struct Registry {
    directory: PathBuf,
    contracts: Vec<Approved>,
    active: BTreeMap<String, String>,
}

pub(crate) struct Approved {
    pub contract: Contract,
    pub digest: String,
}

// Non-Unix hosts still verify approved bytes, but do not launch the verifier.
#[cfg_attr(not(unix), allow(dead_code))]
pub(super) struct Program<'a> {
    pub entrypoint: Vec<u8>,
    pub artifacts: Vec<(&'a str, Vec<u8>)>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Manifest {
    schema: u32,
    contracts: Vec<Contract>,
    active: Vec<Active>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Active {
    id: String,
    revision: String,
}

impl Registry {
    /// Opens `registry.json` under a directory controlled by the harness owner.
    ///
    /// The directory is a configuration input of the trusted host. Never choose it
    /// from a goal request, model output, plugin, or candidate checkout.
    ///
    /// # Errors
    ///
    /// Returns an error if the manifest is unreadable, invalid, or ambiguous.
    pub fn open(directory: impl AsRef<Path>) -> Result<Self, Error> {
        let directory = directory
            .as_ref()
            .canonicalize()
            .map_err(Error::RegistryIo)?;
        let manifest = bounded_file(&directory.join("registry.json"), REGISTRY_MAX_BYTES)
            .map_err(Error::RegistryIo)?;
        let manifest: Manifest = serde_json::from_slice(&manifest)?;
        if manifest.schema != SCHEMA {
            return Err(Error::InvalidRegistry("schema"));
        }

        let mut seen = BTreeSet::new();
        let mut contracts = Vec::new();
        for contract in manifest.contracts {
            if !valid_contract(&contract)
                || !seen.insert((contract.id.clone(), contract.revision.clone()))
            {
                return Err(Error::InvalidRegistry("contract"));
            }
            let digest = payload_digest(&serde_json::to_vec(&contract)?);
            contracts.push(Approved { contract, digest });
        }

        let mut active = BTreeMap::new();
        for selection in manifest.active {
            if !seen.contains(&(selection.id.clone(), selection.revision.clone()))
                || active.insert(selection.id, selection.revision).is_some()
            {
                return Err(Error::InvalidRegistry("active revision"));
            }
        }
        Ok(Self {
            directory,
            contracts,
            active,
        })
    }

    /// Returns the active contract pin for a new goal.
    #[must_use]
    pub fn active_pin(&self, id: &str) -> Option<ContractPin<'_>> {
        let revision = self.active.get(id)?;
        self.pin(id, revision)
    }

    /// Returns a pin by approved revision name.
    #[must_use]
    pub fn pin(&self, id: &str, revision: &str) -> Option<ContractPin<'_>> {
        let approved = self
            .contracts
            .iter()
            .find(|entry| entry.contract.id == id && entry.contract.revision == revision)?;
        Some(ContractPin {
            id: &approved.contract.id,
            digest: &approved.digest,
        })
    }

    /// Checks the active revision and its executable digests without running it.
    ///
    /// # Errors
    ///
    /// Returns a diagnostic code if an active approval or artifact is unavailable.
    pub fn check_active(&self, id: &str) -> Result<(), &'static str> {
        self.checked_contract(id, None).map(|_| ())
    }

    /// Identifies retained revisions with missing or changed verifier artifacts.
    ///
    /// Checks only revisions that are not the active selection. Reads and checks
    /// the approved bytes without starting a verifier process.
    pub fn unavailable_retained(&self) -> impl Iterator<Item = (&Contract, &'static str)> {
        self.contracts
            .iter()
            .filter(|entry| self.active.get(&entry.contract.id) != Some(&entry.contract.revision))
            .filter_map(|entry| {
                self.executable(entry)
                    .err()
                    .map(|error| (&entry.contract, error))
            })
    }

    /// Identifies approved revisions with missing or changed verifier artifacts.
    pub fn unavailable(&self) -> impl Iterator<Item = (&Contract, &'static str)> {
        self.contracts.iter().filter_map(|entry| {
            self.executable(entry)
                .err()
                .map(|error| (&entry.contract, error))
        })
    }

    /// Reads the canonical pin and metadata after checking the approved artifacts.
    ///
    /// The active revision is selected when `revision` is absent.
    ///
    /// # Errors
    /// Returns a diagnostic if the approval or any artifact is unavailable.
    pub fn checked_contract(
        &self,
        id: &str,
        revision: Option<&str>,
    ) -> Result<(ContractPin<'_>, &Contract), &'static str> {
        let revision = revision
            .or_else(|| self.active.get(id).map(String::as_str))
            .ok_or("unapproved_contract")?;
        let approved = self
            .contracts
            .iter()
            .find(|entry| entry.contract.id == id && entry.contract.revision == revision)
            .ok_or("unapproved_contract")?;
        self.executable(approved)?;
        Ok((
            ContractPin {
                id: &approved.contract.id,
                digest: &approved.digest,
            },
            &approved.contract,
        ))
    }

    pub(crate) fn by_digest(&self, id: &str, digest: &str) -> Option<&Approved> {
        self.contracts
            .iter()
            .find(|entry| entry.contract.id == id && entry.digest == digest)
    }

    /// Returns metadata for an exact approved pin without loading its artifacts.
    #[must_use]
    pub fn contract_for_pin(&self, pin: ContractPin<'_>) -> Option<&Contract> {
        self.by_digest(pin.id, pin.digest)
            .map(|entry| &entry.contract)
    }

    /// Runs an evaluator artifact named by a host, using only approved bytes from the exact pin.
    ///
    /// # Errors
    ///
    /// Returns a diagnostic if the artifact is absent, changed, or fails to run.
    pub fn evaluate(
        &self,
        pin: ContractPin<'_>,
        name: &str,
        input: Vec<u8>,
        timeout: std::time::Duration,
    ) -> Result<Vec<u8>, &'static str> {
        let contract = self.contract_for_pin(pin).ok_or("unapproved_contract")?;
        let evaluator = contract
            .artifacts
            .iter()
            .find(|artifact| artifact.runtime_name() == name)
            .ok_or("task_evaluator_unavailable")?;
        let entrypoint = self.read_artifact(&evaluator.file, &evaluator.digest)?;
        super::process::run(
            &Program {
                entrypoint,
                artifacts: Vec::new(),
            },
            input,
            timeout,
            false,
        )
    }

    pub(super) fn executable<'a>(
        &self,
        approved: &'a Approved,
    ) -> Result<Program<'a>, &'static str> {
        let entrypoint = self.read_artifact(
            &approved.contract.executable,
            &approved.contract.verifier_digest,
        )?;
        let mut artifacts = Vec::with_capacity(approved.contract.artifacts.len());
        for artifact in &approved.contract.artifacts {
            let bytes = self.read_artifact(&artifact.file, &artifact.digest)?;
            artifacts.push((artifact.runtime_name(), bytes));
        }
        Ok(Program {
            entrypoint,
            artifacts,
        })
    }

    fn read_artifact(&self, file: &str, digest: &str) -> Result<Vec<u8>, &'static str> {
        let path = self.directory.join(file);
        let meta = path
            .symlink_metadata()
            .map_err(|_| "verifier_unavailable")?;
        if !meta.file_type().is_file() {
            return Err("verifier_unavailable");
        }
        let bytes =
            bounded_file(&path, EXECUTABLE_MAX_BYTES).map_err(|_| "verifier_unavailable")?;
        if payload_digest(&bytes) != digest {
            return Err("verifier_digest_mismatch");
        }
        Ok(bytes)
    }
}

fn valid_contract(contract: &Contract) -> bool {
    let checks: BTreeSet<_> = contract.required_checks.iter().collect();
    let mut stored_filenames = BTreeSet::from(["verifier", contract.executable.as_str()]);
    let mut runtime_filenames = stored_filenames.clone();
    let artifacts_valid = contract.artifacts.len() <= 4
        && contract.artifacts.iter().all(|artifact| {
            valid_filename(&artifact.file)
                && stored_filenames.insert(&artifact.file)
                && valid_filename(artifact.runtime_name())
                && runtime_filenames.insert(artifact.runtime_name())
                && valid_digest(&artifact.digest)
        });
    contract.schema == SCHEMA
        && contract.goal_kind.valid()
        && valid_filename(&contract.executable)
        && valid_digest(&contract.verifier_digest)
        && artifacts_valid
        && !checks.is_empty()
        && checks.len() == contract.required_checks.len()
        && checks.iter().all(|id| present(id))
        && [
            &contract.id,
            &contract.revision,
            &contract.collector.id,
            &contract.collector.version,
            &contract.evidence_schema,
            &contract.approval.owner,
            &contract.approval.reference,
        ]
        .into_iter()
        .all(|value| present(value))
}

fn valid_filename(name: &str) -> bool {
    let mut path = Path::new(name).components();
    matches!(path.next(), Some(Component::Normal(_)))
        && path.next().is_none()
        && !name.contains(['/', '\\'])
}

fn valid_digest(value: &str) -> bool {
    value.strip_prefix("sha256:").is_some_and(|digest| {
        digest.len() == 64
            && digest
                .bytes()
                .all(|byte| byte.is_ascii_digit() || (b'a'..=b'f').contains(&byte))
    })
}

fn present(value: &str) -> bool {
    !value.trim().is_empty() && value.len() <= 256
}

fn bounded_file(path: &Path, maximum: u64) -> std::io::Result<Vec<u8>> {
    let mut bytes = Vec::new();
    File::open(path)?
        .take(maximum + 1)
        .read_to_end(&mut bytes)?;
    if bytes.len() as u64 > maximum {
        return Err(std::io::Error::other("file exceeds approved byte limit"));
    }
    Ok(bytes)
}
