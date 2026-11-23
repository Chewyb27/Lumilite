//! Outbound HTTP. One small wrapper around ureq so every call to another service shows on the mind map as a spark
//! out and an answer back (events "svc"), and so timeouts are chosen by what kind of call it is.

use crate::events;
use serde_json::{Value, json};
use std::sync::LazyLock;
use std::time::{Duration, Instant};
use ureq::Agent;

pub use ureq::http;

#[derive(Clone, Copy)]
pub enum Profile {
    /// "Is anything there?" on a loopback port.
    Probe,
    /// Ordinary API calls.
    Normal,
    /// A model answering: long silences between chunks are normal.
    Model,
    /// Large downloads: each read may stall a while, the whole thing may take an hour.
    Download,
}

fn agent_for(connect: f64, per_read: f64, global: Option<f64>) -> Agent {
    let cfg = Agent::config_builder()
        .http_status_as_error(false)
        .timeout_connect(Some(Duration::from_secs_f64(connect)))
        .timeout_per_read(Some(Duration::from_secs_f64(per_read)))
        .timeout_global(global.map(Duration::from_secs_f64))
        .user_agent(format!("Lumi-Nite/{}", env!("CARGO_PKG_VERSION")))
        .build();
    cfg.into()
}

static PROBE: LazyLock<Agent> = LazyLock::new(|| agent_for(0.6, 1.5, Some(2.0)));
static NORMAL: LazyLock<Agent> = LazyLock::new(|| agent_for(10.0, 30.0, Some(120.0)));
static MODEL: LazyLock<Agent> = LazyLock::new(|| agent_for(10.0, 180.0, None));
static DOWNLOAD: LazyLock<Agent> = LazyLock::new(|| agent_for(30.0, 45.0, None));

pub fn agent(p: Profile) -> &'static Agent {
    match p {
        Profile::Probe => &PROBE,
        Profile::Normal => &NORMAL,
        Profile::Model => &MODEL,
        Profile::Download => &DOWNLOAD,
    }
}

#[derive(Debug)]
pub enum NetError {
    /// Nothing answered at that address.
    Connect(String),
    /// It answered too slowly.
    Timeout,
    Other(String),
}

impl std::fmt::Display for NetError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            NetError::Connect(s) => write!(f, "ConnectError: {s}"),
            NetError::Timeout => write!(f, "Timeout"),
            NetError::Other(s) => write!(f, "{s}"),
        }
    }
}

impl NetError {
    pub fn kind(&self) -> &'static str {
        match self {
            NetError::Connect(_) => "ConnectError",
            NetError::Timeout => "ReadTimeout",
            NetError::Other(_) => "HTTPError",
        }
    }
}

fn map_err(e: ureq::Error) -> NetError {
    match e {
        ureq::Error::Timeout(_) => NetError::Timeout,
        ureq::Error::ConnectionFailed | ureq::Error::HostNotFound => NetError::Connect(e.to_string()),
        ureq::Error::Io(io) => match io.kind() {
            std::io::ErrorKind::ConnectionRefused | std::io::ErrorKind::ConnectionReset | std::io::ErrorKind::NotFound => {
                NetError::Connect(io.to_string())
            }
            std::io::ErrorKind::TimedOut => NetError::Timeout,
            _ => NetError::Other(io.to_string()),
        },
        other => NetError::Other(other.to_string()),
    }
}

pub type Response = http::Response<ureq::Body>;

/// One request. `body`: raw bytes (send `json_body` for JSON). Statuses are returned, not raised.
pub fn request(p: Profile, method: &str, url: &str, headers: &[(&str, &str)], body: Option<Vec<u8>>) -> Result<Response, NetError> {
    let svc = events::service_for(url);
    let t0 = Instant::now();
    if let Some((name, cat)) = &svc {
        let path = url::Url::parse(url).map(|u| u.path().chars().take(60).collect::<String>()).unwrap_or_default();
        events::emit("svc", json!({"dir": "out", "service": name, "cat": cat, "method": method, "path": path}));
    }
    let mut b = http::Request::builder().method(method).uri(url);
    for (k, v) in headers {
        b = b.header(*k, *v);
    }
    let result = match body {
        Some(bytes) => b.body(bytes).map_err(|e| NetError::Other(e.to_string())).and_then(|r| agent(p).run(r).map_err(map_err)),
        None => b.body(()).map_err(|e| NetError::Other(e.to_string())).and_then(|r| agent(p).run(r).map_err(map_err)),
    };
    if let Some((name, cat)) = &svc {
        let status = result.as_ref().map(|r| r.status().as_u16()).unwrap_or(0);
        events::emit("svc", json!({"dir": "in", "service": name, "cat": cat, "status": status, "ms": t0.elapsed().as_millis() as u64}));
    }
    result
}

pub fn get(p: Profile, url: &str, headers: &[(&str, &str)]) -> Result<Response, NetError> {
    request(p, "GET", url, headers, None)
}

pub fn post_json(p: Profile, url: &str, headers: &[(&str, &str)], body: &Value) -> Result<Response, NetError> {
    let mut h: Vec<(&str, &str)> = headers.to_vec();
    h.push(("Content-Type", "application/json"));
    request(p, "POST", url, &h, Some(serde_json::to_vec(body).unwrap()))
}

/// The response body as text (up to 20 MB).
pub fn text(r: &mut Response) -> String {
    r.body_mut().with_config().limit(20 << 20).lossy_utf8(true).read_to_string().unwrap_or_default()
}

pub fn bytes(r: &mut Response, limit: u64) -> Result<Vec<u8>, NetError> {
    r.body_mut().with_config().limit(limit).read_to_vec().map_err(map_err)
}

pub fn json(r: &mut Response) -> Option<Value> {
    serde_json::from_str(&text(r)).ok()
}

pub fn status(r: &Response) -> u16 {
    r.status().as_u16()
}

/// Read lines from a streamed body as they arrive.
pub fn lines(r: Response) -> impl Iterator<Item = std::io::Result<String>> {
    use std::io::BufRead;
    std::io::BufReader::new(r.into_body().into_reader()).lines()
}
