# map-rs

A slippy map for Rust apps, without a UI framework.

The crate makes every tile image; the app only shows tile images and the labels the
crate gives it, with its own toolkit. Nothing in it depends on a UI crate.

- **`view`**: the `Viewport`, Web Mercator: pan, zoom on a point, fit an area, the
  area shown (poles at the edges), and the tiles a view needs (`z/x/y` at a whole
  zoom), each with where it sits on screen and its scale at fractional zooms.
- **`tiles`**: `TileId` and the `TileSource` trait, which draws a tile. `Fallback`
  puts a source in front of another, which draws the tiles the first has not, and
  stands in (`TileImage::is_stand_in`) for those it cannot reach now.
- **`render`**: a tile drawn to RGBA pixels with [tiny-skia], at the size the app
  gives (256 × the screen's scale, sharp on HiDPI screens), in the `Style` of the
  app's theme (sea, land, borders). Drawing is synchronous and thread-safe: run it
  off the UI thread.
- **`natural_earth`** (default feature): the land, borders and place names of
  [Natural Earth] (public domain), built in, so the map works offline; three
  details picked by the zoom (`Detail::for_zoom`), each read the first time it is
  needed (`preload` reads them ahead).
- **`labels`**: place names placed for a view, as data (text, kind, position,
  anchor): the most important first, none overlapping, inside the view. Text never
  becomes pixels in a tile: fonts and colours are the app's, which measures them.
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

## Speed

A Natural Earth tile takes well under a millisecond at most zooms (release build,
one thread): at 512 pixels, about 0.7 ms on average at zoom 6 (10m land) and 0.25 ms
from zoom 10, about 6 ms at most for the busiest tile of zooms 0 to 3. Only the shapes a
tile shows are drawn: shapes outside it are skipped, as are those smaller than a
pixel, points are snapped to a quarter pixel of the world, and rings and lines are
clipped to the tile (in `f64`, so the deepest zooms draw as well as the others).

Rust 1.88 or later.

## Later

Online vector tiles (OpenFreeMap) are planned as another `TileSource`, with Natural
Earth behind them in a `Fallback` for the tiles they cannot give.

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

at your option. The Natural Earth data in `data/natural_earth` is public domain.

Unless you explicitly state otherwise, any contribution intentionally submitted
for inclusion in the work by you, as defined in the Apache-2.0 license, shall be
dual licensed as above, without any additional terms or conditions.

[tiny-skia]: https://crates.io/crates/tiny-skia
[Natural Earth]: https://www.naturalearthdata.com/
