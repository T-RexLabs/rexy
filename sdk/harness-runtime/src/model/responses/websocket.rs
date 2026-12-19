//! One connection-local Responses stream. No provider state is authoritative;
//! every continuation has a full locally reconstructed fallback.

use super::{continuation::Snapshot, measured_stream, shape, wire, Catalog, Event, StreamDeadline};
use crate::model::{CacheTrace, Error, Response};
use serde_json::{json, Value};
use std::{
    io,
    net::{TcpStream, ToSocketAddrs},
    time::{Duration, Instant},
};
use tungstenite::{
    client::IntoClientRequest, client_tls_with_config, http::HeaderValue,
    protocol::WebSocketConfig, stream::MaybeTlsStream, Message, WebSocket,
};

pub(super) struct Connection {
    socket: WebSocket<MaybeTlsStream<TcpStream>>,
    key: String,
    previous: Option<Snapshot>,
}

fn remaining(deadline: Instant) -> Result<Duration, Error> {
    let duration = deadline.saturating_duration_since(Instant::now());
    if duration.is_zero() {
        Err(Error::new("provider_deadline"))
    } else {
        Ok(duration)
    }
}

fn transport(error: &tungstenite::Error) -> Error {
    if matches!(error, tungstenite::Error::Io(inner) if matches!(inner.kind(), io::ErrorKind::TimedOut | io::ErrorKind::WouldBlock))
    {
        Error::new("provider_deadline")
    } else {
        Error::new("provider_transport")
    }
}

fn set_timeout(socket: &TcpStream, duration: Duration) -> Result<(), Error> {
    socket
        .set_read_timeout(Some(duration))
        .map_err(|_| Error::new("provider_transport"))?;
    socket
        .set_write_timeout(Some(duration))
        .map_err(|_| Error::new("provider_transport"))
}

fn connect_tcp(url: &url::Url, deadline: Instant) -> Result<TcpStream, Error> {
    let host = url.host_str().ok_or_else(shape)?;
    let port = url.port_or_known_default().ok_or_else(shape)?;
    let addresses = (host, port)
        .to_socket_addrs()
        .map_err(|_| Error::new("provider_transport"))?;
    for address in addresses {
        if let Ok(stream) = TcpStream::connect_timeout(&address, remaining(deadline)?) {
            set_timeout(&stream, remaining(deadline)?)?;
            return Ok(stream);
        }
    }
    Err(Error::new("provider_transport"))
}

impl Connection {
    /// The caller permits only the official API endpoint (or a loopback fixture).
    pub(super) fn open(
        endpoint: &str,
        token: &str,
        key: &str,
        deadline: Instant,
    ) -> Result<Self, Error> {
        let mut url = url::Url::parse(endpoint).map_err(|_| shape())?;
        let scheme = if url.scheme() == "https" { "wss" } else { "ws" };
        url.set_scheme(scheme).map_err(|()| shape())?;
        let stream = connect_tcp(&url, deadline)?;
        let mut request = url.as_str().into_client_request().map_err(|_| shape())?;
        request.headers_mut().insert(
            "Authorization",
            HeaderValue::from_str(&format!("Bearer {token}")).map_err(|_| shape())?,
        );
        // No redirects or alternate endpoints. Keep the same validated TLS roots.
        let limit = usize::try_from(super::wire::MAX_RESPONSE_BYTES).map_err(|_| shape())?;
        let config = WebSocketConfig::default()
            .max_message_size(Some(limit))
            .max_frame_size(Some(limit));
        let (socket, _) = client_tls_with_config(request, stream, Some(config), None)
            .map_err(|_| Error::new("provider_websocket_unavailable"))?;
        Ok(Self {
            socket,
            key: key.to_owned(),
            previous: None,
        })
    }

    pub(super) fn matches(&self, key: &str) -> bool {
        self.key == key
    }

    fn deadline(&mut self, deadline: Instant) -> Result<(), Error> {
        let socket = match self.socket.get_mut() {
            MaybeTlsStream::Plain(socket) => socket,
            MaybeTlsStream::Rustls(socket) => &mut socket.sock,
            _ => return Err(Error::new("provider_transport")),
        };
        set_timeout(socket, remaining(deadline)?)
    }

    fn event(&mut self, deadline: Instant, first: bool) -> Result<Event, Error> {
        let limit = if first {
            wire::FIRST_RESPONSE
        } else {
            wire::IDLE
        };
        let until = (Instant::now() + limit).min(deadline);
        loop {
            self.deadline(until)?;
            match self.socket.read().map_err(|error| {
                let failure = transport(&error);
                if failure.code != "provider_deadline" {
                    failure
                } else if until == deadline {
                    wire::deadline("at the overall deadline")
                } else if first {
                    wire::deadline("waiting for first event")
                } else {
                    wire::deadline("waiting for stream data")
                }
            })? {
                Message::Text(text) => {
                    return serde_json::from_str(text.as_str()).map_err(|_| shape())
                }
                Message::Close(_) => return Err(Error::new("provider_transport")),
                Message::Ping(_) | Message::Pong(_) => {}
                _ => return Err(shape()),
            }
        }
    }

    /// Sends only new items when the complete prior input and output match on
    /// this very connection. All non-input settings must also match.
    pub(super) fn complete(
        &mut self,
        body: &Value,
        catalog: &Catalog,
        budget: &mut StreamDeadline<'_>,
        on_draft: &mut dyn FnMut(&str),
    ) -> Result<(Response, CacheTrace), Error> {
        let mut trace = Snapshot::trace(self.previous.as_ref(), body);
        let mut event = create_event(body, &trace)?;
        match self.exchange(&event, catalog, budget, on_draft, &mut trace) {
            Err(error)
                if error.code == "provider_previous_response_missing"
                    && event.get("previous_response_id").is_some() =>
            {
                self.previous = None;
                trace = Snapshot::trace(None, body);
                event = create_event(body, &trace)?;
                let response = self.exchange(&event, catalog, budget, on_draft, &mut trace)?;
                self.save(body, &response, &event, &mut trace);
                Ok((response, trace))
            }
            Err(error) => Err(error),
            Ok(response) => {
                self.save(body, &response, &event, &mut trace);
                Ok((response, trace))
            }
        }
    }

    fn exchange(
        &mut self,
        event: &Value,
        catalog: &Catalog,
        budget: &mut StreamDeadline<'_>,
        on_draft: &mut dyn FnMut(&str),
        trace: &mut CacheTrace,
    ) -> Result<Response, Error> {
        let started = Instant::now();
        self.deadline(budget.until())?;
        self.socket
            .send(Message::Text(event.to_string().into()))
            .map_err(|error| transport(&error))?;
        let mut first = true;
        measured_stream(
            |budget| self.event(budget.until(), std::mem::take(&mut first)),
            budget,
            catalog,
            on_draft,
            started,
            trace,
        )
    }

    fn save(&mut self, body: &Value, response: &Response, event: &Value, trace: &mut CacheTrace) {
        self.previous = Snapshot::of(body, response);
        trace.wire_bytes = event.to_string().len();
        trace.transport = "websocket".into();
        trace.incremental = event.get("previous_response_id").is_some();
    }
}

fn create_event(body: &Value, trace: &CacheTrace) -> Result<Value, Error> {
    let mut event = body.clone();
    let fields = event.as_object_mut().ok_or_else(shape)?;
    fields.remove("stream");
    fields.insert("type".into(), json!("response.create"));
    fields.insert("stream_id".into(), json!("rexy"));
    if trace.same_configuration
        && trace.previous_items > 0
        && trace.previous_items == trace.matching_items
    {
        if let Some(id) = &trace.previous_response_id {
            let input = body["input"].as_array().ok_or_else(shape)?;
            fields.insert("previous_response_id".into(), json!(id));
            fields.insert("input".into(), json!(&input[trace.previous_items..]));
        }
    }
    Ok(event)
}

#[cfg(test)]
mod tests;
