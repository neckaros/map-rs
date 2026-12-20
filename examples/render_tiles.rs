//! Renders a few Natural Earth tiles and two whole views to PNG files, to check the
//! output by eye.
//!
//! ```sh
//! cargo run --release --example render_tiles [out folder]
//! ```

use std::error::Error;
use std::path::{Path, PathBuf};

use map_rs::natural_earth::{self, NaturalEarth};
use map_rs::render::{Color, Style, TileImage, TileRequest};
use map_rs::tiles::{TileId, TileSource};
use map_rs::view::Viewport;
use tiny_skia::{IntSize, Pixmap, PixmapPaint, Transform};

fn main() -> Result<(), Box<dyn Error>> {
    let out = PathBuf::from(std::env::args().nth(1).unwrap_or("examples-out".into()));
    std::fs::create_dir_all(&out)?;
    natural_earth::preload();
    let light = Style::default();
    let dark = Style::default()
        .with_sea(Color::rgb(28, 31, 38))
        .with_land(Color::rgb(48, 52, 61))
        .with_border(Color::rgb(96, 101, 112));

    // Single tiles, at a HiDPI size: the world, Europe, France, the Aegean's islands,
    // Norway's fjords, Paris.
    let tiles = [
        (0, 0, 0),
        (3, 4, 2),
        (6, 32, 22),
        (7, 72, 49),
        (7, 67, 35),
        (10, 518, 352),
    ];
    for (zoom, x, y) in tiles {
        let id = TileId::new(zoom, x, y).ok_or("not a tile")?;
        let image = NaturalEarth.render(&TileRequest::new(id, 512).with_style(light))?;
        write(&image, &out.join(format!("tile_{zoom}_{x}_{y}.png")))?;
    }
    let id = TileId::new(3, 4, 2).ok_or("not a tile")?;
    let image = NaturalEarth.render(&TileRequest::new(id, 512).with_style(dark))?;
    write(&image, &out.join("tile_3_4_2_dark.png"))?;

    // Whole views stitched from their tiles, at whole zooms (tiles at their own size):
    // the seams between tiles should not show.
    let mut view = Viewport::new(1024., 768.);
    view.fit([-12., 35., 30., 60.], 5.);
    stitch(&view, light, &out.join("view_europe_z5.png"))?;
    view.fit([4., 57., 16., 66.], 7.);
    stitch(&view, dark, &out.join("view_norway_z7.png"))?;
    println!("written to {}", out.display());
    Ok(())
}

fn write(image: &TileImage, path: &Path) -> Result<(), Box<dyn Error>> {
    let size = IntSize::from_wh(image.width(), image.height()).ok_or("empty image")?;
    // Opaque pixels: premultiplied or not, the same.
    let pixmap = Pixmap::from_vec(image.rgba().to_vec(), size).ok_or("not an image")?;
    pixmap.save_png(path)?;
    Ok(())
}

fn stitch(view: &Viewport, style: Style, path: &Path) -> Result<(), Box<dyn Error>> {
    let (width, height) = view.size();
    let mut canvas = Pixmap::new(width as u32, height as u32).ok_or("empty view")?;
    let [r, g, b, a] = style.sea().to_rgba();
    canvas.fill(tiny_skia::Color::from_rgba8(r, g, b, a));
    for tile in view.tiles() {
        let size = tile.size().round() as u32;
        let image = NaturalEarth.render(&TileRequest::new(tile.id(), size).with_style(style))?;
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
    Ok(())
}
