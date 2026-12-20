//! Fetching over HTTP: a small trait, so an app can give its own client, and the one
//! built in (the `ureq` feature), blocking, on `ureq`.

#[cfg(feature = "ureq")]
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
#[cfg(feature = "ureq")]
const CONNECT_TIMEOUT: Duration = Duration::from_secs(5);

/// The longest a whole request may take: a large tile is about 1 MB, compressed.
#[cfg(feature = "ureq")]
const REQUEST_TIMEOUT: Duration = Duration::from_secs(30);

/// The largest body read: the largest tiles are a few MB.
#[cfg(feature = "ureq")]
const MAX_BODY: u64 = 32 << 20;

/// The client built in (the `ureq` feature): `ureq`, blocking, over rustls, checking
/// certificates with the system's verifier and its certificates, with gzip, a connection timeout of 5 s and a request timeout of 30 s.
/// Its user agent is [`USER_AGENT`] unless the app gives one.
///
/// On Android, the system's verifier needs `rustls-platform-verifier`'s
/// initialization by the app (through JNI); an app that cannot do it gives its own
/// [`HttpClient`].
#[cfg(feature = "ureq")]
#[derive(Debug, Clone)]
pub struct UreqClient {
    agent: ureq::Agent,
}

#[cfg(feature = "ureq")]
impl Default for UreqClient {
    fn default() -> Self {
        Self::with_user_agent(USER_AGENT)
    }
}

#[cfg(feature = "ureq")]
impl UreqClient {
    /// The client, sending [`USER_AGENT`].
    pub fn new() -> UreqClient {
        Self::default()
    }

    /// The client, sending `user_agent`: OpenFreeMap asks apps that save areas for
    /// offline use to send one naming the app (`MyApp/1.2 map-rs/0.2.0`, say).
    pub fn with_user_agent(user_agent: &str) -> UreqClient {
        // The system's certificates and checks (revocation, an enterprise's own
        // authorities), not a list built in.
        let tls = ureq::tls::TlsConfig::builder()
            .root_certs(ureq::tls::RootCerts::PlatformVerifier)
            .build();
        let agent = ureq::Agent::config_builder()
            .tls_config(tls)
            .user_agent(user_agent)
            .timeout_connect(Some(CONNECT_TIMEOUT))
            .timeout_global(Some(REQUEST_TIMEOUT))
            .http_status_as_error(false)
            .build()
            .new_agent();
        UreqClient { agent }
    }
}

#[cfg(feature = "ureq")]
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

/// The client of a source built with none, the `ureq` feature off: every request
/// fails, saying so.
#[cfg(not(feature = "ureq"))]
pub(crate) struct NoClient;

#[cfg(not(feature = "ureq"))]
impl HttpClient for NoClient {
    fn get(&self, _url: &str) -> Result<HttpResponse, String> {
        Err("no HTTP client: give one to the builder, or enable the ureq feature".into())
    }
}
