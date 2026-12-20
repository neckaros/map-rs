//! Draws OpenFreeMap tiles and two whole views to PNG files, to check the output by
//! eye: Paris at zooms 10, 14 and 16 (drawn from zoom 14, overzoomed), a coast, the
//! dark style. Prints the names each view would write, from its tiles and Natural
//! Earth. Tiles are kept in `<out folder>/cache`.
//!
//! ```sh
//! cargo run --release --features ureq --example openfreemap_tiles [out folder]
//! ```

use std::error::Error;
use std::path::{Path, PathBuf};

use map_rs::labels::{self, TilePlaces};
use map_rs::natural_earth;
use map_rs::openfreemap::{DiskCache, OpenFreeMap};
use map_rs::render::{Color, Style, TileImage, TileRequest};
use map_rs::tiles::{TileId, TileSource};
use map_rs::view::{Viewport, project};
use tiny_skia::{IntSize, Pixmap, PixmapPaint, Transform};

fn main() -> Result<(), Box<dyn Error>> {
    let out = PathBuf::from(std::env::args().nth(1).unwrap_or("examples-out".into()));
    std::fs::create_dir_all(&out)?;
    let cache = DiskCache::open(out.join("cache"), 256 << 20)?;
    let map = OpenFreeMap::builder().cache(cache).build();
    let light = Style::default();
    let dark = Style::default()
        .with_sea(Color::rgb(28, 31, 38))
        .with_land(Color::rgb(48, 52, 61))
        .with_border(Color::rgb(96, 101, 112));

    // Single tiles at a HiDPI size: Paris at 10, 14 and 16 (overzoomed), the
    // calanques east of Marseille (a coast), Paris at 14 in the dark style.
    let tiles = [
        ("paris_z10", 2.35, 48.86, 10, light),
        ("paris_z14", 2.35, 48.86, 14, light),
        ("paris_z16", 2.35, 48.853, 16, light),
        ("coast_z12", 5.45, 43.21, 12, light),
        ("paris_z14_dark", 2.35, 48.86, 14, dark),
    ];
    for (name, lon, lat, zoom, style) in tiles {
        let id = tile_at(lon, lat, zoom)?;
        let image = map.render(&TileRequest::new(id, 512).with_style(style))?;
        let path = out.join(format!(
            "ofm_{name}_{}_{}_{}.png",
            id.zoom(),
            id.x(),
            id.y()
        ));
        write(&image, &path)?;
    }

    // Whole views stitched from their tiles, at whole zooms (tiles at their own size):
    // the seams between tiles should not show.
    let mut view = Viewport::new(1024., 768.);
    view.fit([2.25, 48.81, 2.42, 48.9], 13.);
    view.zoom_by(view.zoom().floor() - view.zoom());
    stitch(&map, &view, light, &out.join("ofm_view_paris_z12.png"))?;
    view.fit([-5.2, 47.7, -2.8, 48.9], 9.);
    view.zoom_by(view.zoom().floor() - view.zoom());
    stitch(
        &map,
        &view,
        dark,
        &out.join("ofm_view_brittany_z8_dark.png"),
    )?;
    println!("written to {}", out.display());
    Ok(())
}

/// The tile of `zoom` holding the point.
fn tile_at(lon: f64, lat: f64, zoom: u8) -> Result<TileId, Box<dyn Error>> {
    let (x, y) = project(lon, lat);
    let count = f64::from(1u32 << zoom);
    Ok(TileId::new(zoom, (x * count) as u32, (y * count) as u32).ok_or("not a tile")?)
}

fn write(image: &TileImage, path: &Path) -> Result<(), Box<dyn Error>> {
    let size = IntSize::from_wh(image.width(), image.height()).ok_or("empty image")?;
    // Opaque pixels: premultiplied or not, the same.
    let pixmap = Pixmap::from_vec(image.rgba().to_vec(), size).ok_or("not an image")?;
    pixmap.save_png(path)?;
    Ok(())
}

fn stitch(
    map: &OpenFreeMap,
    view: &Viewport,
    style: Style,
    path: &Path,
) -> Result<(), Box<dyn Error>> {
    let (width, height) = view.size();
    let mut canvas = Pixmap::new(width as u32, height as u32).ok_or("empty view")?;
    let mut places: Vec<TilePlaces> = Vec::new();
    for tile in view.tiles() {
        let size = tile.size().round() as u32;
        let image = map.render(&TileRequest::new(tile.id(), size).with_style(style))?;
        places.extend(image.places().cloned());
        let int_size = IntSize::from_wh(size, size).ok_or("empty tile")?;
        let pixmap = Pixmap::from_vec(image.into_rgba(), int_size).ok_or("not an image")?;
        let (x, y) = tile.origin();
        canvas.draw_pixmap(
            x.round() as i32,
            y.round() as i32,
            pixmap.as_ref(),
            &PixmapPaint::default(),
            Transform::identity(),
            None,
        );
    }
    canvas.save_png(path)?;
    let names = labels::merge(&places, natural_earth::places());
    let written = labels::place(view, names, |text, _| (text.len() as f32 * 7., 15.));
    let written: Vec<&str> = written.iter().map(|label| label.text()).collect();
    println!("{}: {}", path.display(), written.join(", "));
    Ok(())
}
