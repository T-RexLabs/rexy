use super::{random, Credential, Failure, Identity, RESOURCE, SCOPE};
use base64::{engine::general_purpose::URL_SAFE_NO_PAD, Engine};
use ring::signature::{RsaPublicKeyComponents, RSA_PKCS1_2048_8192_SHA256};
use serde::{de::DeserializeOwned, Deserialize};
use sha2::{Digest, Sha256};
use std::{
    collections::BTreeMap,
    io::{self, BufRead, BufReader, Read, Write},
    net::{TcpListener, TcpStream},
    process::{Command, Stdio},
    time::{Duration, Instant},
};
use url::Url;

const ISSUER: &str = "https://auth.openai.com";
const AUTHORIZE: &str = "https://auth.openai.com/api/accounts/authorize";
const TOKEN: &str = "https://auth.openai.com/api/accounts/oauth/token";
const REVOKE: &str = "https://auth.openai.com/api/accounts/oauth/revoke";
const JWKS: &str = "https://auth.openai.com/.well-known/jwks.json";
const CALLBACK: &str = "/auth/callback";
const MAX_AUTH_BODY: u64 = 512 * 1024;
const MAX_CATALOG_BODY: u64 = 16 * 1024 * 1024;
pub(super) const HTTP_TIMEOUT: Duration = Duration::from_secs(8);

pub(super) struct Attempt {
    listener: TcpListener,
    callback: String,
    state: String,
    verifier: String,
    nonce: String,
}

#[derive(Deserialize)]
pub(super) struct Tokens {
    pub(super) access_token: String,
    pub(super) refresh_token: Option<String>,
    pub(super) id_token: Option<String>,
    pub(super) expires_in: u64,
    pub(super) token_type: String,
    pub(super) scope: Option<String>,
}

pub(super) struct Code {
    pub(super) client: String,
    pub(super) value: String,
}

impl Attempt {
    pub(super) fn start() -> Result<Self, Failure> {
        let listener = TcpListener::bind(("127.0.0.1", 0))?;
        listener.set_nonblocking(true)?;
        let callback = format!(
            "http://127.0.0.1:{}{CALLBACK}",
            listener.local_addr()?.port()
        );
        Ok(Self {
            listener,
            callback,
            state: random()?,
            verifier: random()?,
            nonce: random()?,
        })
    }

    fn url(&self, host: &str, existing: Option<&Identity>) -> Result<Url, Failure> {
        let mut url = Url::parse(AUTHORIZE)?;
        let client = existing.map_or("dynamic_agent_client", |identity| identity.client.as_str());
        let challenge = URL_SAFE_NO_PAD.encode(Sha256::digest(self.verifier.as_bytes()));
        let mut pairs = url.query_pairs_mut();
        pairs.extend_pairs([
            ("client_id", client),
            ("ext_agent_host_id", host),
            ("response_type", "code"),
            ("redirect_uri", &self.callback),
            ("scope", SCOPE),
            ("resource", RESOURCE),
            ("state", &self.state),
            ("nonce", &self.nonce),
            ("code_challenge_method", "S256"),
            ("code_challenge", &challenge),
        ]);
        if existing.is_none() {
            pairs.append_pair("agent_name_hint", "Rexy");
        }
        drop(pairs);
        Ok(url)
    }

    pub(super) fn authorize(
        &self,
        host: &str,
        existing: Option<&Identity>,
    ) -> Result<Code, Failure> {
        let url = self.url(host, existing)?;
        open_browser(url.as_str())?;
        println!("Complete Sign in with ChatGPT in your browser.");
        self.wait_for_callback(
            existing.map(|identity| identity.client.as_str()),
            Instant::now() + Duration::from_secs(180),
        )
    }

    fn wait_for_callback(
        &self,
        returning: Option<&str>,
        deadline: Instant,
    ) -> Result<Code, Failure> {
        while Instant::now() < deadline {
            match self.listener.accept() {
                Ok((mut socket, _)) => {
                    if let Some(code) = self.accept(&mut socket, returning)? {
                        return Ok(code);
                    }
                }
                Err(error) if error.kind() == io::ErrorKind::WouldBlock => {
                    std::thread::sleep(Duration::from_millis(50));
                }
                Err(error) => return Err(error.into()),
            }
        }
        Err("ChatGPT sign-in callback expired.".into())
    }

    fn accept(
        &self,
        socket: &mut TcpStream,
        returning: Option<&str>,
    ) -> Result<Option<Code>, Failure> {
        // Accepted sockets inherit the listener's non-blocking mode on BSD and macOS. Read
        // with a timeout instead, so a request sent after the connection opens still arrives.
        socket.set_nonblocking(false)?;
        socket.set_read_timeout(Some(Duration::from_secs(2)))?;
        socket.set_write_timeout(Some(Duration::from_secs(2)))?;
        let mut request = Vec::new();
        let used = BufReader::new(&mut *socket)
            .take(8_192)
            .read_until(b'\n', &mut request);
        let valid = used
            .ok()
            .filter(|used| *used < 8_192)
            .and_then(|_| std::str::from_utf8(&request).ok());
        let result = valid.map_or(Callback::Ignore, |request| {
            parse_callback(request, &self.state, returning)
        });
        let (status, text) = match &result {
            Callback::Ignore => ("400 Bad Request", "This is not the pending Rexy sign-in."),
            Callback::Denied => (
                "200 OK",
                "ChatGPT sign-in was declined. You can close this tab.",
            ),
            Callback::Code(_) => (
                "200 OK",
                "Authorization received. Return to Rexy to see the result.",
            ),
        };
        let _ = write!(socket, "HTTP/1.1 {status}\r\nContent-Type: text/plain; charset=utf-8\r\nCache-Control: no-store\r\nReferrer-Policy: no-referrer\r\nConnection: close\r\nContent-Length: {}\r\n\r\n{text}", text.len());
        match result {
            Callback::Ignore => Ok(None),
            Callback::Denied => Err("ChatGPT sign-in was declined.".into()),
            Callback::Code(code) => Ok(Some(code)),
        }
    }

    pub(super) fn exchange(
        &self,
        agent: &ureq::Agent,
        code: &Code,
    ) -> Result<(Tokens, Identity), Failure> {
        let tokens: Tokens = post_json(
            agent,
            TOKEN,
            &[
                ("grant_type", "authorization_code"),
                ("client_id", &code.client),
                ("code", &code.value),
                ("code_verifier", &self.verifier),
                ("redirect_uri", &self.callback),
                ("resource", RESOURCE),
            ],
            HTTP_TIMEOUT,
        )?;
        let id_token = tokens
            .id_token
            .as_deref()
            .ok_or("The service returned no identity token.")?;
        let keys = read_json(
            agent
                .get(JWKS)
                .timeout(HTTP_TIMEOUT)
                .call()
                .map_err(|_| "Could not load OpenAI signing keys.")?,
        )?;
        let identity = verify(id_token, &keys, &code.client, &self.nonce, super::now())?;
        Ok((tokens, identity))
    }
}

enum Callback {
    Ignore,
    Denied,
    Code(Code),
}

fn parse_callback(request: &str, expected_state: &str, returning: Option<&str>) -> Callback {
    let fields: Vec<_> = request.split_ascii_whitespace().collect();
    let ["GET", target, "HTTP/1.1" | "HTTP/1.0"] = fields.as_slice() else {
        return Callback::Ignore;
    };
    let Some(query) = target
        .strip_prefix(CALLBACK)
        .and_then(|path| path.strip_prefix('?'))
    else {
        return Callback::Ignore;
    };
    let mut params = BTreeMap::new();
    for (name, value) in url::form_urlencoded::parse(query.as_bytes()) {
        if params.insert(name, value).is_some() {
            return Callback::Ignore;
        }
    }
    if params.get("state").map(AsRef::as_ref) != Some(expected_state) {
        return Callback::Ignore;
    }
    if params.contains_key("error") {
        return Callback::Denied;
    }
    let Some(value) = params
        .get("code")
        .filter(|value| !value.is_empty() && value.len() <= 2_048)
    else {
        return Callback::Ignore;
    };
    let issued = params.get("client_id").map(AsRef::as_ref);
    let client = match (returning, issued) {
        (Some(expected), None) => expected,
        (Some(expected), Some(actual)) if expected == actual => expected,
        (None, Some(issued)) if valid_client(issued) => issued,
        _ => return Callback::Ignore,
    };
    Callback::Code(Code {
        client: client.into(),
        value: value.to_string(),
    })
}

fn valid_client(client: &str) -> bool {
    client.strip_prefix("oaiapp_").is_some_and(|suffix| {
        !suffix.is_empty()
            && suffix.len() <= 128
            && suffix
                .bytes()
                .all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'_' | b'-'))
    })
}

pub(super) fn refresh(
    agent: &ureq::Agent,
    client: &str,
    previous: &Credential,
    timeout: Duration,
) -> Result<Tokens, Failure> {
    post_json(
        agent,
        TOKEN,
        &[
            ("grant_type", "refresh_token"),
            ("client_id", client),
            ("refresh_token", &previous.refresh),
            ("resource", RESOURCE),
        ],
        timeout,
    )
}

pub(super) fn revoke(agent: &ureq::Agent, client: &str, refresh: &str) -> bool {
    let fields = [
        ("token", refresh),
        ("token_type_hint", "refresh_token"),
        ("client_id", client),
    ];
    for wait in [0, 250, 500] {
        std::thread::sleep(Duration::from_millis(wait));
        match agent.post(REVOKE).timeout(HTTP_TIMEOUT).send_form(&fields) {
            Ok(response) if response.status() == 200 => return true,
            Ok(_) | Err(ureq::Error::Status(400..=499, _)) => return false,
            Err(_) => {}
        }
    }
    false
}

pub(super) fn models(
    agent: &ureq::Agent,
    token: &str,
    timeout: Duration,
) -> Result<Vec<Model>, Failure> {
    let response = agent
        .get("https://api.openai.com/v1/models")
        .set("Authorization", &format!("Bearer {token}"))
        .set("Accept", "application/json")
        .timeout(timeout.min(HTTP_TIMEOUT))
        .call()
        .map_err(|error| match error {
            ureq::Error::Status(429 | 500..=599, _) => {
                harness_runtime::model::Error::new("provider_unavailable").into()
            }
            ureq::Error::Status(status, _) => {
                format!("OpenAI rejected the ChatGPT model list request (HTTP {status}).").into()
            }
            ureq::Error::Transport(_) => {
                Failure::from(harness_runtime::model::Error::new("provider_transport"))
            }
        })?;
    if response.status() != 200 {
        return Err(format!(
            "Unexpected ChatGPT model list response (HTTP {}).",
            response.status()
        )
        .into());
    }
    read_catalog(response.into_reader())
}

fn read_catalog(reader: impl Read) -> Result<Vec<Model>, Failure> {
    let mut reader = BufReader::new(reader).take(MAX_CATALOG_BODY + 1);
    let catalog = serde_json::from_reader::<_, ModelCatalog>(&mut reader);
    if reader.limit() == 0 {
        return Err("The ChatGPT model list exceeds its size limit.".into());
    }
    let catalog = catalog.map_err(|error| {
        if error.is_io() {
            "The ChatGPT model list could not be read."
        } else {
            "OpenAI returned an invalid ChatGPT model list."
        }
    })?;
    Ok(catalog
        .models
        .into_iter()
        .filter(|model| model.visibility == "list")
        .collect())
}

#[derive(Deserialize)]
struct ModelCatalog {
    models: Vec<Model>,
}

#[derive(Deserialize)]
pub(super) struct Model {
    pub(super) slug: String,
    #[serde(default)]
    pub(super) display_name: String,
    visibility: String,
    // Use the current account window, not the optional maximum expansion.
    #[serde(default)]
    pub(super) context_window: Option<u32>,
    #[serde(default)]
    pub(super) supported_reasoning_levels: Vec<ReasoningLevel>,
    #[serde(default)]
    pub(super) supports_reasoning_summaries: bool,
}

#[derive(Deserialize)]
pub(super) struct ReasoningLevel {
    pub(super) effort: String,
}

fn post_json<T: DeserializeOwned>(
    agent: &ureq::Agent,
    url: &str,
    fields: &[(&str, &str)],
    timeout: Duration,
) -> Result<T, Failure> {
    if timeout.is_zero() {
        return Err("The ChatGPT authorization request reached its deadline.".into());
    }
    read_json(
        agent
            .post(url)
            .timeout(timeout.min(HTTP_TIMEOUT))
            .send_form(fields)
            .map_err(|error| match error {
                ureq::Error::Status(400..=499, _) => {
                    "OpenAI declined the authorization request. Sign in again."
                }
                _ => "Could not reach the OpenAI authorization service.",
            })?,
    )
}

fn read_json<T: DeserializeOwned>(response: ureq::Response) -> Result<T, Failure> {
    if response.status() != 200 {
        return Err("The OpenAI authorization request failed.".into());
    }
    let mut bytes = Vec::new();
    response
        .into_reader()
        .take(MAX_AUTH_BODY + 1)
        .read_to_end(&mut bytes)?;
    if bytes.len() as u64 > MAX_AUTH_BODY {
        return Err("The OpenAI authorization response exceeds its limit.".into());
    }
    serde_json::from_slice(&bytes)
        .map_err(|_| "The OpenAI authorization response is invalid.".into())
}

#[derive(Deserialize)]
struct Keys {
    keys: Vec<Key>,
}

#[derive(Deserialize)]
struct Key {
    kid: String,
    kty: String,
    alg: Option<String>,
    #[serde(rename = "use")]
    use_for: Option<String>,
    n: Option<String>,
    e: Option<String>,
}

#[derive(Deserialize)]
struct Header {
    alg: String,
    kid: String,
    crit: Option<Vec<String>>,
}

#[derive(Deserialize)]
#[serde(untagged)]
enum Audience {
    One(String),
    Several(Vec<String>),
}

#[derive(Deserialize)]
struct Claims {
    iss: String,
    sub: String,
    aud: Audience,
    azp: Option<String>,
    email: Option<String>,
    email_verified: Option<bool>,
    nonce: String,
    exp: u64,
    iat: u64,
    nbf: Option<u64>,
}

fn verify(
    jwt: &str,
    keys: &Keys,
    client: &str,
    nonce: &str,
    now: u64,
) -> Result<Identity, Failure> {
    fn invalid() -> Failure {
        "OpenAI identity verification failed.".into()
    }
    let (signed, signature) = jwt.rsplit_once('.').ok_or_else(invalid)?;
    let (header, claims) = signed.split_once('.').ok_or_else(invalid)?;
    let decode = |value: &str| URL_SAFE_NO_PAD.decode(value).map_err(|_| invalid());
    let header: Header = serde_json::from_slice(&decode(header)?).map_err(|_| invalid())?;
    if header.alg != "RS256" || header.crit.is_some() {
        return Err(invalid());
    }
    let mut matches = keys.keys.iter().filter(|key| key.kid == header.kid);
    let key = matches.next().ok_or_else(invalid)?;
    if matches.next().is_some()
        || key.kty != "RSA"
        || key.alg.as_deref().is_some_and(|alg| alg != "RS256")
        || key
            .use_for
            .as_deref()
            .is_some_and(|purpose| purpose != "sig")
    {
        return Err(invalid());
    }
    let n = decode(key.n.as_deref().ok_or_else(invalid)?)?;
    let e = decode(key.e.as_deref().ok_or_else(invalid)?)?;
    RsaPublicKeyComponents { n: &n, e: &e }
        .verify(
            &RSA_PKCS1_2048_8192_SHA256,
            signed.as_bytes(),
            &decode(signature)?,
        )
        .map_err(|_| invalid())?;
    let claims: Claims = serde_json::from_slice(&decode(claims)?).map_err(|_| invalid())?;
    claims.identity(client, nonce, now).ok_or_else(invalid)
}

impl Claims {
    fn identity(self, client: &str, nonce: &str, now: u64) -> Option<Identity> {
        let audience = match &self.aud {
            Audience::One(value) => value == client,
            Audience::Several(values) => {
                values.iter().any(|value| value == client)
                    && (values.len() == 1 || self.azp.as_deref() == Some(client))
            }
        };
        let latest = now.saturating_add(5);
        let valid = audience
            && self.iss == ISSUER
            && self.nonce == nonce
            && self.azp.as_deref().is_none_or(|party| party == client)
            && self.iat <= latest
            && self.exp > now.saturating_sub(5)
            && self.nbf.is_none_or(|not_before| not_before <= latest)
            && !self.sub.trim().is_empty()
            && self.sub.len() <= 512;
        valid.then_some(Identity {
            issuer: self.iss,
            subject: self.sub,
            client: client.to_owned(),
            email: self.email.filter(|_| self.email_verified == Some(true)),
        })
    }
}

fn open_browser(url: &str) -> Result<(), Failure> {
    #[cfg(target_os = "macos")]
    let mut command = Command::new("/usr/bin/open");
    #[cfg(target_os = "linux")]
    let mut command = Command::new("/usr/bin/xdg-open");
    #[cfg(windows)]
    let mut command = {
        let system =
            std::env::var_os("SystemRoot").ok_or("Windows system directory unavailable.")?;
        let executable = std::path::PathBuf::from(system).join(r"System32\rundll32.exe");
        if !executable.is_absolute() {
            return Err("Windows system directory unavailable.".into());
        }
        let mut command = Command::new(executable);
        command.arg("url.dll,FileProtocolHandler");
        command
    };
    #[cfg(not(any(target_os = "macos", target_os = "linux", windows)))]
    let mut command = Command::new("/usr/bin/xdg-open");
    let mut child = command
        .arg(url)
        .current_dir(std::env::temp_dir())
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
        .map_err(|_| "Could not open the system browser.")?;
    // macOS open returns after Launch Services accepts the URL. Other
    // launchers can stay alive for the lifetime of the browser.
    #[cfg(target_os = "macos")]
    {
        let (sender, receiver) = std::sync::mpsc::channel();
        std::thread::spawn(move || {
            let _ = sender.send(child.wait());
        });
        check_browser_launch(&receiver)?;
    }
    #[cfg(not(target_os = "macos"))]
    std::thread::spawn(move || {
        let _ = child.wait();
    });
    Ok(())
}

#[cfg(any(all(test, unix), target_os = "macos"))]
fn check_browser_launch(
    receiver: &std::sync::mpsc::Receiver<io::Result<std::process::ExitStatus>>,
) -> Result<(), Failure> {
    match receiver.recv_timeout(Duration::from_secs(10)) {
        Ok(Ok(status)) if status.success() => Ok(()),
        _ => Err("Could not open the system browser.".into()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[cfg(unix)]
    #[test]
    fn browser_launch_failure_does_not_wait_for_a_callback() -> Result<(), Failure> {
        use std::os::unix::process::ExitStatusExt;
        for (code, accepted) in [(0, true), (1, false)] {
            let (sender, receiver) = std::sync::mpsc::channel();
            let status = std::process::ExitStatus::from_raw(code << 8);
            sender.send(Ok(status))?;
            assert_eq!(check_browser_launch(&receiver).is_ok(), accepted);
        }
        Ok(())
    }

    #[test]
    fn a_callback_sent_after_a_pause_on_an_open_connection_is_accepted() -> Result<(), Failure> {
        let attempt = Attempt::start()?;
        let address = attempt.listener.local_addr()?;
        let request = format!(
            "GET {CALLBACK}?state={}&code=example&client_id=oaiapp_one HTTP/1.1\r\n\r\n",
            attempt.state
        );
        // Browsers open connections before they have a request to send.
        let client = std::thread::spawn(move || -> std::io::Result<()> {
            let mut stream = TcpStream::connect(address)?;
            std::thread::sleep(Duration::from_millis(300));
            stream.write_all(request.as_bytes())?;
            let mut response = String::new();
            stream.read_to_string(&mut response)?;
            Ok(())
        });
        let code = attempt.wait_for_callback(None, Instant::now() + Duration::from_secs(5));
        client.join().map_err(|_| "client thread failed")??;
        assert_eq!(code?.value, "example");
        Ok(())
    }

    #[test]
    fn catalog_accepts_responses_larger_than_the_oauth_limit() -> Result<(), Failure> {
        let response = serde_json::json!({
            "models": [
                {"slug": "fixture-model", "display_name": "Fixture Model", "visibility": "list"},
                {"slug": "hidden-model", "visibility": "hidden"}
            ],
            "extra": "x".repeat((MAX_AUTH_BODY + 1).try_into()?)
        });
        let bytes = serde_json::to_vec(&response)?;
        assert!(bytes.len() as u64 > MAX_AUTH_BODY);
        let models = read_catalog(bytes.as_slice())?;
        assert_eq!(models.len(), 1);
        assert_eq!(models[0].slug, "fixture-model");
        assert_eq!(models[0].display_name, "Fixture Model");
        Ok(())
    }

    #[test]
    fn catalog_preserves_account_context_and_does_not_assume_maximum() -> Result<(), Failure> {
        let models = read_catalog(br#"{"models":[
            {"slug":"gpt-6.2-astra","visibility":"list","context_window":272000,"max_context_window":872000},
            {"slug":"gpt-6.2-sol","visibility":"list","context_window":500000,"max_context_window":872000,"supports_reasoning_summaries":true},
            {"slug":"unknown","visibility":"list","max_context_window":872000},
            {"slug":"hidden","visibility":"hidden","context_window":1000000}
        ]}"#.as_slice())?;
        assert_eq!(models.len(), 3);
        assert_eq!(models[0].context_window, Some(272_000));
        assert_eq!(models[1].context_window, Some(500_000));
        assert!(models[1].supports_reasoning_summaries);
        assert!(!models[2].supports_reasoning_summaries);
        assert_eq!(models[2].context_window, None);
        Ok(())
    }

    #[test]
    fn catalog_still_rejects_an_oversize_response() {
        let first = br#"{"models":[]}"#.as_slice();
        let body = first.chain(io::repeat(b' ').take(MAX_CATALOG_BODY));
        assert!(read_catalog(body)
            .is_err_and(|error| error.to_string().contains("exceeds its size limit")));
    }

    #[test]
    fn verifies_signature_audience_nonce_and_expiration() -> Result<(), Failure> {
        let modulus = concat!(
            "rOW2xETxMCHLZVZ2OeEoxOlysBGE8UUELvVxIsue3jG5w3gSbsVhaxUZqOoBny8DdRXG0XGNIQNqeVcTt2g7J8pT",
            "K74qrYbVWw7cvuczhbPllAITuRn68ZZWSCpixyfsUMsjLw0CtF86L7_YRL_vfx_k18ViY5J2E5j2hGG5CHiMgbI8",
            "BhzdXc68XmQ5x6_X36J2MxC0-lsyNEJyJBQwrgu6Fnh_L2Tj1ErZ8tImKHYS_DumD9XiRwS4H6APo8YcI_6Og4Ok",
            "5vt22udktKNH4vSc8w3skv_xRV6v_TqaWr5SXKd3KCenIZZltoDS1YE1pkI5n_z2OQbzcN7vfeh1ew"
        );
        let token = concat!(
            "eyJhbGciOiJSUzI1NiIsImtpZCI6InN5bnRoZXRpYyJ9.eyJpc3MiOiJodHRwczovL2F1dGgub3BlbmFpLmNvbSI",
            "sInN1YiI6InN5bnRoZXRpYy1zdWJqZWN0IiwiYXVkIjpbIm9haWFwcF9maXh0dXJlIl0sIm5vbmNlIjoiZXhwZWN",
            "0ZWQiLCJpYXQiOjEwMCwiZXhwIjoxNDV9.XRH7oPRGH7AAK2iD0QzajnOCn7sVvpNin9-H5ht3jcGCy_em8uSPPG",
            "MJebkTywyYJoL_PW5vbAO_HHaWMcZoBB3Xjg5jOkgwEQUZKUwXaq9rckxBtv31zooxVuqZoKDmcFYRqYc7XP2RPr",
            "pfjaNpUsdKEPr3pE4-ExZ_zGt71chY4utiscVFDOS3wzh7LRA00QEa7sJE0IcgZlO042nV7eEWOt8NKfc4vbv5Bj",
            "5-W3VayDaJzkdycO27mpOZuD6e4dpZGs4SMWzoDNLYR1KBvPhlYu0Q1mwyyr4Pp_rmXFfagBRdXblw631e1FWneG",
            "X9xRnSdieXB4Zt9i8cwXzrYQ"
        );
        let keys = Keys {
            keys: vec![Key {
                kid: "synthetic".into(),
                kty: "RSA".into(),
                alg: Some("RS256".into()),
                use_for: Some("sig".into()),
                n: Some(modulus.into()),
                e: Some("AQAB".into()),
            }],
        };
        let valid = verify(token, &keys, "oaiapp_fixture", "expected", 101)?;
        assert_eq!(valid.subject, "synthetic-subject");
        assert!(verify(token, &keys, "oaiapp_other", "expected", 101).is_err());
        assert!(verify(token, &keys, "oaiapp_fixture", "different", 101).is_err());
        assert!(verify(token, &keys, "oaiapp_fixture", "expected", 160).is_err());
        let wrong_signature = format!("{}broken", &token[..token.len() - 6]);
        assert!(verify(&wrong_signature, &keys, "oaiapp_fixture", "expected", 101).is_err());
        Ok(())
    }

    #[test]
    fn callback_validates_state_and_issued_client_before_using_code() {
        let send = |query: &str, returning| {
            parse_callback(
                &format!("GET {CALLBACK}?{query} HTTP/1.1"),
                "pending",
                returning,
            )
        };
        assert!(matches!(
            send("state=wrong&code=example&client_id=oaiapp_one", None),
            Callback::Ignore
        ));
        assert!(matches!(
            send(
                "state=pending&state=wrong&code=example&client_id=oaiapp_one",
                None
            ),
            Callback::Ignore
        ));
        assert!(matches!(
            send(
                "state=pending&code=example&client_id=dynamic_agent_client",
                None
            ),
            Callback::Ignore
        ));
        assert!(matches!(
            send(
                "state=pending&code=example&client_id=oaiapp_other",
                Some("oaiapp_one")
            ),
            Callback::Ignore
        ));
        assert!(matches!(
            send("state=pending&error=access_denied", None),
            Callback::Denied
        ));
        assert!(
            matches!(send("state=pending&code=example&client_id=oaiapp_one", None), Callback::Code(code) if code.client == "oaiapp_one" && code.value == "example")
        );
        assert!(
            matches!(send("state=pending&code=example", Some("oaiapp_one")), Callback::Code(code) if code.client == "oaiapp_one")
        );
    }
}
