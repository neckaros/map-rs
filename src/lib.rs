//! A slippy map for Rust apps, without a UI framework.
//!
//! The crate makes every tile image; the app only shows tile images and the labels the
//! crate gives it, with its own toolkit.
//!
//! - [`view`]: the [`Viewport`](view::Viewport), Web Mercator, panned and zoomed, and
//!   the tiles it needs ([`Viewport::tiles`](view::Viewport::tiles)), each with where
//!   it sits on screen.
//! - [`tiles`]: tile ids ([`TileId`](tiles::TileId)) and the
//!   [`TileSource`](tiles::TileSource) trait, which draws a tile.
//! - [`render`]: a tile drawn to RGBA pixels, at the size the app gives and in the
//!   [`Style`](render::Style) of its theme.
//! - `natural_earth` (the default `natural_earth` feature): the land, borders and
//!   place names of Natural Earth, built in, so the map works offline.
//! - `openfreemap` (the `openfreemap` feature): OpenFreeMap's vector tiles
//!   (OpenStreetMap data), fetched online, kept on disk, drawn in a quiet style in
//!   the app's colours, with Natural Earth behind them for the tiles they cannot give;
//!   the `ureq` feature adds the HTTP client built in, else the app gives its own.
//! - [`labels`]: place names placed for a view, as data, from Natural Earth and from
//!   the tiles shown ([`labels::merge`]); the app writes them.
//! - [`points`]: an app's weighted points on the map: where, how large, which one is
//!   under the pointer.
//!
//! Drawing a tile is synchronous and thread-safe: the app runs it off its UI thread.
//!
//! ```
//! # #[cfg(feature = "natural_earth")] {
//! use map_rs::natural_earth::{self, NaturalEarth};
//! use map_rs::render::{Color, Style, TileRequest};
//! use map_rs::tiles::TileSource;
//! use map_rs::view::Viewport;
//!
//! let mut view = Viewport::new(800., 600.);
//! view.fit([-5., 42., 8., 51.], 12.);
//! let style = Style::default().with_land(Color::rgb(240, 238, 230));
//! for tile in view.tiles() {
//!     // 256 pixels times the screen's scale, here 2.
//!     let request = TileRequest::new(tile.id(), 512).with_style(style);
//!     let image = NaturalEarth.render(&request).unwrap();
//!     // Show `image.rgba()` at `tile.origin()`, `tile.size()` pixels wide.
//!     assert_eq!(image.width(), 512);
//! }
//! // Then the names, measured with the app's fonts.
//! let labels = natural_earth::labels(&view, |text, _kind| (text.len() as f32 * 7., 15.));
//! assert!(labels.iter().any(|label| label.text() == "Paris"));
//! # }
//! ```

#![forbid(unsafe_code)]
#![warn(missing_docs)]

pub mod labels;
#[cfg(feature = "natural_earth")]
pub mod natural_earth;
#[cfg(feature = "openfreemap")]
pub mod openfreemap;
pub mod points;
pub mod render;
pub mod tiles;
pub mod view;
