//! A command-scoped HTTPS relay for the Linux network namespace.

use std::{
    io::{self, BufRead, BufReader, Read, Write},
    net::{IpAddr, Ipv4Addr, SocketAddr, ToSocketAddrs},
    os::unix::net::{UnixListener, UnixStream},
    path::Path,
    sync::{
        atomic::{AtomicBool, Ordering},
        Arc,
    },
    thread::{self, JoinHandle},
    time::Duration,
};
use url::{Host, Url};

const MAX_BODY: u64 = 1024 * 1024;
pub(super) const GUEST_SOCKET: &str = "/tmp/rexy-https.sock";

pub(crate) fn origin(value: &str) -> Option<Url> {
    let parsed = Url::parse(value).ok()?;
    (parsed.scheme() == "https"
        && matches!(parsed.host(), Some(Host::Domain(host)) if host.contains('.'))
        && parsed.username().is_empty()
        && parsed.password().is_none()
        && parsed.port_or_known_default().is_some_and(|port| port > 0)
        && parsed.path() == "/"
        && parsed.query().is_none()
        && parsed.fragment().is_none())
    .then_some(parsed)
}

pub(crate) struct Relay {
    stop: Arc<AtomicBool>,
    thread: Option<JoinHandle<()>>,
}

impl Relay {
    pub(crate) fn start(path: &Path, origin: Url) -> io::Result<Self> {
        let listener = UnixListener::bind(path)?;
        listener.set_nonblocking(true)?;
        let stop = Arc::new(AtomicBool::new(false));
        let stopping = stop.clone();
        let worker = thread::Builder::new()
            .name("rexy-https".into())
            .spawn(move || {
                serve(&listener, &origin, &stopping);
            })?;
        Ok(Self {
            stop,
            thread: Some(worker),
        })
    }
}

impl Drop for Relay {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Relaxed);
        if let Some(worker) = self.thread.take() {
            worker.thread().unpark();
            let _ = worker.join();
        }
    }
}

fn serve(listener: &UnixListener, origin: &Url, stopping: &AtomicBool) {
    let agent = ureq::AgentBuilder::new()
        .try_proxy_from_env(false)
        .redirects(0)
        .timeout(Duration::from_secs(3))
        .resolver(resolve)
        .build();
    let mut served = 0;
    while served < 12 && !stopping.load(Ordering::Relaxed) {
        match listener.accept() {
            Ok((mut stream, _)) => {
                served += 1;
                let _ = request(&mut stream, origin, &agent, stopping);
            }
            Err(error) if error.kind() == io::ErrorKind::WouldBlock => {
                thread::park_timeout(Duration::from_millis(25));
            }
            Err(_) => break,
        }
    }
}

fn request(
    stream: &mut UnixStream,
    origin: &Url,
    agent: &ureq::Agent,
    stopping: &AtomicBool,
) -> io::Result<()> {
    stream.set_read_timeout(Some(Duration::from_secs(1)))?;
    stream.set_write_timeout(Some(Duration::from_secs(1)))?;
    let mut reader = BufReader::new((&mut *stream).take(8192));
    let mut line = String::new();
    reader.read_line(&mut line)?;
    let url = match target(origin, &line) {
        Some(url) => url,
        None => return respond(stream, 400, b"Expected GET with an absolute path."),
    };
    // Consume this bounded header block. Nothing from it reaches the upstream.
    loop {
        line.clear();
        if reader.read_line(&mut line)? == 0 {
            return respond(stream, 400, b"Invalid request headers.");
        }
        if line == "\r\n" || line == "\n" {
            break;
        }
        if stopping.load(Ordering::Relaxed) {
            return Ok(());
        }
    }
    if stopping.load(Ordering::Relaxed) {
        return Ok(());
    }
    let response = match agent.get(url.as_str()).call() {
        Ok(response) | Err(ureq::Error::Status(_, response)) => response,
        Err(_) => return respond(stream, 502, b"HTTPS request failed."),
    };
    let status = response.status();
    if !(200..300).contains(&status) {
        return respond(
            stream,
            502,
            b"The approved host returned a non-success response.",
        );
    }
    let mut body = Vec::new();
    response
        .into_reader()
        .take(MAX_BODY + 1)
        .read_to_end(&mut body)?;
    if body.len() as u64 > MAX_BODY {
        return respond(stream, 502, b"HTTPS response exceeds the relay limit.");
    }
    if stopping.load(Ordering::Relaxed) {
        return Ok(());
    }
    respond(stream, status, &body)
}

fn respond(stream: &mut UnixStream, status: u16, body: &[u8]) -> io::Result<()> {
    write!(
        stream,
        "HTTP/1.1 {status} Relay\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
        body.len()
    )?;
    stream.write_all(body)
}

fn target(origin: &Url, line: &str) -> Option<Url> {
    let mut fields = line.split_ascii_whitespace();
    if fields.next()? != "GET" {
        return None;
    }
    let target = fields.next()?;
    if !target.starts_with('/')
        || target.contains(['\\', '#'])
        || fields.next()? != "HTTP/1.1"
        || fields.next().is_some()
    {
        return None;
    }
    let (path, query) = target
        .split_once('?')
        .map_or((target, None), |(path, query)| (path, Some(query)));
    let mut url = origin.clone();
    url.set_path(path);
    url.set_query(query);
    Some(url)
}

fn resolve(host: &str) -> io::Result<Vec<SocketAddr>> {
    let addresses: Vec<_> = host
        .to_socket_addrs()?
        .filter(|address| public(address.ip()))
        .collect();
    if addresses.is_empty() {
        return Err(io::Error::other("The approved host has no public address"));
    }
    Ok(addresses)
}

fn public(address: IpAddr) -> bool {
    match address {
        IpAddr::V4(address) => public_v4(address),
        IpAddr::V6(address) => {
            let ranges = address.segments();
            (ranges[0] & 0xe000) == 0x2000
                && ranges[0] != 0x2002
                && !(ranges[0] == 0x2001 && (ranges[1] < 0x0200 || ranges[1] == 0x0db8))
                && ranges[0] != 0x3fff
        }
    }
}

fn public_v4(address: Ipv4Addr) -> bool {
    let [a, b, c, _] = address.octets();
    !address.is_private()
        && !address.is_loopback()
        && !address.is_link_local()
        && !address.is_documentation()
        && !address.is_broadcast()
        && !matches!(
            (a, b, c),
            (0 | 224..=255, _, _)
                | (100, 64..=127, _)
                | (192, 0, 0..=7 | 170 | 171)
                | (192, 88, 99)
                | (198, 18 | 19, _)
        )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn requests_stay_on_the_granted_tls_origin() -> io::Result<()> {
        let granted = origin("https://approved.example:8443")
            .ok_or_else(|| io::Error::other("Missing origin"))?;
        for input in [
            "https://127.0.0.1/",
            "http://approved.example/",
            "https://user@approved.example/",
            "https://approved.example/path",
            "https://[::1]/",
        ] {
            assert!(origin(input).is_none(), "{input}");
        }
        for input in [
            "CONNECT elsewhere.example:443 HTTP/1.1",
            "GET https://elsewhere.example/ HTTP/1.1",
            "GET /\\elsewhere.example HTTP/1.1",
        ] {
            assert!(target(&granted, input).is_none(), "{input}");
        }
        let request = target(&granted, "GET //elsewhere.example/data?v=1 HTTP/1.1")
            .ok_or_else(|| io::Error::other("Missing request"))?;
        assert_eq!(request.origin(), granted.origin());
        assert_eq!(request.path(), "//elsewhere.example/data");
        assert_eq!(request.query(), Some("v=1"));
        for local in [
            "127.0.0.1",
            "10.1.1.1",
            "169.254.169.254",
            "100.64.0.1",
            "::1",
            "fc00::2",
            "::ffff:127.0.0.1",
        ] {
            assert!(!public(local.parse().map_err(io::Error::other)?), "{local}");
        }
        Ok(())
    }
}
