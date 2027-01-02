mod oauth;
mod vault;

use base64::{engine::general_purpose::URL_SAFE_NO_PAD, Engine};
use clap::Subcommand;
use harness_runtime::model::{self, ChatGpt, Provider};
use serde::{Deserialize, Serialize};
use std::{
    collections::BTreeMap,
    time::{Duration, Instant, SystemTime, UNIX_EPOCH},
};

type Failure = super::Failure;

const RESOURCE: &str = "https://api.openai.com/v1";
const PLAN_SCOPE: &str = "chatgpt.tokens.use.direct";
const SCOPE: &str = "openid profile email offline_access resource.invoke chatgpt.tokens.use.direct";
const DEFAULT_ACCOUNT: &str = "default";
const MAX_ACCOUNTS: usize = 16;

#[derive(Subcommand)]
pub(crate) enum Command {
    /// Sign in with `ChatGPT` in the system browser.
    Login {
        /// Local label for this `ChatGPT` registration.
        #[arg(long, default_value = DEFAULT_ACCOUNT)]
        account: String,
    },
    /// Refresh an existing `ChatGPT` grant without signing out or displaying tokens.
    Renew {
        /// Local label for this registration.
        #[arg(long, default_value = DEFAULT_ACCOUNT)]
        account: String,
    },
    /// Revoke a `ChatGPT` session and remove its local tokens.
    Logout {
        /// Local label for the `ChatGPT` registration.
        #[arg(long, default_value = DEFAULT_ACCOUNT)]
        account: String,
    },
    /// List local `ChatGPT` registrations.
    Accounts,
    /// Fetch the list of models for a signed-in account.
    Models {
        /// Local label for the `ChatGPT` registration.
        #[arg(long, default_value = DEFAULT_ACCOUNT)]
        account: String,
    },
}

#[derive(Clone, Deserialize, Serialize)]
struct Identity {
    issuer: String,
    subject: String,
    client: String,
    email: Option<String>,
}

#[derive(Deserialize, Serialize)]
struct StoredAccount {
    identity: Identity,
    credential: Option<Credential>,
}

#[derive(Deserialize, Serialize)]
struct Credential {
    access: String,
    refresh: String,
    id: String,
    expires_at: u64,
    scopes: Vec<String>,
}

impl Credential {
    fn from_response(
        response: oauth::Tokens,
        previous: Option<&Self>,
        received: u64,
    ) -> Result<Self, Failure> {
        let scopes = response.scope.map_or_else(
            || previous.map_or_else(Vec::new, |credential| credential.scopes.clone()),
            |scope| scope.split_ascii_whitespace().map(str::to_owned).collect(),
        );
        if !scopes.iter().any(|scope| scope == PLAN_SCOPE) {
            return Err("ChatGPT plan usage was not granted to Rexy.".into());
        }
        if !response.token_type.eq_ignore_ascii_case("bearer")
            || response.expires_in == 0
            || response.expires_in > 31_536_000
            || !valid_token(&response.access_token)
        {
            return Err("OpenAI returned an invalid access token.".into());
        }
        let refresh = response
            .refresh_token
            .or_else(|| previous.map(|credential| credential.refresh.clone()))
            .filter(|token| valid_token(token))
            .ok_or("OpenAI returned no usable refresh token.")?;
        let id = match previous {
            Some(credential) => credential.id.clone(),
            None => response
                .id_token
                .filter(|token| valid_token(token))
                .ok_or("OpenAI returned no usable identity token.")?,
        };
        Ok(Self {
            access: response.access_token,
            refresh,
            id,
            expires_at: received.saturating_add(response.expires_in),
            scopes,
        })
    }
}

impl Identity {
    fn matches(&self, other: &Self) -> bool {
        self.issuer == other.issuer && self.subject == other.subject && self.client == other.client
    }

    fn registration(&self) -> String {
        format!("{}\0{}\0{}", self.issuer, self.client, self.subject)
    }
}

pub(crate) fn run(command: Command) -> Result<(), Failure> {
    let vault = vault::Vault::local()?;
    let agent = agent();
    match command {
        Command::Login { account } => login(&vault, &agent, &account),
        Command::Renew { account } => {
            let identity = selected(&vault, &account)?;
            token_for(
                &vault,
                &agent,
                &account,
                &identity,
                oauth::HTTP_TIMEOUT,
                TokenUse::Renew,
            )?;
            Ok(())
        }
        Command::Logout { account } => logout(&vault, &agent, &account),
        Command::Accounts => {
            let transaction = vault.lock(deadline())?;
            if transaction.accounts.entries.is_empty() {
                println!("No ChatGPT accounts registered.");
            }
            for (label, entry) in &transaction.accounts.entries {
                let email = entry.identity.email.as_deref().unwrap_or_default();
                let status = if entry.credential.is_some() {
                    "signed in"
                } else {
                    "signed out"
                };
                println!("{label}\t{}\t{status}", display(email));
            }
            Ok(())
        }
        Command::Models { account } => {
            let identity = selected(&vault, &account)?;
            let token = active_token(&vault, &agent, &account, &identity, oauth::HTTP_TIMEOUT)?;
            for model in oauth::models(&agent, &token, oauth::HTTP_TIMEOUT)? {
                println!("{}\t{}", display(&model.slug), display(&model.display_name));
            }
            Ok(())
        }
    }
}

/// Returns locally signed-in account labels without making remote requests.
pub(crate) fn signed_in_accounts() -> Result<Vec<String>, Failure> {
    if !crate::config::default_state_dir()?
        .join("credentials")
        .is_dir()
    {
        return Ok(Vec::new());
    }
    let vault = vault::Vault::local()?;
    let store = vault.lock(deadline())?;
    Ok(store
        .accounts
        .entries
        .iter()
        .filter(|(_, account)| account.credential.is_some())
        .map(|(label, _)| label.clone())
        .collect())
}

pub(crate) fn setup_models() -> Result<Option<Vec<rexy_protocol::ChatGptModel>>, Failure> {
    let Some(registration) = account_registration(DEFAULT_ACCOUNT)? else {
        return Ok(None);
    };
    account_catalog(DEFAULT_ACCOUNT, &registration, oauth::HTTP_TIMEOUT * 2)
        .map(|catalog| Some(catalog.models))
}

pub(crate) struct AccountCatalog {
    pub(crate) models: Vec<rexy_protocol::ChatGptModel>,
    pub(crate) windows: BTreeMap<String, u32>,
}

pub(crate) fn account_registration(account: &str) -> Result<Option<String>, Failure> {
    let vault = vault::Vault::local()?;
    Ok(signed_in_identity(&vault, account, deadline())?.map(|identity| identity.registration()))
}

pub(crate) fn account_catalog(
    account: &str,
    registration: &str,
    timeout: Duration,
) -> Result<AccountCatalog, Failure> {
    let models = load_account_models(account, registration, timeout)?;
    let mut windows = BTreeMap::new();
    let models = models
        .into_iter()
        .filter(|model| {
            !model.slug.is_empty()
                && model.slug.len() <= 256
                && !model
                    .slug
                    .chars()
                    .any(|ch| ch.is_control() || ch.is_whitespace())
        })
        .map(|model| {
            if let Some(window) = model.context_window.filter(|window| *window > 0) {
                windows.insert(model.slug.clone(), window);
            }
            let label = display(&model.display_name);
            let label = if label.is_empty() {
                model.slug.clone()
            } else {
                label
            };
            rexy_protocol::ChatGptModel {
                id: model.slug,
                label,
                reasoning_efforts: catalog_efforts(model.supported_reasoning_levels),
                supports_reasoning_summaries: model.supports_reasoning_summaries,
            }
        })
        .collect();
    Ok(AccountCatalog { models, windows })
}

fn catalog_efforts(levels: Vec<oauth::ReasoningLevel>) -> Vec<String> {
    let mut efforts = Vec::new();
    for level in levels {
        let effort = level.effort;
        if !effort.is_empty()
            && effort.len() <= 16
            && effort != "default"
            && effort
                .bytes()
                .all(|byte| byte.is_ascii_lowercase() || byte.is_ascii_digit() || byte == b'-')
            && !efforts.contains(&effort)
        {
            efforts.push(effort);
            if efforts.len() == 16 {
                break;
            }
        }
    }
    efforts
}

fn load_account_models(
    account: &str,
    registration: &str,
    timeout: Duration,
) -> Result<Vec<oauth::Model>, Failure> {
    let until = Instant::now() + timeout;
    let vault = vault::Vault::local()?;
    let identity = signed_in_identity(&vault, account, until)?
        .filter(|identity| identity.registration() == registration)
        .ok_or("The ChatGPT registration is no longer available.")?;
    let agent = agent();
    let token = active_token(
        &vault,
        &agent,
        account,
        &identity,
        until.saturating_duration_since(Instant::now()),
    )?;
    let remaining = until.saturating_duration_since(Instant::now());
    if remaining.is_zero() {
        return Err(model::Error::new("provider_deadline").into());
    }
    oauth::models(&agent, &token, remaining)
}

pub(crate) fn provider(
    model: String,
    account: Option<&str>,
    reasoning_effort: Option<&str>,
    instructions: &str,
    context_window: Option<u32>,
    summaries: bool,
) -> Result<Box<dyn Provider + Send>, Failure> {
    let account = account.unwrap_or(DEFAULT_ACCOUNT).to_owned();
    let vault = vault::Vault::local()?;
    let identity = selected(&vault, &account)?;
    let registration = identity.registration();
    let agent = agent();
    let provider = ChatGpt::configured(model, &registration, instructions, move |timeout| {
        active_token(&vault, &agent, &account, &identity, timeout)
            .map_err(|_| model::Error::new("chatgpt_account_needs_attention"))
    })?
    .with_account_context_window(context_window)
    .with_reasoning_summaries(summaries)
    .with_reasoning_effort(reasoning_effort)?;
    Ok(Box::new(provider))
}

fn selected(vault: &vault::Vault, label: &str) -> Result<Identity, Failure> {
    signed_in_identity(vault, label, deadline())?
        .ok_or_else(|| format!("Run rexy login --account {label} first.").into())
}

fn signed_in_identity(
    vault: &vault::Vault,
    label: &str,
    until: Instant,
) -> Result<Option<Identity>, Failure> {
    require_label(label)?;
    let store = vault.lock(until)?;
    Ok(store
        .accounts
        .entries
        .get(label)
        .filter(|entry| entry.credential.is_some())
        .map(|entry| entry.identity.clone()))
}

#[derive(Clone, Copy)]
enum TokenUse {
    Request,
    Renew,
}

impl TokenUse {
    fn can_reuse(self, expires_at: u64, now: u64) -> bool {
        matches!(self, Self::Request) && expires_at > now.saturating_add(45)
    }
}

fn active_token(
    vault: &vault::Vault,
    agent: &ureq::Agent,
    label: &str,
    identity: &Identity,
    timeout: Duration,
) -> Result<String, Failure> {
    token_for(vault, agent, label, identity, timeout, TokenUse::Request)
}

fn token_for(
    vault: &vault::Vault,
    agent: &ureq::Agent,
    label: &str,
    identity: &Identity,
    timeout: Duration,
    usage: TokenUse,
) -> Result<String, Failure> {
    // Hold the vault lock through the exchange and save. Another process
    // must not reuse a refresh token while the provider rotates it.
    let limit = Instant::now() + timeout.min(oauth::HTTP_TIMEOUT);
    let mut store = vault.lock(limit)?;
    let entry = store
        .accounts
        .entries
        .get_mut(label)
        .filter(|entry| entry.identity.matches(identity))
        .ok_or("ChatGPT account registration changed.")?;
    let credential = entry
        .credential
        .as_ref()
        .ok_or("ChatGPT account is signed out.")?;
    let now = now();
    if usage.can_reuse(credential.expires_at, now) {
        return Ok(credential.access.clone());
    }
    let remaining = limit.saturating_duration_since(Instant::now());
    if remaining.is_zero() {
        return Err("The ChatGPT credential refresh timed out.".into());
    }
    let response = oauth::refresh(agent, &identity.client, credential, remaining)?;
    let credential = Credential::from_response(response, Some(credential), now)?;
    let token = credential.access.clone();
    entry.credential = Some(credential);
    store.save()?;
    Ok(token)
}

fn login(vault: &vault::Vault, agent: &ureq::Agent, label: &str) -> Result<(), Failure> {
    require_label(label)?;
    let (host, existing) = {
        let mut store = vault.lock(deadline())?;
        let existing = store
            .accounts
            .entries
            .get(label)
            .map(|entry| entry.identity.clone());
        if existing.is_none() && store.accounts.entries.len() >= MAX_ACCOUNTS {
            return Err("The ChatGPT registration limit is reached.".into());
        }
        if store.accounts.host.is_empty() {
            store.accounts.host = host_id()?;
            store.save()?;
        }
        (store.accounts.host.clone(), existing)
    };
    let attempt = oauth::Attempt::start()?;
    let code = attempt.authorize(&host, existing.as_ref())?;
    let mut store = vault.lock(deadline())?;
    if existing.is_none() && store.accounts.entries.contains_key(label) {
        return Err("This label was registered during sign-in. Choose a different label.".into());
    }
    let (response, identity) = attempt.exchange(agent, &code)?;
    if existing
        .as_ref()
        .is_some_and(|existing| !existing.matches(&identity))
    {
        return Err(
            "ChatGPT returned a different account. Choose a different registration label.".into(),
        );
    }
    let credential = Credential::from_response(response, None, now())?;
    store.accounts.entries.insert(
        label.into(),
        StoredAccount {
            identity,
            credential: Some(credential),
        },
    );
    store.save()?;
    println!("Signed in with ChatGPT as {label}.");
    Ok(())
}

fn logout(vault: &vault::Vault, agent: &ureq::Agent, label: &str) -> Result<(), Failure> {
    require_label(label)?;
    let mut store = vault.lock(deadline())?;
    let entry = store
        .accounts
        .entries
        .get_mut(label)
        .ok_or("ChatGPT account label is unavailable.")?;
    let Some(credentials) = entry.credential.as_ref() else {
        println!("{label} is already signed out.");
        return Ok(());
    };
    let revoked = oauth::revoke(agent, &entry.identity.client, &credentials.refresh);
    entry.credential = None;
    store.save()?;
    println!("Signed out of {label}.");
    if !revoked {
        eprintln!("Remote revocation could not be confirmed. You can disconnect Rexy in ChatGPT settings.");
    }
    Ok(())
}

fn require_label(label: &str) -> Result<(), Failure> {
    if label.is_empty()
        || label.len() > 48
        || !label
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'_' | b'-'))
    {
        return Err(
            "Use an account label of up to 48 letters, digits, dashes, or underscores.".into(),
        );
    }
    Ok(())
}

fn valid_token(token: &str) -> bool {
    !token.is_empty()
        && token.len() <= 32_768
        && token
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || b"-._~+/=".contains(&byte))
}

fn agent() -> ureq::Agent {
    ureq::AgentBuilder::new().redirects(0).build()
}
fn deadline() -> Instant {
    Instant::now() + oauth::HTTP_TIMEOUT
}

fn now() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |elapsed| elapsed.as_secs())
}

fn random() -> Result<String, Failure> {
    let mut bytes = [0; 32];
    getrandom::fill(&mut bytes).map_err(|_| "Secure randomness unavailable.")?;
    Ok(URL_SAFE_NO_PAD.encode(bytes))
}

fn host_id() -> Result<String, Failure> {
    use std::fmt::Write as _;
    let mut bytes = [0; 16];
    getrandom::fill(&mut bytes).map_err(|_| "Secure randomness unavailable.")?;
    bytes[6] = bytes[6] & 0x0f | 0x40;
    bytes[8] = bytes[8] & 0x3f | 0x80;
    let mut value = String::from("urn:uuid:");
    for (index, byte) in bytes.into_iter().enumerate() {
        if [4, 6, 8, 10].contains(&index) {
            value.push('-');
        }
        write!(value, "{byte:02x}")?;
    }
    Ok(value)
}

fn display(text: &str) -> String {
    text.chars()
        .filter(|ch| !crate::review_character_is_hidden(*ch))
        .take(256)
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn manual_renewal_never_reuses_a_cached_access_token() {
        assert!(TokenUse::Request.can_reuse(146, 100));
        assert!(!TokenUse::Request.can_reuse(145, 100));
        assert!(!TokenUse::Renew.can_reuse(146, 100));
        assert!(!TokenUse::Renew.can_reuse(u64::MAX, 100));
    }

    #[test]
    fn token_rotation_retains_grants_and_requires_plan_permission() -> Result<(), Failure> {
        let response = |scope, refresh| oauth::Tokens {
            access_token: "synthetic".into(),
            refresh_token: refresh,
            id_token: Some("synthetic.id".into()),
            expires_in: 90,
            token_type: "Bearer".into(),
            scope,
        };
        assert!(Credential::from_response(
            response(Some("openid".into()), Some("first".into())),
            None,
            5
        )
        .is_err());
        let first =
            Credential::from_response(response(Some(SCOPE.into()), Some("first".into())), None, 5)?;
        let rotated =
            Credential::from_response(response(None, Some("next".into())), Some(&first), 55)?;
        assert_eq!(rotated.refresh, "next");
        assert_eq!(rotated.expires_at, 145);
        assert_eq!(rotated.id, first.id);
        assert_eq!(rotated.scopes, first.scopes);
        Ok(())
    }
}
