# map-rs

A slippy map for Rust apps, without a UI framework.

The crate makes every tile image; the app only shows tile images and the labels the
crate gives it, with its own toolkit. Nothing in it depends on a UI crate.

- **`view`**: the `Viewport`, Web Mercator: pan, zoom on a point, fit an area, the
  area shown (poles at the edges), and the tiles a view needs (`z/x/y` at a whole
  zoom), each with where it sits on screen and its scale at fractional zooms.
- **`tiles`**: `TileId` and the `TileSource` trait, which draws a tile (and can be
  cancelled, and tells the credit its tiles need). `Fallback` puts a source in front
  of another, which draws the tiles the first has not, and stands in
  (`TileImage::is_stand_in`) for those it cannot reach now.
- **`render`**: a tile drawn to RGBA pixels with [tiny-skia], at the size the app
  gives (256 × the screen's scale, sharp on HiDPI screens), in the `Style` of the
  app's theme (sea, land, borders; water, green, buildings and roads for vector
  tiles, derived from those unless set). Drawing is synchronous and thread-safe: run it
  off the UI thread.
- **`natural_earth`** (default feature): the land, borders and place names of
  [Natural Earth] (public domain), built in, so the map works offline; three
  details picked by the zoom (`Detail::for_zoom`), each read the first time it is
  needed (`preload` reads them ahead).
- **`openfreemap`** (feature, not default): the vector tiles of [OpenFreeMap]
  (OpenStreetMap data, free, no key), fetched online, kept in a folder the app gives
  (`DiskCache`, capped, the least recently used removed first), and drawn by the
  crate in a quiet, light style like OpenFreeMap's Positron, in the app's colours:
  water, parks and woods, buildings, roads by class, borders. Up to zoom 14, deeper
  zooms drawn from the zoom 14 tile. `OpenFreeMap::new().with_natural_earth()` puts
  Natural Earth behind it, for the tiles it cannot give.
- **`ureq`** (feature, not default, turns on `openfreemap`): the HTTP client built
  in, `UreqClient` (ureq over rustls, the system's certificates). Without it, the app
  gives its own client (the `HttpClient` trait) and builds nothing of ureq or TLS.
- **`labels`**: place names placed for a view, as data (text, kind, position,
  anchor): the most important first, none overlapping, inside the view. Text never
  becomes pixels in a tile: fonts and colours are the app's, which measures them.
  The names come from Natural Earth and from OpenFreeMap's tiles (see
  [Place names](#place-names)).
- **`points`**: an app's weighted points on the map: where each is on screen, its
  radius from its share of the heaviest, the one under the pointer, the grid cell
  size for a zoom.

```rust
use map_rs::natural_earth::{self, NaturalEarth};
use map_rs::render::{Color, Style, TileRequest};
use map_rs::tiles::TileSource;
use map_rs::view::Viewport;

let mut view = Viewport::new(800., 600.);
view.fit([-5., 42., 8., 51.], 12.); // France
let style = Style::default().with_land(Color::rgb(240, 238, 230));
for tile in view.tiles() {
    // 256 pixels times the screen's scale, here 2. Off the UI thread in an app.
    let request = TileRequest::new(tile.id(), 512).with_style(style);
    let image = NaturalEarth.render(&request).unwrap();
    // Show `image.rgba()` at `tile.origin()`, `tile.size()` pixels wide.
}
// Then the names, measured with the app's fonts, written over the tiles.
let labels = natural_earth::labels(&view, |text, _kind| (text.len() as f32 * 7., 15.));
```

`cargo run --release --example render_tiles` writes a few tiles and two whole views
to PNG files; `cargo run --release --example tile_times` measures the drawing.

### Showing tiles scaled on a GPU

Between zoom levels a tile is shown larger or smaller than its image, and a GPU's
linear filter then reads half a texel past the image's edge: whatever sits next to it
in a texture atlas, which shows as thin lines between tiles. Ask for a padding of map
around the tile, 1 or 2 pixels (2 is safest), and draw the image that much larger on
every side, clipped to the tile:

```rust,ignore
let request = TileRequest::new(tile.id(), 512).with_padding(2);
let image = source.render(&request)?; // request.image_size() = 516 pixels wide
let scale = tile.size() / 512.;       // screen pixels per image pixel
let pad = 2. * scale;
// Clip to the tile, then paint the whole image around it.
clip(tile.origin(), tile.size());
paint(&image, (tile.origin().0 - pad, tile.origin().1 - pad), tile.size() + 2. * pad);
```

The padding is real map, drawn as the tile is; the tile's own pixels are the same with
or without it. Past what an OpenFreeMap tile's data holds (a few pixels around it,
its buffer) a padding may be the land's or the sea's colour. The padding is part of the
request (a cache keyed by requests keeps padded and unpadded images apart), at most
64 pixels.

### OpenFreeMap

With `features = ["ureq"]` (which turns on `openfreemap`):

```rust
use map_rs::openfreemap::{DiskCache, OpenFreeMap};
use map_rs::render::TileRequest;
use map_rs::tiles::{TileId, TileSource};

let cache = DiskCache::open("cache/tiles", 512 << 20).unwrap(); // 512 MB at most
let map = OpenFreeMap::builder().cache(cache).build().with_natural_earth();
let paris = TileId::new(14, 8299, 5636).unwrap();
// Off the UI thread: it may download the tile.
let image = map.render(&TileRequest::new(paris, 512)).unwrap();
if image.is_stand_in() {
    // OpenFreeMap could not be reached: Natural Earth stood in. Ask again later.
}
if let Some(credit) = image.attribution() {
    // Show `credit.text()` while the tile is on screen.
}
```

- **Tile URLs** come from OpenFreeMap's TileJSON (`https://tiles.openfreemap.org/planet`),
  read at the first tile, a day later, and when tiles fail (at most once a minute):
  they name the version of the planet, which changes when OpenFreeMap rebuilds it.
  The last one read is kept in the cache, by its URL, so an app started offline draws
  the tiles it kept (and one reading another TileJSON never uses it). One read at a time, in the background when there is one to draw with
  meanwhile; started offline with none kept, it is asked again once the network
  may be back (5 s).
- **Errors**: offline, a timeout or a server error is `TileError::Unavailable` (a
  `Fallback` draws a stand-in, the app asks again later); a 404 or an empty tile is
  `TileError::Missing` (Natural Earth draws it for good), but only once the TileJSON
  was read in this run: from a TileJSON kept from an earlier run, or while it is read
  again, the planet may be retired, so the tile is unavailable and asked again. A
  tile kept on disk that
  cannot be read is removed and downloaded again.
- **Decoding** is the crate's own, small reader of Mapbox Vector Tiles: every read
  checked, buffers grown only with what the tile holds, and a tile past 200,000
  features, 200,000 keys and values or 2 million points refused while it is read
  (layers not drawn count too), so a broken or hostile tile is an error, never a
  crash or a huge allocation.
- **Fetching** is blocking, at most 4 requests at a time, with timeouts, through the
  `HttpClient` trait: the app's own (`OpenFreeMap::builder().client(...)`, the
  `openfreemap` feature alone), or `UreqClient` with the `ureq` feature (rustls,
  certificates checked by the system's verifier, gzip). On Android, that verifier
  needs the app to initialize `rustls-platform-verifier`, or the app gives its own
  client. The user agent is `map-rs/<version>`, nothing about the app or its user.
- **Cancelling**: `TileSource::render_cancellable` takes a flag, checked before the
  download, while waiting for a turn, before decoding and before drawing; a
  cancelled drawing is `TileError::Cancelled`, which no fallback draws.
- **Text** is never drawn in a tile: a tile gives its place names as data (below).

`cargo run --release --features ureq --example openfreemap_tiles` writes
OpenFreeMap tiles and views to PNG files; `--example openfreemap_times` measures each
step.

#### Place names

A tile drawn by `OpenFreeMap` also gives its places, as data: `TileImage::places`
(read it before `into_rgba` or `into_bgra`, or take them with `take_places`). They
are the points of the tile's `place` layer
(cities, towns, villages and hamlets, suburbs, quarters and neighbourhoods, states
and provinces) and of its `water_name` layer (oceans, seas, lakes, bays...), each
with its name, kind, position and importance (the lower, the more important). A
city's importance comes from its rank on the scale of Natural Earth's (New York and
Paris about 1, Lyon about 3.5, the smallest cities up to 6.5), so the two compare;
another place's is its class (a state 4, a town 8, a village 11, a neighbourhood
13.5, a sea 3, a lake 9), its rank ordering it within its class only. Only places inside the tile's own area count,
never those of its buffer, so two neighbouring tiles never give the same place; a
tile deeper than zoom 14 gives the places of the zoom 14 tile inside its own area.
Countries, continents, islands and names along lines (rivers, roads) are left out.
No second download, no other cache: the places come with the tile already read.

Names are the local ones (`name`); `OpenFreeMap::builder().language("fr")` prefers
`name:fr` where a place has it. A place with no name is left out. Natural Earth's
names stay in English whatever the language.

The app gives `labels::merge` the places of the tiles shown and Natural Earth's,
then `labels::place` places the result: the most important first, none
overlapping. Merging is needed only when the tiles shown change; placing runs at
every frame (40 tiles of 150 places against all of Natural Earth: about 0.5 ms to
merge, 0.2 ms to place). The one rule of `merge`:

- where a street tile (not a stand-in, which gives no places) covers a place, the
  tile's places are used, not Natural Earth's;
- elsewhere Natural Earth's are, except a settlement with the same name as a tile's
  settlement within about 20 km (the same town, across a tile's edge). Natural
  Earth's names are in English (Munich, Geneva), the tiles' local (München,
  Genève): those never match, but a place a tile covers is left out whatever its
  name;
- countries always come from Natural Earth.

The tiles may be of several zooms (a tile standing in for children not loaded yet):
a tile given twice counts once, and where a deeper tile shows, its places replace
those of the shallower tile under it, which still names the rest of its area.

```rust,ignore
let mut tiles = Vec::new();
for tile in view.tiles() {
    let image = map.render(&TileRequest::new(tile.id(), 512))?;
    tiles.extend(image.places().cloned());
    // Show the image.
}
let names = labels::merge(&tiles, natural_earth::places());
let labels = labels::place(&view, names, |text, kind| measure(text, kind));
```

Kinds (`LabelKind`, open to more): `Country`, `Capital`, `City`, `State`, `Town`,
`Village` (and hamlets), `Suburb` (quarters and neighbourhoods too), `Sea` (and
oceans) and `Water` (lakes, bays, straits...), so the app can write water in its
own style. A settlement's name sits beside its dot, the others' are centered.

#### Terms, credit and privacy

OpenFreeMap is free to use, with no limit on map views. It asks for this credit,
shown while its tiles are on screen: **OpenFreeMap © OpenMapTiles Data from
OpenStreetMap** (the OpenMapTiles and OpenStreetMap parts are required by their
licences). `openfreemap::ATTRIBUTION` holds it, each tile image drawn from
OpenFreeMap carries it (`TileImage::attribution`), and `TileSource::attribution`
gives a source's. Natural Earth needs none. The map data is OpenStreetMap's, under
the [ODbL].

Each tile request tells OpenFreeMap, and its CDN, which area is viewed, from the
app's address (OpenFreeMap says it keeps no addresses in its access logs; see its
[privacy policy]). Its [terms] let an app save areas for offline use only in downloads
of at most 3,000 tiles and 50 MB, 4 requests at a time, with a user agent naming the
app (`UreqClient::with_user_agent`); this crate only fetches the tiles it is asked to
draw.

## Speed

A Natural Earth tile takes well under a millisecond at most zooms (release build,
one thread): at 512 pixels, about 0.7 ms on average at zoom 6 (10m land) and 0.25 ms
from zoom 10, about 6 ms at most for the busiest tile of zooms 0 to 3. Only the shapes a
tile shows are drawn: shapes outside it are skipped, as are those smaller than a
pixel, points are snapped to a quarter pixel of the world, and rings and lines are
clipped to the tile (in `f64`, so the deepest zooms draw as well as the others).

An OpenFreeMap tile at 512 pixels (release build, one thread, three places of 3 by 3
tiles each per zoom), each step apart:

| zoom | tile (KB) | download | read from the cache | decode | draw  |
|-----:|----------:|---------:|--------------------:|-------:|------:|
| 6    | 291       | 35 ms    | 0.4 ms              | 1.2 ms | 12 ms |
| 8    | 211       | 33 ms    | 0.3 ms              | 1.4 ms | 17 ms |
| 10   | 132       | 29 ms    | 0.5 ms              | 1.3 ms | 11 ms |
| 12   | 113       | 28 ms    | 0.3 ms              | 1.2 ms | 6 ms  |
| 14   | 376       | 30 ms    | 0.4 ms              | 2.3 ms | 17 ms |
| 16   | (zoom 14) | -        | -                   | -      | 6 ms  |

The download is from OpenFreeMap's CDN, near, the tile not yet kept; a tile decoded
stays in memory for the tiles drawn from it (the 16 tiles of zoom 16 inside one of
zoom 14). Drawing costs most in the anti-aliased strokes of long roads and in large
natural areas; the slowest tiles take about 35 ms.

Rust 1.88 or later.

## Later

Names of streets along their lines, as data.

## Publishing

The CI publishes a new version to crates.io when it lands on `main`, through crates.io's
trusted publishing: the crate's settings on crates.io name this repository and its
`ci.yml` workflow, which then gets a short-lived token. No token is stored. crates.io
only takes a trusted publisher for a crate it already has, so the first version was
published by hand.

## Licence

The code is licensed under either of

- Apache License, Version 2.0 ([LICENSE-APACHE](LICENSE-APACHE))
- MIT license ([LICENSE-MIT](LICENSE-MIT))

at your option. The Natural Earth data in `data/natural_earth` is public domain. The
tiles fetched from OpenFreeMap are OpenStreetMap data, under the [ODbL]; the crate
holds none (its tests build their own tiles).

Unless you explicitly state otherwise, any contribution intentionally submitted
for inclusion in the work by you, as defined in the Apache-2.0 license, shall be
dual licensed as above, without any additional terms or conditions.

[tiny-skia]: https://crates.io/crates/tiny-skia
[Natural Earth]: https://www.naturalearthdata.com/
[OpenFreeMap]: https://openfreemap.org/
[ODbL]: https://www.openstreetmap.org/copyright
[privacy policy]: https://openfreemap.org/privacy/
[terms]: https://openfreemap.org/tos/
