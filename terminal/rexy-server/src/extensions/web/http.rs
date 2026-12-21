//! Only connect to validated public addresses. Recheck each redirect before sending it.
use super::WebResult;
use reqwest::{
    blocking::{Client, Response},
    dns::{Addrs, Name, Resolve, Resolving},
    header::{CONTENT_TYPE, LOCATION},
    redirect::Policy,
};
use std::{io::Read, sync::Arc, time::Instant};
use url::{Host, Url};

const MAX_RESPONSE: u64 = 2 * 1024 * 1024;
const MAX_REDIRECTS: usize = 5;

pub(super) struct Page {
    pub url: Url,
    pub html: bool,
    pub body: String,
}

struct PublicDns;

impl Resolve for PublicDns {
    fn resolve(&self, name: Name) -> Resolving {
        Box::pin(async move {
            let addresses = tokio::task::spawn_blocking(move || {
                crate::public_net::resolve(&format!("{}:0", name.as_str()))
            })
            .await??;
            Ok(Box::new(addresses.into_iter()) as Addrs)
        })
    }
}

pub(super) fn agent() -> WebResult<Client> {
    Client::builder()
        .no_proxy()
        .redirect(Policy::none())
        .dns_resolver(Arc::new(PublicDns))
        .user_agent(concat!("Rexy/", env!("CARGO_PKG_VERSION")))
        .build()
        .map_err(|_| "web_transport_failed")
}

pub(super) fn public_url(address: &str) -> WebResult<Url> {
    if address.len() > 2_048 || address.chars().any(char::is_control) {
        return Err("invalid_web_url");
    }
    let url = Url::parse(address).map_err(|_| "invalid_web_url")?;
    let Some(Host::Domain(domain)) = url.host() else {
        return Err("invalid_web_url");
    };
    let domain = domain.trim_end_matches('.');
    if !matches!(url.scheme(), "http" | "https")
        || !url.username().is_empty()
        || url.password().is_some()
        || url.port().is_some()
        || url.as_str().len() > 2_048
        || !domain.contains('.')
        || [
            ".localhost",
            ".local",
            ".internal",
            ".test",
            ".invalid",
            ".onion",
            ".home.arpa",
        ]
        .iter()
        .any(|suffix| domain.ends_with(suffix))
    {
        return Err("invalid_web_url");
    }
    Ok(url)
}

pub(super) fn get(
    agent: &Client,
    mut url: Url,
    follow: bool,
    deadline: Instant,
    paused: &dyn Fn() -> bool,
) -> WebResult<Page> {
    for hop in 0..=MAX_REDIRECTS {
        if paused() {
            return Err("web_paused");
        }
        let timeout = deadline.saturating_duration_since(Instant::now());
        if timeout.is_zero() {
            return Err("web_deadline");
        }
        url.set_fragment(None);
        let response = agent
            .get(url.as_str())
            .timeout(timeout)
            .send()
            .map_err(|error| {
                if error.is_timeout() {
                    "web_deadline"
                } else {
                    "web_transport_failed"
                }
            })?;
        match response.status().as_u16() {
            429 => return Err("web_rate_limited"),
            401 | 403 => return Err("web_access_rejected"),
            404 | 410 => return Err("web_not_found"),
            400..=599 => return Err("web_request_failed"),
            200 => return read_page(response, url, paused),
            301 | 302 | 303 | 307 | 308 if follow && hop < MAX_REDIRECTS => {
                let location = response
                    .headers()
                    .get(LOCATION)
                    .and_then(|v| v.to_str().ok())
                    .ok_or("web_invalid_redirect")?;
                let next = url.join(location).map_err(|_| "web_invalid_redirect")?;
                if url.scheme() == "https" && next.scheme() != "https" {
                    return Err("web_invalid_redirect");
                }
                url = public_url(next.as_str()).map_err(|_| "web_invalid_redirect")?;
            }
            300..=399 => return Err("web_invalid_redirect"),
            202 => return Err("web_challenge"),
            _ => return Err("web_no_content"),
        }
    }
    Err("web_invalid_redirect")
}

fn read_page(response: Response, url: Url, paused: &dyn Fn() -> bool) -> WebResult<Page> {
    let html = match response
        .headers()
        .get(CONTENT_TYPE)
        .and_then(|v| v.to_str().ok())
        .and_then(|value| value.split(';').next())
        .unwrap_or_default()
        .trim()
        .to_ascii_lowercase()
        .as_str()
    {
        "text/html" | "application/xhtml+xml" => true,
        "application/json" | "application/xml" => false,
        mime if mime.starts_with("text/") => false,
        _ => return Err("web_unsupported_content"),
    };
    let mut input = response.take(MAX_RESPONSE + 1);
    let mut bytes = Vec::new();
    let mut buffer = [0; 8192];
    loop {
        if paused() {
            return Err("web_paused");
        }
        let count = input
            .read(&mut buffer)
            .map_err(|_| "web_transport_failed")?;
        if count == 0 {
            break;
        }
        bytes.extend_from_slice(&buffer[..count]);
        if bytes.len() as u64 > MAX_RESPONSE {
            return Err("web_response_too_large");
        }
    }
    let body = String::from_utf8(bytes).map_err(|_| "web_unsupported_encoding")?;
    if body.trim().is_empty() {
        return Err("web_no_content");
    }
    Ok(Page { url, html, body })
}
