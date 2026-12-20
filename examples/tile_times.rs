//! Measures how long Natural Earth tiles take to draw at each zoom, over a few
//! places, at 256 and 512 pixels, then how long merging the places of 40 tiles with
//! Natural Earth's takes, and placing them.
//!
//! ```sh
//! cargo run --release --example tile_times
//! ```

use std::time::{Duration, Instant};

use map_rs::labels::{self, LabelKind, Place, TilePlaces};
use map_rs::natural_earth::{self, NaturalEarth};
use map_rs::render::{Style, TileRequest};
use map_rs::tiles::TileSource;
use map_rs::view::Viewport;

fn main() {
    let start = Instant::now();
    natural_earth::preload();
    println!("preload: {:.0} ms", start.elapsed().as_secs_f64() * 1e3);

    // Places of every kind: a continent, a coast of fjords and islands, an archipelago,
    // the open sea.
    let places = [
        ("France", [2.35, 46.5]),
        ("Norway", [7.5, 62.]),
        ("Aegean", [25.5, 37.5]),
        ("Indonesia", [120., -2.]),
        ("Pacific", [-150., 0.]),
    ];
    println!("zoom  size  tiles  mean ms  max ms  slowest");
    for zoom in [0u8, 2, 3, 4, 5, 6, 7, 8, 10, 12, 14, 17] {
        for size in [256u32, 512] {
            let mut times: Vec<(Duration, String)> = Vec::new();
            for (name, [lon, lat]) in places {
                let mut view = Viewport::new(1600., 1000.);
                view.fit([lon, lat, lon, lat], f64::from(zoom));
                for tile in view.tiles_at(zoom) {
                    let request = TileRequest::new(tile.id(), size).with_style(Style::default());
                    let start = Instant::now();
                    let image = NaturalEarth.render(&request);
                    let elapsed = start.elapsed();
                    assert!(image.is_ok());
                    times.push((elapsed, format!("{name} {}", tile.id())));
                }
            }
            let total: Duration = times.iter().map(|(time, _)| *time).sum();
            let mean = total.as_secs_f64() * 1e3 / times.len().max(1) as f64;
            let (max, slowest) = times
                .iter()
                .max_by_key(|(time, _)| *time)
                .map(|(time, name)| (time.as_secs_f64() * 1e3, name.as_str()))
                .unwrap_or((0., ""));
            println!(
                "{zoom:>4}  {size:>4}  {:>5}  {mean:>7.2}  {max:>6.2}  {slowest}",
                times.len()
            );
        }
    }
    merge_times();
}

/// Merges the places of the 40 tiles of a view (150 places each, as a busy
/// OpenFreeMap tile) with all of Natural Earth's, and places them.
fn merge_times() {
    println!("zoom  tiles  places  merge ms  place ms");
    for zoom in [6u8, 8, 12] {
        let mut view = Viewport::new(2048., 1280.);
        view.fit([2.35, 46.5, 2.35, 46.5], f64::from(zoom));
        let tiles: Vec<TilePlaces> = view
            .tiles_at(zoom)
            .into_iter()
            .take(40)
            .map(|tile| {
                let [x0, y0, x1, y1] = tile.id().mercator_bounds();
                let places = (0..150)
                    .map(|i| {
                        let (fx, fy) = (f64::from(i % 15) / 15., f64::from(i / 15) / 10.);
                        let (lon, lat) =
                            map_rs::view::unproject(x0 + (x1 - x0) * fx, y0 + (y1 - y0) * fy);
                        Place::new(format!("Town {i}"), LabelKind::Town, lon, lat)
                            .with_importance(8. + i as f32 / 1000.)
                    })
                    .collect();
                TilePlaces::new(tile.id(), places)
            })
            .collect();
        let runs = 200;
        let start = Instant::now();
        let mut merged = Vec::new();
        for _ in 0..runs {
            merged = labels::merge(&tiles, natural_earth::places());
        }
        let merge_ms = start.elapsed().as_secs_f64() * 1e3 / f64::from(runs);
        let start = Instant::now();
        for _ in 0..runs {
            let placed = labels::place(&view, merged.iter().copied(), |text, _| {
                (text.len() as f32 * 7., 15.)
            });
            assert!(!placed.is_empty());
        }
        let place_ms = start.elapsed().as_secs_f64() * 1e3 / f64::from(runs);
        println!(
            "{zoom:>4}  {:>5}  {:>6}  {merge_ms:>8.3}  {place_ms:>8.3}",
            tiles.len(),
            merged.len()
        );
    }
}
