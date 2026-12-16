//! Named, operator-configured HTTP operations. A service never starts a subprocess.
use super::{detail, CommandOutput};
use serde::Deserialize;
use serde_json::Value;
use sha2::{Digest, Sha256};
use std::{collections::BTreeMap, io::Read, time::Duration};

pub(super) const PROGRAM: &str = "rexy-service";
pub(crate) type Services = BTreeMap<String, Service>;

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct Service {
    url: String,
    method: String,
    token_env: Option<String>,
    /// Return only explicitly selected top-level scalar fields.
    #[serde(default)]
    fields: Vec<String>,
}

pub(crate) fn validate(services: &Services) -> Result<(), crate::Failure> {
    if services.len() > 16 {
        return Err("Configure at most 16 command services".into());
    }
    for (name, service) in services {
        let endpoint = url::Url::parse(&service.url).map_err(|_| "Invalid service URL")?;
        if name.is_empty()
            || name.len() > 48
            || !name
                .bytes()
                .all(|c| c.is_ascii_alphanumeric() || matches!(c, b'_' | b'-'))
            || endpoint.scheme() != "https"
            || !endpoint.has_host()
            || !endpoint.username().is_empty()
            || endpoint.password().is_some()
            || endpoint.fragment().is_some()
            || endpoint.query().is_some()
            || endpoint.as_str() != service.url
            || service.url.len() > 384
            || !matches!(service.method.as_str(), "GET" | "POST")
            || service.fields.len() > 16
            || service.fields.iter().any(|field| {
                field.len() > 64
                    || !field
                        .bytes()
                        .all(|c| c.is_ascii_alphanumeric() || c == b'_')
            })
            || service.token_env.as_ref().is_some_and(|key| {
                !key.ends_with("_TOKEN")
                    || !key
                        .bytes()
                        .all(|c| c.is_ascii_uppercase() || c.is_ascii_digit() || c == b'_')
            })
        {
            return Err("Use a named HTTPS GET or POST service, a fixed URL, and an optional *_TOKEN environment key".into());
        }
    }
    Ok(())
}

pub(super) fn catalog(services: &Services) -> Vec<String> {
    services
        .iter()
        .map(|(name, service)| format!("{name}  {} {}", service.method, service.url))
        .collect()
}

pub(super) fn lookup<'a>(services: &'a Services, argv: &[String]) -> Option<&'a Service> {
    let [program, name, payload @ ..] = argv else {
        return None;
    };
    let service = services.get(name)?;
    if program != PROGRAM {
        return None;
    }
    match (service.method.as_str(), payload) {
        ("GET", []) => Some(service),
        ("POST", [body])
            if serde_json::from_str::<Value>(body).is_ok_and(|value| value.is_object()) =>
        {
            Some(service)
        }
        _ => None,
    }
}

impl Service {
    pub(super) fn policy(&self) -> String {
        let auth = if self.token_env.is_some() {
            "Bearer authentication"
        } else {
            "anonymous"
        };
        format!(
            "{}{} {} · {auth} · one request",
            crate::sandbox::HOST_PREFIX,
            self.method,
            self.url
        )
    }

    pub(super) fn binding(&self) -> String {
        let identity = serde_json::json!([self.url, self.method, self.token_env, self.fields]);
        format!("{:x}", Sha256::digest(identity.to_string()))
    }

    pub(super) fn execute(&self, argv: &[String]) -> (&'static str, CommandOutput) {
        let token = match &self.token_env {
            None => None,
            Some(name) => {
                let Some(value) = std::env::var(name).ok().filter(|value| {
                    !value.is_empty()
                        && value.len() <= 8192
                        && value.bytes().all(|byte| byte.is_ascii_graphic())
                }) else {
                    return (
                        "failed",
                        detail("Service authentication unavailable. Check the configured token."),
                    );
                };
                Some(value)
            }
        };
        self.send(argv.get(2).map(String::as_str), token.as_deref())
    }

    fn send(&self, body: Option<&str>, token: Option<&str>) -> (&'static str, CommandOutput) {
        let agent = ureq::AgentBuilder::new()
            .try_proxy_from_env(false)
            .redirects(0)
            .timeout(Duration::from_secs(15))
            .build();
        let mut request = agent
            .request(&self.method, &self.url)
            .set("User-Agent", "Rexy")
            .set("Accept", "application/json");
        if let Some(token) = token {
            request = request.set("Authorization", &format!("Bearer {token}"));
        }
        let response = match body {
            Some(body) => request
                .set("Content-Type", "application/json")
                .send_string(body),
            None => request.call(),
        };
        let response = match response {
            Ok(response) if (200..300).contains(&response.status()) => response,
            Ok(response) | Err(ureq::Error::Status(_, response)) => {
                let mut output = detail(
                    "Service reported a non-success status. Check remote state before retrying.",
                );
                output.stderr = format!("HTTP {}", response.status());
                return ("failed", output);
            }
            Err(ureq::Error::Transport(_)) => {
                return (
                    "interrupted",
                    detail("Remote outcome unknown. Check the service before retrying."),
                )
            }
        };
        let mut output = detail("Service request succeeded.");
        output.exit_code = Some(0);
        output.stdout = format!("HTTP {}", response.status());
        if let Some(fields) = self.response_fields(response, token) {
            output.stdout = fields;
        }
        ("succeeded", output)
    }

    fn response_fields(&self, response: ureq::Response, token: Option<&str>) -> Option<String> {
        if self.fields.is_empty() {
            return None;
        }
        let value: Value = serde_json::from_reader(response.into_reader().take(262_144)).ok()?;
        let mut selected = serde_json::Map::new();
        for key in &self.fields {
            let Some(field) = value.get(key) else {
                continue;
            };
            if !field.is_string() && !field.is_boolean() && !field.is_number() {
                continue;
            }
            let text = field.to_string();
            let sensitive = token.is_some_and(|secret| {
                text.contains(secret) || field.as_str().is_some_and(|s| s.contains(secret))
            });
            if text.len() <= 1024 && !sensitive {
                selected.insert(key.clone(), field.clone());
            }
        }
        Some(Value::Object(selected).to_string())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::{
        io::{BufRead, BufReader, Write},
        net::TcpListener,
    };

    #[test]
    fn endpoint_and_credential_are_operator_owned() -> Result<(), crate::Failure> {
        let mut services: Services = serde_json::from_value(serde_json::json!({
            "draft": {"method":"POST", "url":"https://example.invalid/pulls","token_env":"PR_TOKEN"}
        }))?;
        validate(&services)?;
        let mut argv = [PROGRAM.into(), "draft".into(), "{}".into()];
        let operation = lookup(&services, &argv).ok_or("Missing operation")?;
        let binding = operation.binding();
        argv[2] = "not json".into();
        assert!(lookup(&services, &argv).is_none());
        let service = services.get_mut("draft").ok_or("Missing draft")?;
        service.token_env = Some("UNFILTERED".into());
        assert_ne!(service.binding(), binding);
        assert!(validate(&services).is_err());
        for url in [
            "http://example.invalid/",
            "https://guest@example.invalid/",
            "https://example.invalid/?secret=x",
        ] {
            let service = services.get_mut("draft").ok_or("Missing draft")?;
            service.token_env = None;
            service.url = url.into();
            assert!(validate(&services).is_err());
        }
        Ok(())
    }

    #[test]
    fn service_limits_response_and_refuses_redirects() -> Result<(), crate::Failure> {
        for redirect in [false, true] {
            let listener = TcpListener::bind("127.0.0.1:0")?;
            // Bypass only HTTPS config validation in this local transport fixture.
            let service = Service {
                url: format!("http://{}/draft", listener.local_addr()?),
                method: "POST".into(),
                token_env: None,
                fields: vec!["id".into(), "echo".into()],
            };
            let worker = std::thread::spawn(move || -> std::io::Result<()> {
                let (mut socket, _) = listener.accept()?;
                let mut reader = BufReader::new(&socket);
                let mut header = String::new();
                while !header.ends_with("\r\n\r\n") {
                    if reader.read_line(&mut header)? == 0 {
                        break;
                    }
                }
                assert!(header.starts_with("POST /draft "));
                assert!(header.contains("Authorization: Bearer synthetic"));
                let mut body = [0; 2];
                reader.read_exact(&mut body)?;
                assert_eq!(&body, b"{}");
                let response = r#"{"id":42,"echo":"synthetic","other":"omitted"}"#;
                let status = if redirect {
                    "307 Temporary Redirect\r\nLocation: /other"
                } else {
                    "201 Created"
                };
                write!(socket,"HTTP/1.1 {status}\r\nContent-Type: application/json\r\nContent-Length: {}\r\n\r\n{response}",response.len())
            });
            let (state, result) = service.send(Some("{}"), Some("synthetic"));
            worker.join().map_err(|_| "fixture stopped")??;
            if redirect {
                assert_eq!(state, "failed");
                assert_eq!(result.stderr, "HTTP 307");
            } else {
                assert_eq!(state, "succeeded");
                assert_eq!(result.stdout, r#"{"id":42}"#);
            }
        }
        Ok(())
    }
}
