//! Fetching over HTTP: a small trait, so an app can give its own client, and the one
//! built in, blocking, on `ureq`.

use std::time::Duration;

/// A blocking HTTP client: what [`OpenFreeMap`](super::OpenFreeMap) fetches its
/// TileJSON and its tiles with. An app gives its own to share a connection pool or a
/// proxy, or to add headers.
///
/// It runs on the threads that draw tiles, never on the UI thread, several at once.
pub trait HttpClient: Send + Sync {
    /// GETs `url`, following redirects: the answer's status and body, decompressed. An
    /// `Err` says why no answer came (offline, a timeout, a broken connection): the
    /// tile is then [`Unavailable`](crate::tiles::TileError::Unavailable). Every
    /// status is an `Ok`, a 404 too.
    fn get(&self, url: &str) -> Result<HttpResponse, String>;
}

/// An answer to a GET: its status and body.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct HttpResponse {
    status: u16,
    body: Vec<u8>,
}

impl HttpResponse {
    /// An answer of `status` holding `body`.
    pub fn new(status: u16, body: Vec<u8>) -> HttpResponse {
        HttpResponse { status, body }
    }

    /// Its status: 200 when found.
    pub fn status(&self) -> u16 {
        self.status
    }

    /// Its body.
    pub fn body(&self) -> &[u8] {
        &self.body
    }

    /// Its body, taken.
    pub fn into_body(self) -> Vec<u8> {
        self.body
    }
}

/// The user agent sent unless the app gives one: the crate and its version, nothing
/// about the app or its user.
pub const USER_AGENT: &str = concat!("map-rs/", env!("CARGO_PKG_VERSION"));

/// The longest a connection may take to open.
const CONNECT_TIMEOUT: Duration = Duration::from_secs(5);

/// The longest a whole request may take: a large tile is about 1 MB, compressed.
const REQUEST_TIMEOUT: Duration = Duration::from_secs(30);

/// The largest body read: the largest tiles are a few MB.
const MAX_BODY: u64 = 32 << 20;

/// The client built in: `ureq`, blocking, over rustls, with gzip, a connection timeout
/// of 5 s and a request timeout of 30 s. Its user agent is [`USER_AGENT`] unless the
/// app gives one.
#[derive(Debug, Clone)]
pub struct UreqClient {
    agent: ureq::Agent,
}

impl Default for UreqClient {
    fn default() -> Self {
        Self::with_user_agent(USER_AGENT)
    }
}

impl UreqClient {
    /// The client, sending [`USER_AGENT`].
    pub fn new() -> UreqClient {
        Self::default()
    }

    /// The client, sending `user_agent`: OpenFreeMap asks apps that save areas for
    /// offline use to send one naming the app (`MyApp/1.2 map-rs/0.2.0`, say).
    pub fn with_user_agent(user_agent: &str) -> UreqClient {
        let agent = ureq::Agent::config_builder()
            .user_agent(user_agent)
            .timeout_connect(Some(CONNECT_TIMEOUT))
            .timeout_global(Some(REQUEST_TIMEOUT))
            .http_status_as_error(false)
            .build()
            .new_agent();
        UreqClient { agent }
    }
}

impl HttpClient for UreqClient {
    fn get(&self, url: &str) -> Result<HttpResponse, String> {
        let mut response = self.agent.get(url).call().map_err(|e| e.to_string())?;
        let status = response.status().as_u16();
        let body = response
            .body_mut()
            .with_config()
            .limit(MAX_BODY)
            .read_to_vec()
            .map_err(|e| e.to_string())?;
        Ok(HttpResponse::new(status, body))
    }
}
