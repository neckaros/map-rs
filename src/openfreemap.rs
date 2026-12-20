//! [OpenFreeMap](https://openfreemap.org)'s vector tiles: OpenStreetMap data in the
//! OpenMapTiles schema, fetched online, kept on disk and drawn by the crate in the
//! colours of the app's [`Style`](crate::render::Style).
//!
//! OpenFreeMap is free, needs no key and sets no limit on map views. Its tiles are
//! Mapbox Vector Tiles up to zoom 14; a deeper tile is drawn from the zoom 14 tile
//! holding it, scaled up (overzoomed), so streets stay sharp at any zoom.
//!
//! With the `ureq` feature, the HTTP client is built in; without it, the app gives
//! its own ([`Builder::client`]).
//!
//! ```no_run
//! # #[cfg(all(feature = "natural_earth", feature = "ureq"))] {
//! use map_rs::openfreemap::{DiskCache, OpenFreeMap};
//! use map_rs::render::TileRequest;
//! use map_rs::tiles::{TileId, TileSource};
//!
//! // Tiles kept in the app's cache folder, 512 MB at most.
//! let cache = DiskCache::open("cache/tiles", 512 << 20).unwrap();
//! // Natural Earth draws the tiles OpenFreeMap cannot give.
//! let map = OpenFreeMap::builder().cache(cache).build().with_natural_earth();
//! let paris = TileId::new(14, 8299, 5636).unwrap();
//! // Off the UI thread: it may download the tile.
//! let image = map.render(&TileRequest::new(paris, 512)).unwrap();
//! if image.is_stand_in() {
//!     // Offline: Natural Earth stood in. Ask for the tile again later.
//! }
//! if let Some(credit) = image.attribution() {
//!     // Show `credit.text()` while the tile is on screen.
//! }
//! # }
//! ```
//!
//! # How it works
//!
//! - **The tile URLs.** They name the version of the planet (`…/planet/20261214_…/`),
//!   which changes each time OpenFreeMap rebuilds it, so they come from its TileJSON
//!   ([`TILEJSON_URL`]), never written in the crate. It is read at the first tile,
//!   again a day later, and again when a tile cannot be had (at most once a minute):
//!   if it says anything new (a new planet, another deepest zoom), the tile is asked
//!   again from it. With a [`DiskCache`], the last TileJSON read is kept (by its URL:
//!   a source reading another TileJSON never uses it), so an app
//!   started offline still draws the tiles it kept. One read at a time: a day old or
//!   kept TileJSON is read again in the background, the tiles drawing with it
//!   meanwhile; only the first tiles, with none to use, wait for a read. Started
//!   offline with none kept, it is asked again once the 5 s without network pass.
//! - **Errors.** No answer (offline, a timeout) or an error of the server is
//!   [`TileError::Unavailable`]: a [`Fallback`](crate::tiles::Fallback) draws a
//!   stand-in, and the app asks again later. A 404 or an empty tile is
//!   [`TileError::Missing`]: the fallback draws the tile for good; but only from a
//!   TileJSON read in this run, none being read again: from one kept on disk and not
//!   read yet, or while it is read again, the planet may be retired, and the tile is
//!   unavailable (asked again once the TileJSON is read). After a request
//!   found no answer, tiles not kept on disk are unavailable at once for 5 s,
//!   without waiting for the network again.
//! - **Decoding** is the crate's own reader of Mapbox Vector Tiles: every read is
//!   checked, buffers grow only with what the tile holds, and a tile past 200,000
//!   features, 200,000 keys and values or 2 million points is refused while it is
//!   read (layers not drawn count too): a broken or hostile tile (from the
//!   network or a file changed on disk) is an error, never a panic or a huge
//!   allocation.
//! - **Fetching** is blocking ([`HttpClient`]: the app's own, or `UreqClient` with the
//!   `ureq` feature, rustls with the system's certificates), at most 4
//!   requests at a time, with timeouts. Its user agent is
//!   [`USER_AGENT`], `map-rs/<version>`, nothing about the app or its user.
//! - **Caching.** A [`DiskCache`], if the app gives one, keeps the tiles downloaded,
//!   keyed by URL: a URL names its planet, so a tile kept never changes; a tile kept
//!   that cannot be read is removed and downloaded again. The last 8 tiles decoded
//!   are kept in memory, as the 16 tiles of zoom 16 inside a tile of zoom 14 draw
//!   from the same data; a tile is loaded by one thread, the others drawing from it
//!   wait for it.
//! - **Drawing.** A quiet, light base under the app's data, as OpenFreeMap's Positron
//!   style: the land, green areas (parks, gardens and sports grounds; woods,
//!   wetlands and meadows at half the green), water, buildings from zoom 14, roads
//!   by class with widths growing with the zoom (tunnels faded), borders of regions
//!   and countries (not at sea). Water is drawn over green areas, so a lake in a
//!   park shows. Farmland, rock, sand and protected areas (the `park` layer: national
//!   parks and reserves, whole regions) stay the land's colour. Every colour derives
//!   from the app's [`Style`](crate::render::Style). Text is never drawn in a tile.
//! - **Place names.** A tile drawn gives its places as data
//!   ([`TileImage::places`](crate::render::TileImage::places)): the points of its
//!   `place` layer (settlements, parts of cities, states) and `water_name` layer,
//!   named in the [`language`](Builder::language) asked where they have such a name,
//!   only those inside the tile's own area (a deeper tile than the data: inside its
//!   own part of it), at most 4,096 a tile. [`labels::merge`](crate::labels::merge)
//!   joins them to Natural Earth's.
//! - **Cancelling.** [`TileSource::render_cancellable`] checks its flag before the
//!   download, while it waits for its turn (to request, or for a tile another thread
//!   loads), between the download and the decoding, before reading the TileJSON
//!   again and before drawing.
//!
//! # Terms, credit and privacy
//!
//! OpenFreeMap asks for the credit "OpenFreeMap © OpenMapTiles Data from
//! OpenStreetMap" ([`ATTRIBUTION`]; the OpenMapTiles and OpenStreetMap parts are
//! required by their licences): each image drawn carries it
//! ([`TileImage::attribution`]), and an app shows it while those tiles are on screen.
//! The data is OpenStreetMap's, under the ODbL.
//!
//! Each tile request tells OpenFreeMap (and its CDN) the area viewed, from the app's
//! address; OpenFreeMap says it keeps no addresses in its access logs. Its terms let
//! an app save areas for offline use only in downloads of at most 3,000 tiles and
//! 50 MB, 4 requests at a time, with a user agent naming the app
//! (`UreqClient::with_user_agent`): this source only fetches the tiles it is asked
//! to draw.

mod cache;
mod decode;
mod draw;
mod http;
mod mvt;
#[cfg(test)]
mod testing;

use std::collections::HashMap;
use std::fmt;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Condvar, Mutex, MutexGuard, PoisonError};
use std::time::{Duration, Instant};

pub use cache::DiskCache;
#[cfg(feature = "ureq")]
pub use http::UreqClient;
pub use http::{HttpClient, HttpResponse, USER_AGENT};

use crate::labels::TilePlaces;
use crate::render::{MAX_TILE_SIZE, TileImage, TileRequest};
use crate::tiles::{Attribution, TileError, TileId, TileSource};
use decode::Layers;

/// OpenFreeMap's TileJSON: where the URLs of its tiles are read.
pub const TILEJSON_URL: &str = "https://tiles.openfreemap.org/planet";

/// The credit OpenFreeMap asks for, linking to OpenStreetMap's copyright page.
pub const ATTRIBUTION: Attribution = Attribution::new(
    "OpenFreeMap © OpenMapTiles Data from OpenStreetMap",
    "https://www.openstreetmap.org/copyright",
);

/// The deepest zoom of the tiles when the TileJSON does not say.
const DEFAULT_MAX_ZOOM: u8 = 14;

/// How long a TileJSON read is used before it is read again.
const REFRESH: Duration = Duration::from_secs(24 * 60 * 60);

/// The least time between two reads of the TileJSON.
const RETRY: Duration = Duration::from_secs(60);

/// How long tiles not kept are unavailable at once after a request found no answer.
const BACK_OFF: Duration = Duration::from_secs(5);

/// The most requests at a time, unless the app says otherwise.
const MAX_PARALLEL: usize = 4;

/// How many decoded tiles are kept in memory.
const DECODED: usize = 8;

/// How often a thread waiting for its turn checks whether it was cancelled.
const POLL: Duration = Duration::from_millis(50);

/// The file of the cache holding the last TileJSON read from `url`: named by its URL,
/// so a source reading another TileJSON never uses it.
fn tilejson_file(url: &str) -> String {
    format!("tilejson-{}.json", cache::key_hash(url))
}

/// OpenFreeMap as a tile source: see the [module](self).
///
/// Cloning it is cheap, and the clones share their state: the TileJSON read, the
/// tiles decoded in memory, the cache.
#[derive(Clone)]
pub struct OpenFreeMap {
    inner: Arc<Inner>,
}

/// How an [`OpenFreeMap`] is made: its HTTP client, its cache, its TileJSON.
pub struct Builder {
    client: Option<Box<dyn HttpClient>>,
    cache: Option<DiskCache>,
    tilejson_url: String,
    max_parallel: usize,
    language: Option<String>,
}

impl fmt::Debug for Builder {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Builder")
            .field("cache", &self.cache)
            .field("tilejson_url", &self.tilejson_url)
            .field("max_parallel", &self.max_parallel)
            .field("language", &self.language)
            .finish_non_exhaustive()
    }
}

impl Default for Builder {
    fn default() -> Self {
        Builder {
            client: None,
            cache: None,
            tilejson_url: TILEJSON_URL.to_owned(),
            max_parallel: MAX_PARALLEL,
            language: None,
        }
    }
}

impl Builder {
    /// Fetches with `client` rather than the client built in (`UreqClient`, with the
    /// `ureq` feature). Without that feature, a source built with no client fails
    /// every request: the app gives one.
    pub fn client(mut self, client: impl HttpClient + 'static) -> Builder {
        self.client = Some(Box::new(client));
        self
    }

    /// Keeps the tiles downloaded in `cache`, and the last TileJSON read (by its URL).
    pub fn cache(mut self, cache: DiskCache) -> Builder {
        self.cache = Some(cache);
        self
    }

    /// Reads the tile URLs from the TileJSON at `url` rather than [`TILEJSON_URL`]:
    /// an instance of one's own of OpenFreeMap, serving the same schema.
    pub fn tilejson_url(mut self, url: impl Into<String>) -> Builder {
        self.tilejson_url = url.into();
        self
    }

    /// Makes at most `max` requests at a time (at least 1; 4 unless set).
    pub fn max_parallel(mut self, max: usize) -> Builder {
        self.max_parallel = max.max(1);
        self
    }

    /// Names the places of the tiles in `language` (a code such as `fr`, read from
    /// their `name:<language>`) where they have such a name, else in their own
    /// language (`name`), as unless set. The code is trimmed; a blank one is no
    /// language. Natural Earth's names stay in English whatever the language.
    pub fn language(mut self, language: impl Into<String>) -> Builder {
        let language = language.into();
        let language = language.trim();
        self.language = (!language.is_empty()).then(|| language.to_owned());
        self
    }

    /// The source. It reads nothing yet: the TileJSON is read at the first tile.
    pub fn build(self) -> OpenFreeMap {
        // The TileJSON kept: used until a new one is read.
        let kept = self
            .cache
            .as_ref()
            .and_then(|cache| cache.read_pinned(&tilejson_file(&self.tilejson_url)))
            .and_then(|bytes| parse_tilejson(&bytes).ok())
            .map(Arc::new);
        OpenFreeMap {
            inner: Arc::new(Inner {
                client: self.client.unwrap_or_else(default_client),
                cache: self.cache,
                tilejson_url: self.tilejson_url,
                language: self.language,
                tilejson: Mutex::new(TileJsonState {
                    current: kept,
                    read_at: None,
                    tried_at: None,
                    refreshing: false,
                    no_answer: false,
                    #[cfg(test)]
                    waiting: 0,
                }),
                tilejson_read: Condvar::new(),
                unreachable_until: Mutex::new(None),
                fetching: Semaphore::new(self.max_parallel),
                decoded: Mutex::new(Vec::new()),
                loading: Mutex::new(HashMap::new()),
            }),
        }
    }
}

/// The client of a source built with none.
fn default_client() -> Box<dyn HttpClient> {
    #[cfg(feature = "ureq")]
    return Box::new(UreqClient::new());
    #[cfg(not(feature = "ureq"))]
    return Box::new(http::NoClient);
}

#[cfg(feature = "ureq")]
impl Default for OpenFreeMap {
    fn default() -> Self {
        Self::new()
    }
}

impl fmt::Debug for OpenFreeMap {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("OpenFreeMap")
            .field("tilejson_url", &self.inner.tilejson_url)
            .field("tile_url_template", &self.tile_url_template())
            .field("cache", &self.inner.cache)
            .finish_non_exhaustive()
    }
}

impl OpenFreeMap {
    /// The source, fetching with a [`UreqClient`], keeping nothing on disk (the
    /// `ureq` feature).
    #[cfg(feature = "ureq")]
    pub fn new() -> OpenFreeMap {
        Builder::default().build()
    }

    /// A source made to measure: its client, its cache, its TileJSON.
    pub fn builder() -> Builder {
        Builder::default()
    }

    /// This source in front of Natural Earth, which draws the tiles it cannot give:
    /// for good when OpenFreeMap has no such tile, as a stand-in when it cannot be
    /// reached.
    #[cfg(feature = "natural_earth")]
    pub fn with_natural_earth(
        self,
    ) -> crate::tiles::Fallback<OpenFreeMap, crate::natural_earth::NaturalEarth> {
        crate::tiles::Fallback::new(self, crate::natural_earth::NaturalEarth)
    }

    /// Its cache, if it has one.
    pub fn cache(&self) -> Option<&DiskCache> {
        self.inner.cache.as_ref()
    }

    /// The URL of its tiles, `{z}`, `{x}` and `{y}` in it, from the last TileJSON
    /// read; `None` before one is. Nothing is fetched.
    pub fn tile_url_template(&self) -> Option<String> {
        let state = lock(&self.inner.tilejson);
        state
            .current
            .as_ref()
            .map(|tilejson| tilejson.template.clone())
    }
}

impl TileSource for OpenFreeMap {
    fn render(&self, request: &TileRequest) -> Result<TileImage, TileError> {
        self.render_cancellable(request, &AtomicBool::new(false))
    }

    fn render_cancellable(
        &self,
        request: &TileRequest,
        cancel: &AtomicBool,
    ) -> Result<TileImage, TileError> {
        let (size, extent) = (request.size(), request.image_size());
        if size == 0 || extent > MAX_TILE_SIZE {
            return Err(TileError::Failed(format!(
                "a tile image cannot be {extent} pixels wide (at most {MAX_TILE_SIZE})"
            )));
        }
        let cancelled = || cancel.load(Ordering::Relaxed);
        if cancelled() {
            return Err(TileError::Cancelled);
        }
        let inner = &self.inner;
        let tilejson = inner.tilejson(None)?;
        let layers = match inner.layers(&tilejson, request.id(), &cancelled) {
            Err(error @ (TileError::Missing | TileError::Unavailable(_))) => {
                if cancelled() {
                    return Err(TileError::Cancelled);
                }
                // The planet may have moved on: read the TileJSON again, and ask its
                // tile if it says anything new (new URLs, another deepest zoom).
                match inner.tilejson(Some(&tilejson)) {
                    Ok(newer) if *newer != *tilejson => inner
                        .layers(&newer, request.id(), &cancelled)
                        .map_err(|error| inner.unless_settled(error, &newer))?,
                    _ => return Err(inner.unless_settled(error, &tilejson)),
                }
            }
            found => found?,
        };
        if cancelled() {
            return Err(TileError::Cancelled);
        }
        let places = TilePlaces::inside(request.id(), layers.places_in(request.id()));
        draw::draw(request, &layers)
            .map(|image| image.with_attribution(ATTRIBUTION).with_places(places))
    }

    fn attribution(&self) -> Option<Attribution> {
        Some(ATTRIBUTION)
    }
}

struct Inner {
    client: Box<dyn HttpClient>,
    cache: Option<DiskCache>,
    tilejson_url: String,
    /// The language places are named in, where they have a name in it.
    language: Option<String>,
    /// Never held across a request: a read of the TileJSON marks itself
    /// `refreshing`, and says when it ends through `tilejson_read`.
    tilejson: Mutex<TileJsonState>,
    tilejson_read: Condvar,
    /// Until when tiles not kept are unavailable at once, after a request found no
    /// answer.
    unreachable_until: Mutex<Option<Instant>>,
    fetching: Semaphore,
    /// The tiles decoded last, by URL, the most recently used last. Only tiles read:
    /// a fetch that fails or is cancelled leaves nothing here.
    decoded: Mutex<Vec<(String, Arc<Layers>)>>,
    /// The tiles being loaded, by URL, one turn each: the threads drawing from a tile
    /// another loads wait for it rather than loading it again (or give up when
    /// cancelled). A URL is removed when no thread holds its turn any more.
    loading: Mutex<HashMap<String, Arc<Semaphore>>>,
}

/// What a TileJSON says: where the tiles are, and their deepest zoom.
#[derive(Debug, Clone, PartialEq, Eq)]
struct TileJson {
    template: String,
    max_zoom: u8,
}

impl TileJson {
    /// The URL of the tile `id`.
    fn url(&self, id: TileId) -> String {
        self.template
            .replace("{z}", &id.zoom().to_string())
            .replace("{x}", &id.x().to_string())
            .replace("{y}", &id.y().to_string())
    }
}

struct TileJsonState {
    current: Option<Arc<TileJson>>,
    /// When `current` was read, in this run.
    read_at: Option<Instant>,
    /// When a read was last tried.
    tried_at: Option<Instant>,
    /// A read is under way: the others use `current`, or wait for the read when there
    /// is none.
    refreshing: bool,
    /// The last read found no answer (offline, a timeout). With no `current`, the
    /// next read waits only for the 5 s without network, not a minute.
    no_answer: bool,
    /// How many wait for a read, for the tests to know.
    #[cfg(test)]
    waiting: usize,
}

/// Reads a TileJSON: its first tile URL, which must hold `{z}`, `{x}` and `{y}`, and
/// its deepest zoom.
fn parse_tilejson(bytes: &[u8]) -> Result<TileJson, String> {
    let value: serde_json::Value = serde_json::from_slice(bytes).map_err(|e| e.to_string())?;
    let template = value
        .get("tiles")
        .and_then(|tiles| tiles.get(0))
        .and_then(|tile| tile.as_str())
        .ok_or("the TileJSON has no tile URL")?;
    let web = template.starts_with("https://") || template.starts_with("http://");
    if !web
        || ["{z}", "{x}", "{y}"]
            .iter()
            .any(|part| !template.contains(part))
    {
        return Err(format!("not a tile URL: {template}"));
    }
    let max_zoom = value
        .get("maxzoom")
        .and_then(serde_json::Value::as_u64)
        .map_or(DEFAULT_MAX_ZOOM, |zoom| {
            zoom.min(u64::from(TileId::MAX_ZOOM)) as u8
        });
    Ok(TileJson {
        template: template.to_owned(),
        max_zoom,
    })
}

impl Inner {
    /// The TileJSON to use: the one read, read again when a day old or when `failed`
    /// (the one a tile could not be had with) is still the one read, at most once a
    /// minute (or, when none was ever read and the last read found no answer, once
    /// the 5 s without network pass). Unavailable when none was read.
    ///
    /// One read at a time, never under the lock: while one is under way, the others
    /// use the TileJSON they have at once, and only those with none wait for it. A day
    /// old TileJSON, or the one kept on disk at startup, is read again in the
    /// background: the tiles keep drawing with it meanwhile.
    fn tilejson(self: &Arc<Self>, failed: Option<&TileJson>) -> Result<Arc<TileJson>, TileError> {
        let mut state = lock(&self.tilejson);
        loop {
            let now = Instant::now();
            let current = state.current.clone();
            let failing = matches!(
                (failed, &current),
                (Some(failed), Some(current)) if failed == current.as_ref()
            );
            if let Some(current) = &current {
                let fresh = state
                    .read_at
                    .is_some_and(|read| now.duration_since(read) < REFRESH);
                if fresh && !failing {
                    return Ok(current.clone());
                }
            }
            if state.refreshing {
                if let Some(current) = current {
                    return Ok(current);
                }
                #[cfg(test)]
                {
                    state.waiting += 1;
                }
                state = self
                    .tilejson_read
                    .wait(state)
                    .unwrap_or_else(PoisonError::into_inner);
                #[cfg(test)]
                {
                    state.waiting -= 1;
                }
                continue;
            }
            // With none read and no answer, the time without network (checked by the
            // request) is the only wait.
            let throttled = !(current.is_none() && state.no_answer)
                && state
                    .tried_at
                    .is_some_and(|tried| now.duration_since(tried) < RETRY);
            if throttled {
                return current.ok_or_else(unread);
            }
            state.refreshing = true;
            state.tried_at = Some(now);
            drop(state);
            return match current {
                Some(current) if !failing => {
                    let inner = Arc::clone(self);
                    let spawned = std::thread::Builder::new()
                        .name("map-rs tilejson".into())
                        .spawn(move || inner.refresh());
                    if spawned.is_err() {
                        // No thread to be had: read here.
                        return self.refresh();
                    }
                    Ok(current)
                }
                _ => self.refresh(),
            };
        }
    }

    /// Reads the TileJSON, the caller having marked the state `refreshing`: the
    /// TileJSON read, or the one kept when the read fails (an error when none is).
    fn refresh(&self) -> Result<Arc<TileJson>, TileError> {
        // Every tile waits for it: never cancelled.
        let read = self.get(&self.tilejson_url, &|| false).and_then(|bytes| {
            let tilejson = parse_tilejson(&bytes).map_err(TileError::Unavailable)?;
            Ok((tilejson, bytes))
        });
        let no_answer = read.is_err() && self.offline();
        if let (Ok((_, bytes)), Some(cache)) = (&read, &self.cache) {
            // Kept for the next run before the read is said done.
            cache.write_pinned(&tilejson_file(&self.tilejson_url), bytes);
        }
        let mut state = lock(&self.tilejson);
        state.refreshing = false;
        state.no_answer = no_answer;
        let result = match read {
            Ok((tilejson, _)) => {
                let tilejson = Arc::new(tilejson);
                state.current = Some(tilejson.clone());
                state.read_at = Some(Instant::now());
                Ok(tilejson)
            }
            Err(error) => match state.current.clone() {
                Some(current) => Ok(current),
                None if error == TileError::Missing => Err(unread()),
                None => Err(error),
            },
        };
        drop(state);
        self.tilejson_read.notify_all();
        result
    }

    /// `error`, unless it says a tile is missing while `tilejson` may be out of date:
    /// kept from an earlier run and not read again yet, or being read again. Such a
    /// tile may be in a newer planet (OpenFreeMap retires old ones), so it is
    /// unavailable, asked again later, never missing for good.
    fn unless_settled(&self, error: TileError, tilejson: &TileJson) -> TileError {
        if error != TileError::Missing {
            return error;
        }
        let state = lock(&self.tilejson);
        let settled = !state.refreshing
            && state.read_at.is_some()
            && state.current.as_deref() == Some(tilejson);
        if settled {
            return error;
        }
        TileError::Unavailable("OpenFreeMap's tile URLs may be out of date: read again".into())
    }

    /// Whether requests are unavailable at once, a request having found no answer
    /// less than 5 s ago.
    fn offline(&self) -> bool {
        lock(&self.unreachable_until).is_some_and(|until| Instant::now() < until)
    }

    /// The shapes of the tile `id`'s data: its own tile, or the one of the TileJSON's
    /// deepest zoom holding it. From memory, the cache or the network.
    fn layers(
        &self,
        tilejson: &TileJson,
        id: TileId,
        cancelled: &dyn Fn() -> bool,
    ) -> Result<Arc<Layers>, TileError> {
        let data = id.ancestor(id.zoom().min(tilejson.max_zoom)).unwrap_or(id);
        let url = tilejson.url(data);
        if let Some(layers) = self.decoded(&url) {
            return Ok(layers);
        }
        let gate = self.gate(&url);
        let loaded = (|| {
            let _turn = gate.acquire(cancelled).ok_or(TileError::Cancelled)?;
            // Loaded by another thread while this one waited.
            if let Some(layers) = self.decoded(&url) {
                return Ok(layers);
            }
            let layers = Arc::new(self.load(&url, data, cancelled)?);
            self.keep(&url, layers.clone());
            Ok(layers)
        })();
        self.ungate(&url, gate);
        loaded
    }

    /// Reads the tile `data` at `url`: from the cache, or from the network (then kept
    /// in the cache). A tile kept that cannot be read is removed and asked again.
    fn load(
        &self,
        url: &str,
        data: TileId,
        cancelled: &dyn Fn() -> bool,
    ) -> Result<Layers, TileError> {
        if let Some(cache) = &self.cache
            && let Some(bytes) = cache.get(url)
        {
            match decode::decode(&bytes, data, self.language.as_deref()) {
                Ok(layers) => return Ok(layers),
                // Broken on disk: asked again from the network.
                Err(_) => cache.remove(url),
            }
        }
        let bytes = self.get(url, cancelled)?;
        if cancelled() {
            // Kept all the same: the tile may be asked again soon.
            if let Some(cache) = &self.cache {
                cache.put(url, &bytes);
            }
            return Err(TileError::Cancelled);
        }
        let layers = decode::decode(&bytes, data, self.language.as_deref()).map_err(|why| {
            TileError::Unavailable(format!("the tile {data} cannot be read: {why}"))
        })?;
        if let Some(cache) = &self.cache {
            cache.put(url, &bytes);
        }
        Ok(layers)
    }

    /// The decoded tile at `url`, if kept in memory, marked used now.
    fn decoded(&self, url: &str) -> Option<Arc<Layers>> {
        let mut decoded = lock(&self.decoded);
        let at = decoded.iter().position(|(kept, _)| kept == url)?;
        let entry = decoded.remove(at);
        let layers = entry.1.clone();
        decoded.push(entry);
        Some(layers)
    }

    /// Keeps the decoded tile at `url` in memory, dropping the least recently used.
    fn keep(&self, url: &str, layers: Arc<Layers>) {
        let mut decoded = lock(&self.decoded);
        decoded.retain(|(kept, _)| kept != url);
        decoded.push((url.to_owned(), layers));
        if decoded.len() > DECODED {
            decoded.remove(0);
        }
    }

    /// The turn of the tile at `url`, shared by the threads loading it.
    fn gate(&self, url: &str) -> Arc<Semaphore> {
        let mut loading = lock(&self.loading);
        loading
            .entry(url.to_owned())
            .or_insert_with(|| Arc::new(Semaphore::new(1)))
            .clone()
    }

    /// Gives back the turn of the tile at `url`, removed when no other thread holds
    /// it. Every clone of a turn is made and dropped under the lock, so the count is
    /// right.
    fn ungate(&self, url: &str, gate: Arc<Semaphore>) {
        let mut loading = lock(&self.loading);
        drop(gate);
        if loading
            .get(url)
            .is_some_and(|gate| Arc::strong_count(gate) == 1)
        {
            loading.remove(url);
        }
    }

    /// The body at `url`: Missing for a 404 or an empty body, Unavailable for no
    /// answer or another status, Cancelled when `cancelled` turns true before the
    /// request starts (also while it waits for its turn). Both the flag and the time
    /// without network after a request found no answer are checked again once its
    /// turn comes: what changed while it waited stops it.
    fn get(&self, url: &str, cancelled: &dyn Fn() -> bool) -> Result<Vec<u8>, TileError> {
        let check = || {
            if cancelled() {
                return Err(TileError::Cancelled);
            }
            if self.offline() {
                return Err(TileError::Unavailable(
                    "OpenFreeMap could not be reached a moment ago".into(),
                ));
            }
            Ok(())
        };
        check()?;
        let response = {
            let _permit = self.fetching.acquire(cancelled);
            check()?;
            match self.client.get(url) {
                Ok(response) => response,
                Err(why) => {
                    // Said before the turn is given back, so the requests waiting for
                    // it see it.
                    *lock(&self.unreachable_until) = Some(Instant::now() + BACK_OFF);
                    return Err(TileError::Unavailable(why));
                }
            }
        };
        match response.status() {
            200 if response.body().is_empty() => Err(TileError::Missing),
            200 => Ok(response.into_body()),
            204 | 404 => Err(TileError::Missing),
            status => Err(TileError::Unavailable(format!(
                "OpenFreeMap answered {status} for {url}"
            ))),
        }
    }
}

/// At most `max` holders at a time: requests, or the threads loading a tile.
struct Semaphore {
    count: Mutex<usize>,
    freed: Condvar,
    max: usize,
    /// How many wait for their turn, for the tests to know.
    #[cfg(test)]
    waiting: std::sync::atomic::AtomicUsize,
}

struct Permit<'a>(&'a Semaphore);

impl Semaphore {
    fn new(max: usize) -> Semaphore {
        Semaphore {
            count: Mutex::new(0),
            freed: Condvar::new(),
            max,
            #[cfg(test)]
            waiting: std::sync::atomic::AtomicUsize::new(0),
        }
    }

    /// A turn, waiting for one if need be; `None` when `cancelled` turns true while
    /// waiting (checked every 50 ms).
    fn acquire(&self, cancelled: &dyn Fn() -> bool) -> Option<Permit<'_>> {
        let mut count = lock(&self.count);
        #[cfg(test)]
        self.waiting.fetch_add(1, Ordering::SeqCst);
        let mut given_up = false;
        while *count >= self.max {
            if cancelled() {
                given_up = true;
                break;
            }
            count = match self.freed.wait_timeout(count, POLL) {
                Ok((count, _)) => count,
                Err(poisoned) => poisoned.into_inner().0,
            };
        }
        #[cfg(test)]
        self.waiting.fetch_sub(1, Ordering::SeqCst);
        if given_up {
            return None;
        }
        *count += 1;
        Some(Permit(self))
    }
}

impl Drop for Permit<'_> {
    fn drop(&mut self) {
        *lock(&self.0.count) -= 1;
        self.0.freed.notify_one();
    }
}

/// The error of a TileJSON that could not be read, none being kept.
fn unread() -> TileError {
    TileError::Unavailable("OpenFreeMap's TileJSON could not be read".into())
}

/// Locks `mutex`, even poisoned: what it guards stays whole between two statements.
fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(PoisonError::into_inner)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::render::{Color, Style};
    use testing::{Feature as F, TempDir, TileBuilder};

    const TILEJSON: &str = "https://tiles.example/planet";

    fn tilejson(version: &str) -> Vec<u8> {
        tilejson_to(version, 14)
    }

    fn tilejson_to(version: &str, max_zoom: u8) -> Vec<u8> {
        format!(
            r#"{{"tilejson":"3.0.0","maxzoom":{max_zoom},"tiles":["https://tiles.example/{version}/{{z}}/{{x}}/{{y}}.pbf"]}}"#
        )
        .into_bytes()
    }

    /// Waits until no read of the TileJSON is under way.
    fn wait_for_refresh(map: &OpenFreeMap) {
        while lock(&map.inner.tilejson).refreshing {
            std::thread::yield_now();
        }
    }

    /// A water tile: its left half water.
    fn water_tile() -> Vec<u8> {
        TileBuilder::new()
            .layer(
                "water",
                vec![F::polygon(&[(0, 0), (2048, 0), (2048, 4096), (0, 4096)])],
            )
            .build()
    }

    /// An HTTP client answering from a table, counting the requests.
    #[derive(Default)]
    struct Fake {
        /// The TileJSONs to answer, one after the other (the last one again).
        tilejsons: Mutex<Vec<Vec<u8>>>,
        tiles: Mutex<Vec<(String, HttpResponse)>>,
        offline: AtomicBool,
        calls: Mutex<Vec<String>>,
        /// A flag each tile request sets, as a tile leaving the screen meanwhile.
        cancel_with_tiles: Mutex<Option<Arc<AtomicBool>>>,
    }

    impl Fake {
        fn new(version: &str) -> Arc<Fake> {
            let fake = Fake::default();
            fake.tilejsons.lock().unwrap().push(tilejson(version));
            Arc::new(fake)
        }

        fn tile(&self, url: &str, status: u16, body: Vec<u8>) {
            let response = HttpResponse::new(status, body);
            self.tiles.lock().unwrap().push((url.to_owned(), response));
        }

        fn calls(&self) -> Vec<String> {
            self.calls.lock().unwrap().clone()
        }
    }

    impl HttpClient for Arc<Fake> {
        fn get(&self, url: &str) -> Result<HttpResponse, String> {
            self.calls.lock().unwrap().push(url.to_owned());
            if self.offline.load(Ordering::Relaxed) {
                return Err("offline".into());
            }
            if url == TILEJSON {
                let mut tilejsons = self.tilejsons.lock().unwrap();
                let body = if tilejsons.len() > 1 {
                    tilejsons.remove(0)
                } else {
                    tilejsons.first().cloned().unwrap_or_default()
                };
                return Ok(HttpResponse::new(200, body));
            }
            if let Some(cancel) = self.cancel_with_tiles.lock().unwrap().as_ref() {
                cancel.store(true, Ordering::Relaxed);
            }
            let tiles = self.tiles.lock().unwrap();
            Ok(tiles
                .iter()
                .find(|(kept, _)| kept == url)
                .map(|(_, response)| response.clone())
                .unwrap_or_else(|| HttpResponse::new(404, Vec::new())))
        }
    }

    fn source(fake: &Arc<Fake>) -> OpenFreeMap {
        OpenFreeMap::builder()
            .client(fake.clone())
            .tilejson_url(TILEJSON)
            .build()
    }

    const WATER: Color = Color::rgb(0, 0, 255);
    const LAND: Color = Color::rgb(250, 250, 250);

    fn request(zoom: u8, x: u32, y: u32) -> TileRequest {
        let style = Style::default().with_water(WATER).with_land(LAND);
        TileRequest::new(TileId::new(zoom, x, y).unwrap(), 64).with_style(style)
    }

    #[test]
    fn a_tile_is_drawn_from_the_url_of_the_tilejson_and_kept_in_memory() {
        let fake = Fake::new("v1");
        fake.tile("https://tiles.example/v1/3/4/2.pbf", 200, water_tile());
        let map = source(&fake);
        assert_eq!(map.tile_url_template(), None);
        let image = map.render(&request(3, 4, 2)).unwrap();
        assert_eq!(image.pixel(10, 32), Some(WATER));
        assert_eq!(image.pixel(54, 32), Some(LAND));
        assert_eq!(image.attribution(), Some(ATTRIBUTION));
        assert!(!image.is_stand_in());
        assert_eq!(map.attribution(), Some(ATTRIBUTION));
        assert_eq!(
            map.tile_url_template().as_deref(),
            Some("https://tiles.example/v1/{z}/{x}/{y}.pbf")
        );
        // Drawn again, in another size: from memory.
        map.render(&TileRequest::new(TileId::new(3, 4, 2).unwrap(), 128))
            .unwrap();
        assert_eq!(
            fake.calls(),
            [TILEJSON, "https://tiles.example/v1/3/4/2.pbf"]
        );
    }

    #[test]
    fn a_deeper_tile_than_the_data_is_drawn_from_the_deepest_tile_holding_it() {
        let fake = Fake::new("v1");
        fake.tile(
            "https://tiles.example/v1/14/8299/5636.pbf",
            200,
            water_tile(),
        );
        let map = source(&fake);
        // Zoom 16, the top left of the zoom 14 tile: all water.
        let image = map.render(&request(16, 8299 * 4, 5636 * 4)).unwrap();
        assert_eq!(image.pixel(32, 32), Some(WATER));
        // Zoom 16, its right column: all land. Its data is in memory already.
        let image = map.render(&request(16, 8299 * 4 + 3, 5636 * 4)).unwrap();
        assert_eq!(image.pixel(32, 32), Some(LAND));
        assert_eq!(fake.calls().len(), 2);
        // Padded, cancellable or not: the tile and 2 pixels around it, drawn from the
        // same data (the water, its left half, fills the padding on the left too).
        let padded = request(16, 8299 * 4 + 1, 5636 * 4).with_padding(2);
        let image = map.render(&padded).unwrap();
        assert_eq!((image.width(), image.height()), (68, 68));
        assert_eq!(image.pixel(0, 34), Some(WATER));
        let cancel = AtomicBool::new(false);
        assert_eq!(map.render_cancellable(&padded, &cancel), Ok(image));
        // Past the largest image: refused before anything is asked.
        let calls = fake.calls().len();
        let huge = TileRequest::new(TileId::new(16, 0, 0).unwrap(), MAX_TILE_SIZE).with_padding(1);
        assert!(matches!(map.render(&huge), Err(TileError::Failed(_))));
        assert_eq!(fake.calls().len(), calls);
    }

    /// A tile of places: one in each quarter, and one in the buffer.
    fn places_tile() -> Vec<u8> {
        let city = |name: &str, x, y| F::point(x, y).tag("class", "city").tag("name", name);
        TileBuilder::new()
            .layer("water", vec![F::polygon(&[(0, 0), (10, 0), (10, 10)])])
            .layer(
                "place",
                vec![
                    city("North west", 100, 100).tag("name:fr", "Nord-ouest"),
                    city("North east", 3000, 100),
                    city("South west", 100, 3000),
                    city("South east", 3000, 3000),
                    city("Buffer", 4200, 100),
                ],
            )
            .build()
    }

    fn place_names(image: &TileImage) -> Vec<&str> {
        let places = image.places().unwrap().places();
        places.iter().map(|place| place.name()).collect()
    }

    #[test]
    fn a_drawn_tile_gives_the_places_of_its_own_area() {
        let fake = Fake::new("v1");
        fake.tile(
            "https://tiles.example/v1/14/8299/5636.pbf",
            200,
            places_tile(),
        );
        let map = source(&fake);
        let image = map.render(&request(14, 8299, 5636)).unwrap();
        assert_eq!(
            image.places().unwrap().id(),
            TileId::new(14, 8299, 5636).unwrap()
        );
        assert_eq!(
            place_names(&image),
            ["North west", "North east", "South west", "South east"]
        );
        // Deeper than the data: the places of its quarter only, from the same tile.
        let quarter = map.render(&request(15, 2 * 8299 + 1, 2 * 5636)).unwrap();
        assert_eq!(place_names(&quarter), ["North east"]);
        let empty = map
            .render(&request(16, 4 * 8299 + 1, 4 * 5636 + 1))
            .unwrap();
        assert_eq!(empty.places().map(|places| places.places().len()), Some(0));
        assert_eq!(fake.calls().len(), 2);
        // In another language where the place has a name in it.
        let french = OpenFreeMap::builder()
            .client(fake.clone())
            .tilejson_url(TILEJSON)
            .language("fr")
            .build();
        let image = french.render(&request(15, 2 * 8299, 2 * 5636)).unwrap();
        assert_eq!(place_names(&image), ["Nord-ouest"]);
    }

    #[test]
    fn a_language_is_trimmed_and_a_blank_one_is_none() {
        let language = |code: &str| OpenFreeMap::builder().language(code).language;
        assert_eq!(language(""), None);
        assert_eq!(language("   "), None);
        assert_eq!(language(" fr "), Some("fr".to_owned()));
        // A blank one after a code: back to the own names.
        let builder = OpenFreeMap::builder().language("fr").language(" ");
        assert_eq!(builder.language, None);
        // Read as `name:fr` in the tiles.
        let fake = Fake::new("v1");
        fake.tile(
            "https://tiles.example/v1/14/8299/5636.pbf",
            200,
            places_tile(),
        );
        let french = OpenFreeMap::builder()
            .client(fake.clone())
            .tilejson_url(TILEJSON)
            .language(" fr ")
            .build();
        let image = french.render(&request(15, 2 * 8299, 2 * 5636)).unwrap();
        assert_eq!(place_names(&image), ["Nord-ouest"]);
    }

    #[test]
    fn statuses_become_tile_errors() {
        let fake = Fake::new("v1");
        fake.tile("https://tiles.example/v1/1/0/0.pbf", 200, Vec::new());
        fake.tile("https://tiles.example/v1/1/1/0.pbf", 503, Vec::new());
        fake.tile("https://tiles.example/v1/1/0/1.pbf", 200, vec![0xff; 3]);
        let map = source(&fake);
        assert_eq!(map.render(&request(1, 0, 0)), Err(TileError::Missing));
        assert!(matches!(
            map.render(&request(1, 1, 0)),
            Err(TileError::Unavailable(_))
        ));
        // Not a tile: unavailable (it may be read whole later).
        assert!(matches!(
            map.render(&request(1, 0, 1)),
            Err(TileError::Unavailable(_))
        ));
        // 404.
        assert_eq!(map.render(&request(1, 1, 1)), Err(TileError::Missing));
        // A wrong size fails before any request.
        let calls = fake.calls().len();
        let wrong = TileRequest::new(TileId::new(0, 0, 0).unwrap(), 0);
        assert!(matches!(map.render(&wrong), Err(TileError::Failed(_))));
        assert_eq!(fake.calls().len(), calls);
    }

    #[test]
    fn a_new_planet_is_read_when_tiles_fail() {
        let fake = Arc::new(Fake::default());
        fake.tilejsons
            .lock()
            .unwrap()
            .extend([tilejson("v1"), tilejson("v2")]);
        fake.tile("https://tiles.example/v1/2/0/0.pbf", 200, water_tile());
        fake.tile("https://tiles.example/v2/2/1/1.pbf", 200, water_tile());
        let map = source(&fake);
        map.render(&request(2, 0, 0)).unwrap();
        // Read less than a minute ago: a missing tile does not read it again.
        assert_eq!(map.render(&request(2, 1, 1)), Err(TileError::Missing));
        assert_eq!(fake.calls().len(), 3);
        // A minute later, v1 still has no such tile: the TileJSON is read again, and
        // v2 has it.
        let minute_ago = Instant::now().checked_sub(RETRY);
        lock(&map.inner.tilejson).tried_at = minute_ago;
        let image = map.render(&request(2, 1, 1)).unwrap();
        assert_eq!(image.pixel(10, 32), Some(WATER));
        assert_eq!(
            fake.calls()[3..],
            [
                "https://tiles.example/v1/2/1/1.pbf",
                TILEJSON,
                "https://tiles.example/v2/2/1/1.pbf"
            ]
        );
        assert_eq!(
            map.tile_url_template().as_deref(),
            Some("https://tiles.example/v2/{z}/{x}/{y}.pbf")
        );
    }

    #[test]
    fn started_offline_the_tilejson_is_asked_again_once_the_network_may_be_back() {
        let fake = Fake::new("v1");
        fake.offline.store(true, Ordering::Relaxed);
        let map = source(&fake);
        assert!(matches!(
            map.render(&request(1, 0, 0)),
            Err(TileError::Unavailable(_))
        ));
        assert_eq!(fake.calls(), [TILEJSON]);
        // Back online, within the 5 s without network: unavailable at once.
        fake.offline.store(false, Ordering::Relaxed);
        assert!(matches!(
            map.render(&request(1, 0, 0)),
            Err(TileError::Unavailable(_))
        ));
        assert_eq!(fake.calls(), [TILEJSON]);
        // The 5 s passed: the TileJSON is asked again, well before a minute.
        *lock(&map.inner.unreachable_until) = None;
        assert_eq!(map.render(&request(1, 0, 0)), Err(TileError::Missing));
        assert_eq!(
            fake.calls(),
            [TILEJSON, TILEJSON, "https://tiles.example/v1/1/0/0.pbf"]
        );
    }

    #[test]
    fn a_tilejson_the_server_spoils_is_asked_again_a_minute_later() {
        let fake = Arc::new(Fake::default());
        fake.tilejsons
            .lock()
            .unwrap()
            .extend([b"<html>".to_vec(), tilejson("v1")]);
        let map = source(&fake);
        for _ in 0..2 {
            assert!(matches!(
                map.render(&request(1, 0, 0)),
                Err(TileError::Unavailable(_))
            ));
        }
        assert_eq!(fake.calls(), [TILEJSON]);
        lock(&map.inner.tilejson).tried_at = Instant::now().checked_sub(RETRY);
        assert_eq!(map.render(&request(1, 0, 0)), Err(TileError::Missing));
        assert_eq!(
            fake.calls()[1..],
            [TILEJSON, "https://tiles.example/v1/1/0/0.pbf"]
        );
    }

    #[test]
    fn after_no_answer_the_next_tiles_do_not_wait_for_the_network() {
        let fake = Fake::new("v1");
        let map = source(&fake);
        assert_eq!(map.render(&request(1, 0, 0)), Err(TileError::Missing));
        fake.offline.store(true, Ordering::Relaxed);
        assert!(matches!(
            map.render(&request(1, 1, 0)),
            Err(TileError::Unavailable(_))
        ));
        let calls = fake.calls().len();
        // Within 5 s: unavailable at once.
        assert!(matches!(
            map.render(&request(1, 1, 1)),
            Err(TileError::Unavailable(_))
        ));
        assert_eq!(fake.calls().len(), calls);
    }

    #[test]
    fn a_cancelled_drawing_fetches_nothing() {
        let fake = Fake::new("v1");
        let map = source(&fake);
        let cancel = AtomicBool::new(true);
        assert_eq!(
            map.render_cancellable(&request(1, 0, 0), &cancel),
            Err(TileError::Cancelled)
        );
        assert!(fake.calls().is_empty());
    }

    #[test]
    fn tiles_kept_on_disk_are_drawn_offline_after_a_restart() {
        let dir = TempDir::new("offline-restart");
        let fake = Fake::new("v1");
        fake.tile("https://tiles.example/v1/3/4/2.pbf", 200, water_tile());
        {
            let cache = DiskCache::open(&dir.0, 1 << 20).unwrap();
            let map = OpenFreeMap::builder()
                .client(fake.clone())
                .tilejson_url(TILEJSON)
                .cache(cache)
                .build();
            map.render(&request(3, 4, 2)).unwrap();
            assert!(map.cache().is_some_and(|cache| cache.size() > 0));
        }
        // A new run, offline: the TileJSON and the tile come from the cache.
        let offline = Fake::new("v1");
        offline.offline.store(true, Ordering::Relaxed);
        let map = OpenFreeMap::builder()
            .client(offline.clone())
            .tilejson_url(TILEJSON)
            .cache(DiskCache::open(&dir.0, 1 << 20).unwrap())
            .build();
        assert_eq!(
            map.tile_url_template().as_deref(),
            Some("https://tiles.example/v1/{z}/{x}/{y}.pbf")
        );
        let image = map.render(&request(3, 4, 2)).unwrap();
        assert_eq!(image.pixel(10, 32), Some(WATER));
        // It tried the TileJSON once, in the background, and no tile.
        wait_for_refresh(&map);
        assert_eq!(offline.calls(), [TILEJSON]);
        // A tile not kept is unavailable.
        assert!(matches!(
            map.render(&request(3, 4, 3)),
            Err(TileError::Unavailable(_))
        ));
    }

    /// A client whose requests wait until released, saying when each starts.
    struct Blocking {
        started: Mutex<std::sync::mpsc::Sender<String>>,
        release: Mutex<std::sync::mpsc::Receiver<()>>,
        /// Whether the requests find no answer, once released.
        unreachable: bool,
        /// The TileJSON answered, once released (else a 404).
        tilejson: Option<Vec<u8>>,
    }

    impl Blocking {
        /// The client, the channel saying when each request starts, and the one
        /// releasing them.
        fn new(
            unreachable: bool,
            tilejson: Option<Vec<u8>>,
        ) -> (
            Arc<Blocking>,
            std::sync::mpsc::Receiver<String>,
            std::sync::mpsc::Sender<()>,
        ) {
            let (started, starts) = std::sync::mpsc::channel();
            let (release, released) = std::sync::mpsc::channel();
            let client = Arc::new(Blocking {
                started: Mutex::new(started),
                release: Mutex::new(released),
                unreachable,
                tilejson,
            });
            (client, starts, release)
        }
    }

    impl HttpClient for Arc<Blocking> {
        fn get(&self, url: &str) -> Result<HttpResponse, String> {
            let _ = self.started.lock().unwrap().send(url.to_owned());
            let _ = self.release.lock().unwrap().recv();
            if self.unreachable {
                return Err("unreachable".into());
            }
            match &self.tilejson {
                Some(tilejson) if url == TILEJSON => Ok(HttpResponse::new(200, tilejson.clone())),
                _ => Ok(HttpResponse::new(404, Vec::new())),
            }
        }
    }

    /// Waits until `count` requests wait for their turn.
    fn wait_for_waiting(map: &OpenFreeMap, count: usize) {
        while map.inner.fetching.waiting.load(Ordering::SeqCst) < count {
            std::thread::yield_now();
        }
    }

    #[test]
    fn a_request_waiting_for_its_turn_sees_the_network_lost_meanwhile() {
        let (client, starts, release) = Blocking::new(true, None);
        let map = OpenFreeMap::builder()
            .client(client)
            .max_parallel(1)
            .build();
        let inner = &map.inner;
        std::thread::scope(|scope| {
            // The first request holds the only turn, the second waits for it.
            let first = scope.spawn(|| inner.get("https://tiles.example/first", &|| false));
            assert_eq!(starts.recv().unwrap(), "https://tiles.example/first");
            let second = scope.spawn(|| inner.get("https://tiles.example/second", &|| false));
            wait_for_waiting(&map, 1);
            // The first finds no answer: the second is unavailable at once.
            release.send(()).unwrap();
            assert!(matches!(
                first.join().unwrap(),
                Err(TileError::Unavailable(_))
            ));
            assert!(matches!(
                second.join().unwrap(),
                Err(TileError::Unavailable(_))
            ));
        });
        // The second request never started.
        assert!(starts.try_recv().is_err());
    }

    #[test]
    fn a_drawing_cancelled_while_waiting_for_its_turn_never_requests() {
        let (client, starts, release) = Blocking::new(false, None);
        let map = OpenFreeMap::builder()
            .client(client)
            .max_parallel(1)
            .build();
        let inner = &map.inner;
        let cancel = AtomicBool::new(false);
        let (checked, checks) = std::sync::mpsc::channel();
        std::thread::scope(|scope| {
            // The first request holds the only turn until released.
            scope.spawn(|| inner.get("https://tiles.example/first", &|| false));
            assert_eq!(starts.recv().unwrap(), "https://tiles.example/first");
            let second = scope.spawn(|| {
                let cancelled = || {
                    let now = cancel.load(Ordering::Relaxed);
                    let _ = checked.send(());
                    now
                };
                inner.get("https://tiles.example/second", &cancelled)
            });
            // Checked before waiting: not cancelled yet. Now waiting for its turn, the
            // tile leaves the screen, and the first request ends.
            checks.recv().unwrap();
            cancel.store(true, Ordering::Relaxed);
            release.send(()).unwrap();
            assert_eq!(second.join().unwrap(), Err(TileError::Cancelled));
        });
        // The second request never started.
        assert!(starts.try_recv().is_err());
    }

    #[test]
    fn a_kept_tilejson_draws_at_once_and_is_read_again_in_the_background() {
        let dir = TempDir::new("background-refresh");
        let cache = DiskCache::open(&dir.0, 1 << 20).unwrap();
        cache.write_pinned(&tilejson_file(TILEJSON), &tilejson("v1"));
        cache.put("https://tiles.example/v1/3/4/2.pbf", &water_tile());
        let (client, starts, release) = Blocking::new(false, Some(tilejson("v2")));
        let map = OpenFreeMap::builder()
            .client(client)
            .tilejson_url(TILEJSON)
            .cache(cache)
            .build();
        // Drawn from the TileJSON kept while its new read waits.
        let image = map.render(&request(3, 4, 2)).unwrap();
        assert_eq!(image.pixel(10, 32), Some(WATER));
        assert_eq!(starts.recv().unwrap(), TILEJSON);
        assert!(lock(&map.inner.tilejson).refreshing);
        assert_eq!(
            map.tile_url_template().as_deref(),
            Some("https://tiles.example/v1/{z}/{x}/{y}.pbf")
        );
        map.render(&request(3, 4, 2)).unwrap();
        release.send(()).unwrap();
        wait_for_refresh(&map);
        assert_eq!(
            map.tile_url_template().as_deref(),
            Some("https://tiles.example/v2/{z}/{x}/{y}.pbf")
        );
        // The new one is kept for the next run.
        let kept = map
            .cache()
            .unwrap()
            .read_pinned(&tilejson_file(TILEJSON))
            .unwrap();
        assert_eq!(kept, tilejson("v2"));
        assert!(starts.try_recv().is_err());
    }

    #[test]
    fn a_tilejson_kept_from_another_url_is_never_used() {
        let dir = TempDir::new("other-tilejson");
        let fake = Fake::new("v1");
        fake.tile("https://tiles.example/v1/3/4/2.pbf", 200, water_tile());
        {
            let map = OpenFreeMap::builder()
                .client(fake.clone())
                .tilejson_url(TILEJSON)
                .cache(DiskCache::open(&dir.0, 1 << 20).unwrap())
                .build();
            map.render(&request(3, 4, 2)).unwrap();
        }
        // The same folder, another TileJSON, which fails: nothing from the first.
        let other = Arc::new(Fake::default());
        other.tilejsons.lock().unwrap().push(b"<html>".to_vec());
        let map = OpenFreeMap::builder()
            .client(other.clone())
            .tilejson_url("https://other.example/planet")
            .cache(DiskCache::open(&dir.0, 1 << 20).unwrap())
            .build();
        assert_eq!(map.tile_url_template(), None);
        assert!(matches!(
            map.render(&request(3, 4, 2)),
            Err(TileError::Unavailable(_))
        ));
        assert_eq!(other.calls(), ["https://other.example/planet"]);
        // The first URL still finds its own.
        let back = OpenFreeMap::builder()
            .client(fake.clone())
            .tilejson_url(TILEJSON)
            .cache(DiskCache::open(&dir.0, 1 << 20).unwrap())
            .build();
        assert_eq!(
            back.tile_url_template().as_deref(),
            Some("https://tiles.example/v1/{z}/{x}/{y}.pbf")
        );
    }

    /// A client whose TileJSON requests wait until released, saying when each starts;
    /// the tiles answered at once.
    struct SlowTileJson {
        fake: Arc<Fake>,
        started: Mutex<std::sync::mpsc::Sender<()>>,
        release: Mutex<std::sync::mpsc::Receiver<()>>,
    }

    impl HttpClient for SlowTileJson {
        fn get(&self, url: &str) -> Result<HttpResponse, String> {
            if url == TILEJSON {
                let _ = self.started.lock().unwrap().send(());
                let _ = self.release.lock().unwrap().recv();
            }
            self.fake.get(url)
        }
    }

    #[test]
    fn a_tile_missing_from_a_kept_planet_is_unavailable_until_the_tilejson_is_read() {
        let dir = TempDir::new("retired-planet");
        let cache = DiskCache::open(&dir.0, 1 << 20).unwrap();
        // Kept from an earlier run: v1, since retired. The TileJSON now says v2.
        cache.write_pinned(&tilejson_file(TILEJSON), &tilejson("v1"));
        let fake = Fake::new("v2");
        fake.tile("https://tiles.example/v2/3/4/2.pbf", 200, water_tile());
        let (started, starts) = std::sync::mpsc::channel();
        let (release, released) = std::sync::mpsc::channel();
        let map = OpenFreeMap::builder()
            .client(SlowTileJson {
                fake: fake.clone(),
                started: Mutex::new(started),
                release: Mutex::new(released),
            })
            .tilejson_url(TILEJSON)
            .cache(cache)
            .build();
        // v1's tile is gone (404) while the TileJSON is read again: unavailable, so
        // a fallback's stand-in is asked again, never drawn for good.
        assert!(matches!(
            map.render(&request(3, 4, 2)),
            Err(TileError::Unavailable(_))
        ));
        starts.recv().unwrap();
        release.send(()).unwrap();
        wait_for_refresh(&map);
        // Read: v2 has it.
        let image = map.render(&request(3, 4, 2)).unwrap();
        assert_eq!(image.pixel(10, 32), Some(WATER));
        // A tile v2 has not, the TileJSON just read: missing for good.
        assert_eq!(map.render(&request(3, 4, 3)), Err(TileError::Missing));
    }

    #[test]
    fn a_tile_missing_from_a_kept_tilejson_that_cannot_be_read_again_is_unavailable() {
        let dir = TempDir::new("kept-unread");
        let cache = DiskCache::open(&dir.0, 1 << 20).unwrap();
        cache.write_pinned(&tilejson_file(TILEJSON), &tilejson("v1"));
        // The TileJSON answers garbage; the tiles answer 404.
        let fake = Arc::new(Fake::default());
        fake.tilejsons.lock().unwrap().push(b"<html>".to_vec());
        let map = OpenFreeMap::builder()
            .client(fake.clone())
            .tilejson_url(TILEJSON)
            .cache(cache)
            .build();
        map.inner.tilejson(None).unwrap();
        wait_for_refresh(&map);
        assert!(matches!(
            map.render(&request(3, 4, 2)),
            Err(TileError::Unavailable(_))
        ));
    }

    #[test]
    fn the_tilejson_is_read_once_for_the_drawings_waiting_for_it() {
        let (client, starts, release) = Blocking::new(false, Some(tilejson("v1")));
        let map = OpenFreeMap::builder()
            .client(client)
            .tilejson_url(TILEJSON)
            .build();
        let inner = &map.inner;
        std::thread::scope(|scope| {
            let first = scope.spawn(|| inner.tilejson(None));
            assert_eq!(starts.recv().unwrap(), TILEJSON);
            let second = scope.spawn(|| inner.tilejson(None));
            while lock(&inner.tilejson).waiting < 1 {
                std::thread::yield_now();
            }
            release.send(()).unwrap();
            let first = first.join().unwrap().unwrap();
            let second = second.join().unwrap().unwrap();
            assert_eq!(first, second);
        });
        assert!(starts.try_recv().is_err());
    }

    #[test]
    fn tiles_that_fail_never_push_the_tiles_read_out_of_memory() {
        let fake = Fake::new("v1");
        fake.tile("https://tiles.example/v1/3/4/2.pbf", 200, water_tile());
        let map = source(&fake);
        map.render(&request(3, 4, 2)).unwrap();
        for x in 0..DECODED as u32 + 2 {
            assert_eq!(map.render(&request(4, x, 0)), Err(TileError::Missing));
        }
        assert!(lock(&map.inner.loading).is_empty());
        let calls = fake.calls().len();
        map.render(&request(3, 4, 2)).unwrap();
        assert_eq!(fake.calls().len(), calls);
    }

    #[test]
    fn a_drawing_cancelled_during_its_download_reads_no_tilejson() {
        let fake = Fake::new("v1");
        let map = source(&fake);
        map.inner.tilejson(None).unwrap();
        // A minute later, a missing tile would read the TileJSON again.
        lock(&map.inner.tilejson).tried_at = Instant::now().checked_sub(RETRY);
        let cancel = Arc::new(AtomicBool::new(false));
        *fake.cancel_with_tiles.lock().unwrap() = Some(cancel.clone());
        assert_eq!(
            map.render_cancellable(&request(1, 0, 0), &cancel),
            Err(TileError::Cancelled)
        );
        assert_eq!(
            fake.calls(),
            [TILEJSON, "https://tiles.example/v1/1/0/0.pbf"]
        );
    }

    #[test]
    fn a_tilejson_with_a_lower_deepest_zoom_is_tried_again() {
        let fake = Arc::new(Fake::default());
        fake.tilejsons
            .lock()
            .unwrap()
            .extend([tilejson("v1"), tilejson_to("v1", 12)]);
        fake.tile(
            "https://tiles.example/v1/12/2074/1409.pbf",
            200,
            water_tile(),
        );
        let map = source(&fake);
        map.inner.tilejson(None).unwrap();
        lock(&map.inner.tilejson).tried_at = Instant::now().checked_sub(RETRY);
        // Zoom 14 has no tile: the TileJSON now says zoom 12 is the deepest.
        let image = map.render(&request(14, 2074 * 4, 1409 * 4)).unwrap();
        assert_eq!(image.pixel(32, 32), Some(WATER));
        assert_eq!(
            fake.calls()[1..],
            [
                "https://tiles.example/v1/14/8296/5636.pbf",
                TILEJSON,
                "https://tiles.example/v1/12/2074/1409.pbf"
            ]
        );
    }

    #[test]
    fn a_drawing_waiting_for_a_tile_another_loads_gives_up_when_cancelled() {
        let (client, starts, release) = Blocking::new(false, None);
        let map = OpenFreeMap::builder().client(client).build();
        let inner = &map.inner;
        let tilejson = parse_tilejson(&tilejson("v1")).unwrap();
        let id = TileId::new(3, 4, 2).unwrap();
        let url = "https://tiles.example/v1/3/4/2.pbf";
        let cancel = AtomicBool::new(false);
        std::thread::scope(|scope| {
            let first = scope.spawn(|| inner.layers(&tilejson, id, &|| false));
            assert_eq!(starts.recv().unwrap(), url);
            let second =
                scope.spawn(|| inner.layers(&tilejson, id, &|| cancel.load(Ordering::Relaxed)));
            let gate = lock(&inner.loading).get(url).cloned().unwrap();
            while gate.waiting.load(Ordering::SeqCst) < 1 {
                std::thread::yield_now();
            }
            drop(gate);
            // Cancelled while the first still loads.
            cancel.store(true, Ordering::Relaxed);
            assert_eq!(second.join().unwrap().err(), Some(TileError::Cancelled));
            release.send(()).unwrap();
            assert_eq!(first.join().unwrap().err(), Some(TileError::Missing));
        });
        assert!(lock(&inner.loading).is_empty());
        assert!(starts.try_recv().is_err());
    }

    #[test]
    fn a_broken_tile_on_disk_is_asked_again_from_the_network() {
        let dir = TempDir::new("broken-kept");
        let url = "https://tiles.example/v1/3/4/2.pbf";
        let cache = DiskCache::open(&dir.0, 1 << 20).unwrap();
        cache.put(url, &[0xff; 3]);
        let fake = Fake::new("v1");
        fake.tile(url, 200, water_tile());
        let map = OpenFreeMap::builder()
            .client(fake.clone())
            .tilejson_url(TILEJSON)
            .cache(cache)
            .build();
        let image = map.render(&request(3, 4, 2)).unwrap();
        assert_eq!(image.pixel(10, 32), Some(WATER));
        assert_eq!(fake.calls(), [TILEJSON, url]);
        assert_eq!(map.cache().unwrap().get(url), Some(water_tile()));
    }

    #[test]
    fn tilejsons_without_a_tile_url_are_refused() {
        assert!(parse_tilejson(b"{}").is_err());
        assert!(parse_tilejson(br#"{"tiles":["https://a/{z}/{x}.pbf"]}"#).is_err());
        assert!(parse_tilejson(br#"{"tiles":["file:///{z}/{x}/{y}"]}"#).is_err());
        assert!(parse_tilejson(b"not json").is_err());
        let tilejson = parse_tilejson(br#"{"tiles":["https://a/{z}/{x}/{y}.pbf"]}"#).unwrap();
        assert_eq!(tilejson.max_zoom, DEFAULT_MAX_ZOOM);
        let deep =
            parse_tilejson(br#"{"maxzoom":99,"tiles":["https://a/{z}/{x}/{y}.pbf"]}"#).unwrap();
        assert_eq!(deep.max_zoom, TileId::MAX_ZOOM);
        assert_eq!(
            tilejson.url(TileId::new(3, 4, 2).unwrap()),
            "https://a/3/4/2.pbf"
        );
    }

    #[test]
    fn requests_are_limited() {
        let semaphore = Semaphore::new(2);
        let most = Mutex::new(0);
        std::thread::scope(|scope| {
            for _ in 0..8 {
                scope.spawn(|| {
                    let _permit = semaphore.acquire(&|| false).unwrap();
                    let now = *semaphore.count.lock().unwrap();
                    let mut most = most.lock().unwrap();
                    *most = (*most).max(now);
                    drop(most);
                    std::thread::sleep(Duration::from_millis(5));
                });
            }
        });
        assert_eq!(*most.lock().unwrap(), 2);
        assert_eq!(*semaphore.count.lock().unwrap(), 0);
    }

    #[cfg(feature = "natural_earth")]
    mod fallback {
        use super::*;
        use crate::natural_earth::NaturalEarth;

        #[test]
        fn natural_earth_draws_a_missing_tile_for_good() {
            let fake = Fake::new("v1");
            let map = source(&fake).with_natural_earth();
            let drawn = map.render(&request(3, 4, 2)).unwrap();
            assert!(!drawn.is_stand_in());
            assert_eq!(drawn.attribution(), None);
            assert_eq!(drawn, NaturalEarth.render(&request(3, 4, 2)).unwrap());
            assert_eq!(map.attribution(), Some(ATTRIBUTION));
        }

        #[test]
        fn a_stand_in_keeps_the_padding() {
            let offline = Fake::new("v1");
            offline.offline.store(true, Ordering::Relaxed);
            let map = source(&offline).with_natural_earth();
            let padded = request(3, 4, 2).with_padding(2);
            let drawn = map.render(&padded).unwrap();
            assert!(drawn.is_stand_in());
            assert_eq!((drawn.width(), drawn.height()), (68, 68));
            assert_eq!(drawn, NaturalEarth.render(&padded).unwrap().into_stand_in());
        }

        #[test]
        fn natural_earth_stands_in_offline_and_for_server_errors() {
            let fake = Fake::new("v1");
            fake.tile("https://tiles.example/v1/3/4/2.pbf", 500, Vec::new());
            let map = source(&fake).with_natural_earth();
            let drawn = map.render(&request(3, 4, 2)).unwrap();
            assert!(drawn.is_stand_in());
            let offline = Fake::new("v1");
            offline.offline.store(true, Ordering::Relaxed);
            let map = source(&offline).with_natural_earth();
            let drawn = map.render(&request(3, 4, 2)).unwrap();
            assert!(drawn.is_stand_in());
            assert_eq!(drawn.attribution(), None);
            // Cancelled: no stand-in.
            assert_eq!(
                map.render_cancellable(&request(3, 4, 2), &AtomicBool::new(true)),
                Err(TileError::Cancelled)
            );
        }

        #[test]
        fn only_a_street_tile_gives_places() {
            let fake = Fake::new("v1");
            fake.tile("https://tiles.example/v1/3/4/2.pbf", 200, places_tile());
            let map = source(&fake).with_natural_earth();
            assert!(map.render(&request(3, 4, 2)).unwrap().places().is_some());
            // Missing: Natural Earth's tile, its places Natural Earth's own.
            assert_eq!(map.render(&request(3, 5, 2)).unwrap().places(), None);
            // A stand-in.
            let offline = Fake::new("v1");
            offline.offline.store(true, Ordering::Relaxed);
            let map = source(&offline).with_natural_earth();
            let drawn = map.render(&request(3, 4, 2)).unwrap();
            assert!(drawn.is_stand_in() && drawn.places().is_none());
        }

        #[test]
        fn a_tilejson_that_fails_brings_a_stand_in() {
            let fake = Arc::new(Fake::default());
            fake.tilejsons.lock().unwrap().push(b"<html>".to_vec());
            let map = source(&fake).with_natural_earth();
            assert!(map.render(&request(3, 4, 2)).unwrap().is_stand_in());
        }
    }

    /// A real tile of Paris from OpenFreeMap: `cargo test --features ureq --
    /// --ignored`.
    #[test]
    #[cfg(feature = "ureq")]
    #[ignore = "fetches a tile from OpenFreeMap"]
    fn a_real_tile_is_fetched_and_drawn() {
        let map = OpenFreeMap::new();
        let id = TileId::new(14, 8299, 5636).unwrap();
        let image = map.render(&TileRequest::new(id, 512)).unwrap();
        assert_eq!(image.attribution(), Some(ATTRIBUTION));
        let template = map.tile_url_template().unwrap();
        assert!(template.starts_with("https://tiles.openfreemap.org/planet/"));
        // Paris draws more than the land: some pixels are another colour.
        let land = Style::default().land();
        let other = (0..512)
            .flat_map(|y| (0..512).map(move |x| (x, y)))
            .filter(|&(x, y)| image.pixel(x, y) != Some(land))
            .count();
        assert!(other > 512 * 512 / 10, "{other}");
        // And names its places.
        let places = image.places().map_or(0, |places| places.places().len());
        assert!(places > 0, "{places}");
    }
}
