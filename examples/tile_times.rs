//! Measures how long Natural Earth tiles take to draw at each zoom, over a few
//! places, at 256 and 512 pixels.
//!
//! ```sh
//! cargo run --release --example tile_times
//! ```

use std::time::{Duration, Instant};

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
}
