//! Measures OpenFreeMap tiles, each step apart: the download (nothing kept yet), the
//! read from the disk cache, the decoding, and the drawing at 512 pixels. Tiles are
//! kept in a temporary folder, removed at the end.
//!
//! ```sh
//! cargo run --release --features openfreemap --example openfreemap_times
//! ```

use std::error::Error;
use std::time::{Duration, Instant};

use map_rs::openfreemap::{DiskCache, HttpClient, OpenFreeMap, UreqClient};
use map_rs::render::TileRequest;
use map_rs::tiles::{TileId, TileSource};
use map_rs::view::project;

fn main() -> Result<(), Box<dyn Error>> {
    let dir = std::env::temp_dir().join(format!("map-rs-times-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    let map = OpenFreeMap::builder()
        .cache(DiskCache::open(&dir, 1 << 30)?)
        .build();
    let cache = map.cache().ok_or("no cache")?;
    // The TileJSON, read with the first tile.
    map.render(&TileRequest::new(
        TileId::new(0, 0, 0).ok_or("not a tile")?,
        512,
    ))?;
    let template = map.tile_url_template().ok_or("no TileJSON")?;
    let client = UreqClient::new();

    // A city, a coast, mountains: 3 by 3 tiles around each.
    let places = [(2.35, 48.86), (-4.49, 48.39), (6.87, 45.92)];
    println!("zoom  tiles  mean KB  download ms  cached ms  decode ms  draw ms  (means; max)");
    for zoom in [6u8, 8, 10, 12, 14, 16] {
        let mut steps = [Vec::new(), Vec::new(), Vec::new(), Vec::new()];
        let mut bytes = 0;
        let mut ids = Vec::new();
        for (lon, lat) in places {
            let (x, y) = project(lon, lat);
            let count = f64::from(1u32 << zoom);
            let (cx, cy) = ((x * count) as u32, (y * count) as u32);
            for (dx, dy) in (0..3).flat_map(|dx| (0..3).map(move |dy| (dx, dy))) {
                ids.push(TileId::new(zoom, cx + dx - 1, cy + dy - 1).ok_or("not a tile")?);
            }
        }
        let url = |id: TileId| {
            template
                .replace("{z}", &id.zoom().to_string())
                .replace("{x}", &id.x().to_string())
                .replace("{y}", &id.y().to_string())
        };
        // The downloads first, kept in the cache.
        if zoom <= 14 {
            for &id in &ids {
                let start = Instant::now();
                let body = client.get(&url(id))?.into_body();
                steps[0].push(start.elapsed());
                bytes += body.len();
                cache.put(&url(id), &body);
            }
        }
        for &id in &ids {
            let request = TileRequest::new(id, 512);
            if zoom > 14 {
                // Overzoomed: the zoom 14 data is decoded once for 16 tiles; the
                // drawing alone, the data in memory.
                map.render(&request)?;
                let start = Instant::now();
                map.render(&request)?;
                steps[3].push(start.elapsed());
                continue;
            }
            let start = Instant::now();
            cache.get(&url(id)).ok_or("not kept")?;
            let cached = start.elapsed();
            steps[1].push(cached);
            // First drawing: the cache read, the decoding and the drawing.
            let start = Instant::now();
            map.render(&request)?;
            let first = start.elapsed();
            // Again: the drawing alone, the data in memory.
            let start = Instant::now();
            map.render(&request)?;
            let draw = start.elapsed();
            steps[2].push(first.saturating_sub(cached + draw));
            steps[3].push(draw);
        }
        let tiles = steps[3].len();
        let cells: Vec<String> = steps
            .iter()
            .map(|times| {
                if times.is_empty() {
                    return "-".into();
                }
                let mean = times.iter().sum::<Duration>().as_secs_f64() * 1e3 / times.len() as f64;
                let max = times.iter().max().map_or(0., |t| t.as_secs_f64() * 1e3);
                format!("{mean:.1}; {max:.0}")
            })
            .collect();
        let kb = bytes as f64 / 1024. / steps[0].len().max(1) as f64;
        println!(
            "{zoom:>4}  {tiles:>5}  {kb:>7.0}  {:>11}  {:>9}  {:>9}  {:>7}",
            cells[0], cells[1], cells[2], cells[3]
        );
    }
    let _ = std::fs::remove_dir_all(&dir);
    Ok(())
}
