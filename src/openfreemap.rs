//! [OpenFreeMap](https://openfreemap.org)'s vector tiles: OpenStreetMap data in the
//! OpenMapTiles schema, fetched online, kept on disk and drawn by the crate in the
//! colours of the app's [`Style`](crate::render::Style).
//!
//! OpenFreeMap is free, needs no key and sets no limit on map views. Its tiles are
//! Mapbox Vector Tiles up to zoom 14; a deeper tile is drawn from the zoom 14 tile
//! holding it, scaled up (overzoomed), so streets stay sharp at any zoom.
//!
//! ```no_run
//! # #[cfg(feature = "natural_earth")] {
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
//!   a new planet gives new URLs, and the tile is asked again from it. With a
//!   [`DiskCache`], the last TileJSON read is kept, so an app started offline still
//!   draws the tiles it kept.
//! - **Errors.** No answer (offline, a timeout) or an error of the server is
//!   [`TileError::Unavailable`]: a [`Fallback`](crate::tiles::Fallback) draws a
//!   stand-in, and the app asks again later. A 404 or an empty tile is
//!   [`TileError::Missing`]: the fallback draws the tile for good. After a request
//!   found no answer, tiles not kept on disk are unavailable at once for 5 s,
//!   without waiting for the network again.
//! - **Decoding** is the crate's own reader of Mapbox Vector Tiles: every read is
//!   checked, buffers grow only with what the tile holds, and a tile past 200,000
//!   features or 2 million points is refused: a broken or hostile tile (from the
//!   network or a file changed on disk) is an error, never a panic or a huge
//!   allocation.
//! - **Fetching** is blocking ([`HttpClient`]; [`UreqClient`] unless the app gives its
//!   own), at most 4 requests at a time, with timeouts. Its user agent is
//!   [`USER_AGENT`], `map-rs/<version>`, nothing about the app or its user.
//! - **Caching.** A [`DiskCache`], if the app gives one, keeps the tiles downloaded,
//!   keyed by URL: a URL names its planet, so a tile kept never changes. The last
//!   tiles decoded are kept in memory, as the 16 tiles of zoom 16 inside a tile of
//!   zoom 14 draw from the same data.
//! - **Drawing.** A quiet, light base under the app's data, as OpenFreeMap's Positron
//!   style: the land, green areas (parks, gardens and sports grounds; woods,
//!   wetlands and meadows at half the green), water, buildings from zoom 14, roads
//!   by class with widths growing with the zoom (tunnels faded), borders of regions
//!   and countries (not at sea). Water is drawn over green areas, so a lake in a
//!   park shows. Farmland, rock, sand and protected areas (the `park` layer: national
//!   parks and reserves, whole regions) stay the land's colour. Every colour derives
//!   from the app's [`Style`](crate::render::Style). Text is never drawn in a tile:
//!   names of streets and places come later, as data, as `natural_earth`'s labels
//!   do.
//! - **Cancelling.** [`TileSource::render_cancellable`] checks its flag before the
//!   download, between the download and the decoding, and before drawing.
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
//! ([`UreqClient::with_user_agent`]): this source only fetches the tiles it is asked
//! to draw.

mod cache;
mod decode;
mod draw;
mod http;
mod mvt;
#[cfg(test)]
mod testing;

use std::fmt;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Condvar, Mutex, MutexGuard, PoisonError};
use std::time::{Duration, Instant};

pub use cache::DiskCache;
pub use http::{HttpClient, HttpResponse, USER_AGENT, UreqClient};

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

/// The file of the cache holding the last TileJSON read.
const TILEJSON_FILE: &str = "tilejson.json";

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
}

impl fmt::Debug for Builder {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Builder")
            .field("cache", &self.cache)
            .field("tilejson_url", &self.tilejson_url)
            .field("max_parallel", &self.max_parallel)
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
        }
    }
}

impl Builder {
    /// Fetches with `client` rather than a [`UreqClient`].
    pub fn client(mut self, client: impl HttpClient + 'static) -> Builder {
        self.client = Some(Box::new(client));
        self
    }

    /// Keeps the tiles downloaded in `cache`, and the last TileJSON read.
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

    /// The source. It reads nothing yet: the TileJSON is read at the first tile.
    pub fn build(self) -> OpenFreeMap {
        // The TileJSON kept: used until a new one is read.
        let kept = self
            .cache
            .as_ref()
            .and_then(|cache| cache.read_pinned(TILEJSON_FILE))
            .and_then(|bytes| parse_tilejson(&bytes).ok())
            .map(Arc::new);
        OpenFreeMap {
            inner: Arc::new(Inner {
                client: self.client.unwrap_or_else(|| Box::new(UreqClient::new())),
                cache: self.cache,
                tilejson_url: self.tilejson_url,
                tilejson: Mutex::new(TileJsonState {
                    current: kept,
                    read_at: None,
                    tried_at: None,
                }),
                unreachable_until: Mutex::new(None),
                fetching: Semaphore::new(self.max_parallel),
                decoded: Mutex::new(Vec::new()),
            }),
        }
    }
}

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
    /// The source, fetching with a [`UreqClient`], keeping nothing on disk.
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
        let size = request.size();
        if size == 0 || size > MAX_TILE_SIZE {
            return Err(TileError::Failed(format!(
                "a tile cannot be {size} pixels wide (at most {MAX_TILE_SIZE})"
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
                // The planet may have moved on: read the TileJSON again, and ask its
                // tile if it gives new URLs.
                match inner.tilejson(Some(&tilejson)) {
                    Ok(newer) if newer.template != tilejson.template => {
                        inner.layers(&newer, request.id(), &cancelled)?
                    }
                    _ => return Err(error),
                }
            }
            found => found?,
        };
        if cancelled() {
            return Err(TileError::Cancelled);
        }
        draw::draw(request, &layers).map(|image| image.with_attribution(ATTRIBUTION))
    }

    fn attribution(&self) -> Option<Attribution> {
        Some(ATTRIBUTION)
    }
}

struct Inner {
    client: Box<dyn HttpClient>,
    cache: Option<DiskCache>,
    tilejson_url: String,
    tilejson: Mutex<TileJsonState>,
    /// Until when tiles not kept are unavailable at once, after a request found no
    /// answer.
    unreachable_until: Mutex<Option<Instant>>,
    fetching: Semaphore,
    /// The tiles decoded last, by URL, the most recently used last. A tile being
    /// decoded holds its slot's lock: the threads drawing from it wait for it rather
    /// than decoding it again.
    decoded: Mutex<Vec<(String, Arc<Slot>)>>,
}

type Slot = Mutex<Option<Arc<Layers>>>;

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
    /// minute. Unavailable when none was ever read.
    fn tilejson(&self, failed: Option<&TileJson>) -> Result<Arc<TileJson>, TileError> {
        let mut state = lock(&self.tilejson);
        let now = Instant::now();
        let current = state.current.clone();
        if let Some(current) = &current {
            let fresh = state
                .read_at
                .is_some_and(|read| now.duration_since(read) < REFRESH);
            let failing = failed.is_some_and(|failed| failed == current.as_ref());
            if fresh && !failing {
                return Ok(current.clone());
            }
        }
        let unread = || TileError::Unavailable("OpenFreeMap's TileJSON could not be read".into());
        if state
            .tried_at
            .is_some_and(|tried| now.duration_since(tried) < RETRY)
        {
            return current.ok_or_else(unread);
        }
        state.tried_at = Some(now);
        // Every tile waits for it: never cancelled.
        let read = self.get(&self.tilejson_url, &|| false).and_then(|bytes| {
            let tilejson = parse_tilejson(&bytes).map_err(TileError::Unavailable)?;
            Ok((tilejson, bytes))
        });
        match read {
            Ok((tilejson, bytes)) => {
                let tilejson = Arc::new(tilejson);
                state.current = Some(tilejson.clone());
                state.read_at = Some(now);
                if let Some(cache) = &self.cache {
                    cache.write_pinned(TILEJSON_FILE, &bytes);
                }
                Ok(tilejson)
            }
            Err(TileError::Missing) => current.ok_or_else(unread),
            Err(error) => current.ok_or(error),
        }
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
        let slot = self.slot(&url);
        let mut decoded = lock(&slot);
        if let Some(layers) = decoded.as_ref() {
            return Ok(layers.clone());
        }
        let kept = self.cache.as_ref().and_then(|cache| cache.get(&url));
        let bytes = match kept {
            Some(bytes) => bytes,
            None => {
                let bytes = self.get(&url, cancelled)?;
                if let Some(cache) = &self.cache {
                    cache.put(&url, &bytes);
                }
                bytes
            }
        };
        if cancelled() {
            return Err(TileError::Cancelled);
        }
        let layers = match decode::decode(&bytes, data) {
            Ok(layers) => Arc::new(layers),
            Err(why) => {
                if let Some(cache) = &self.cache {
                    cache.remove(&url);
                }
                return Err(TileError::Unavailable(format!(
                    "the tile {data} cannot be read: {why}"
                )));
            }
        };
        *decoded = Some(layers.clone());
        Ok(layers)
    }

    /// The memory slot of the tile at `url`, marked used now.
    fn slot(&self, url: &str) -> Arc<Slot> {
        let mut slots = lock(&self.decoded);
        if let Some(at) = slots.iter().position(|(kept, _)| kept == url) {
            let entry = slots.remove(at);
            let slot = entry.1.clone();
            slots.push(entry);
            return slot;
        }
        let slot = Arc::new(Mutex::new(None));
        slots.push((url.to_owned(), slot.clone()));
        if slots.len() > DECODED {
            slots.remove(0);
        }
        slot
    }

    /// The body at `url`: Missing for a 404 or an empty body, Unavailable for no
    /// answer or another status, Cancelled when `cancelled` turns true before the
    /// request starts. Both the flag and the time without network after a request
    /// found no answer are checked again once its turn comes: what changed while it
    /// waited stops it.
    fn get(&self, url: &str, cancelled: &dyn Fn() -> bool) -> Result<Vec<u8>, TileError> {
        let check = || {
            if cancelled() {
                return Err(TileError::Cancelled);
            }
            if lock(&self.unreachable_until).is_some_and(|until| Instant::now() < until) {
                return Err(TileError::Unavailable(
                    "OpenFreeMap could not be reached a moment ago".into(),
                ));
            }
            Ok(())
        };
        check()?;
        let response = {
            let _permit = self.fetching.acquire();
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

/// At most `max` requests at a time.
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

    fn acquire(&self) -> Permit<'_> {
        let mut count = lock(&self.count);
        #[cfg(test)]
        self.waiting.fetch_add(1, Ordering::SeqCst);
        while *count >= self.max {
            count = self
                .freed
                .wait(count)
                .unwrap_or_else(PoisonError::into_inner);
        }
        #[cfg(test)]
        self.waiting.fetch_sub(1, Ordering::SeqCst);
        *count += 1;
        Permit(self)
    }
}

impl Drop for Permit<'_> {
    fn drop(&mut self) {
        *lock(&self.0.count) -= 1;
        self.0.freed.notify_one();
    }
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
        format!(
            r#"{{"tilejson":"3.0.0","maxzoom":14,"tiles":["https://tiles.example/{version}/{{z}}/{{x}}/{{y}}.pbf"]}}"#
        )
        .into_bytes()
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
    fn offline_tiles_are_unavailable_and_fail_fast() {
        let fake = Fake::new("v1");
        fake.offline.store(true, Ordering::Relaxed);
        let map = source(&fake);
        assert!(matches!(
            map.render(&request(1, 0, 0)),
            Err(TileError::Unavailable(_))
        ));
        assert_eq!(fake.calls(), [TILEJSON]);
        // Back online: the TileJSON is not asked again for a minute, so the tiles stay
        // unavailable until then (nothing was ever read).
        fake.offline.store(false, Ordering::Relaxed);
        assert!(matches!(
            map.render(&request(1, 0, 0)),
            Err(TileError::Unavailable(_))
        ));
        assert_eq!(fake.calls(), [TILEJSON]);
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
        // It tried the TileJSON once, and no tile.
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
    }

    impl HttpClient for Arc<Blocking> {
        fn get(&self, url: &str) -> Result<HttpResponse, String> {
            let _ = self.started.lock().unwrap().send(url.to_owned());
            let _ = self.release.lock().unwrap().recv();
            if self.unreachable {
                return Err("unreachable".into());
            }
            Ok(HttpResponse::new(404, Vec::new()))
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
        let (started, starts) = std::sync::mpsc::channel();
        let (release, released) = std::sync::mpsc::channel();
        let client = Arc::new(Blocking {
            started: Mutex::new(started),
            release: Mutex::new(released),
            unreachable: true,
        });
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
        let (started, starts) = std::sync::mpsc::channel();
        let (release, released) = std::sync::mpsc::channel();
        let client = Arc::new(Blocking {
            started: Mutex::new(started),
            release: Mutex::new(released),
            unreachable: false,
        });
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
                    let _permit = semaphore.acquire();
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
        fn a_tilejson_that_fails_brings_a_stand_in() {
            let fake = Arc::new(Fake::default());
            fake.tilejsons.lock().unwrap().push(b"<html>".to_vec());
            let map = source(&fake).with_natural_earth();
            assert!(map.render(&request(3, 4, 2)).unwrap().is_stand_in());
        }
    }

    /// A real tile of Paris from OpenFreeMap: `cargo test --features openfreemap --
    /// --ignored`.
    #[test]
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
    }
}
