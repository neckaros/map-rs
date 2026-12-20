//! Drawing vector shapes on a tile with tiny-skia: what the built-in sources use.

// Without a built-in source, nothing draws a tile yet.
#![cfg_attr(not(feature = "natural_earth"), allow(dead_code))]

use tiny_skia::{FillRule, Paint, PathBuilder, Pixmap, Stroke, Transform};

use super::{Color, Style, TileImage, TileRequest};
use crate::tiles::TileError;
use crate::view::TILE_SIZE;

/// A shape of a vector layer, in Mercator.
pub(crate) struct Shape {
    /// `[x0, y0, x1, y1]` in Mercator, smallest first.
    pub bounds: [f32; 4],
    /// Filled: closed rings, filled even-odd (holes are lakes). Stroked: open lines.
    pub rings: Vec<Vec<[f32; 2]>>,
}

/// Shapes smaller than this, in pixels, are skipped.
const MIN_STEP: f64 = 0.75;

/// Points are snapped to a grid of `1 / SNAP` pixel, and a point snapped onto the last
/// one kept is skipped. Snapping (rather than skipping the points near the last one)
/// keeps the edges two shapes share on top of each other: Natural Earth's land is cut
/// into squares, and a moved point would open a seam between two of them.
const SNAP: f64 = 4.;

/// The least pixels around a tile still drawn; wide borders draw more (`margin`).
const MARGIN: f64 = 4.;

/// How far a stroke reaches past its line, in widths: half a width, and up to twice a
/// width at a mitered corner (tiny-skia's miter limit is 4).
const STROKE_REACH: f64 = 2.;

/// Draws vector shapes on a tile.
pub(crate) struct TilePainter {
    pixmap: Pixmap,
    /// Pixels of the whole world at this tile's zoom and size.
    world: f64,
    /// The tile's top left corner, in pixels of that world.
    origin: (f64, f64),
    size: f64,
    style: Style,
    /// Pixels around the tile still drawn: what a border's stroke reaches into it, at
    /// least [`MARGIN`].
    margin: f64,
    /// The tile in Mercator, grown by `margin`: shapes outside it are skipped.
    cull: [f64; 4],
    /// Every ring's points on the tile, reused.
    points: Vec<(f32, f32)>,
}

impl TilePainter {
    /// A tile of the sea's colour.
    pub fn new(request: &TileRequest) -> Result<TilePainter, TileError> {
        let size = request.size();
        let mut pixmap = Pixmap::new(size, size)
            .ok_or_else(|| TileError::Failed(format!("a tile cannot be {size} pixels wide")))?;
        let style = *request.style();
        pixmap.fill(skia(style.sea));
        let id = request.id();
        let count = f64::from(1u32 << id.zoom());
        let size = f64::from(size);
        let world = count * size;
        let stroke = f64::from(style.border_width) * size / TILE_SIZE;
        let margin = MARGIN.max(stroke * STROKE_REACH + 1.);
        let reach = margin / world;
        let [x0, y0, x1, y1] = id.mercator_bounds();
        Ok(TilePainter {
            pixmap,
            world,
            origin: (f64::from(id.x()) * size, f64::from(id.y()) * size),
            size,
            style,
            margin,
            cull: [x0 - reach, y0 - reach, x1 + reach, y1 + reach],
            points: Vec::new(),
        })
    }

    /// Fills `shapes` with the land's colour, even-odd.
    pub fn fill_land(&mut self, shapes: &[Shape]) {
        let color = self.style.land;
        if let Some(path) = self.path(shapes, true) {
            let paint = paint(color);
            self.pixmap.fill_path(
                &path,
                &paint,
                FillRule::EvenOdd,
                Transform::identity(),
                None,
            );
        }
    }

    /// Strokes `shapes`' lines with the borders' colour and width.
    pub fn stroke_borders(&mut self, shapes: &[Shape]) {
        let (color, width) = (self.style.border, self.style.border_width);
        if width <= 0. || color.to_rgba()[3] == 0 {
            return;
        }
        if let Some(path) = self.path(shapes, false) {
            let stroke = Stroke {
                width: width * (self.size / TILE_SIZE) as f32,
                ..Stroke::default()
            };
            self.pixmap
                .stroke_path(&path, &paint(color), &stroke, Transform::identity(), None);
        }
    }

    /// The tile's pixels.
    pub fn finish(self) -> TileImage {
        let (width, height) = (self.pixmap.width(), self.pixmap.height());
        // Drawn over an opaque sea, every pixel is opaque: premultiplied is the same.
        let pixels = if self.style.sea.to_rgba()[3] == 255 {
            self.pixmap.take()
        } else {
            self.pixmap.take_demultiplied()
        };
        TileImage {
            width,
            height,
            pixels,
        }
    }

    /// One path of every ring of `shapes` the tile shows, in its pixels. `None` when
    /// it shows none.
    fn path(&mut self, shapes: &[Shape], closed: bool) -> Option<tiny_skia::Path> {
        // A ring needs three points to fill anything, a line two.
        let least = if closed { 3 } else { 2 };
        let [cx0, cy0, cx1, cy1] = self.cull;
        let mut builder = PathBuilder::new();
        for shape in shapes {
            let [x0, y0, x1, y1] = shape.bounds.map(f64::from);
            if x1 < cx0 || x0 > cx1 || y1 < cy0 || y0 > cy1 {
                continue;
            }
            // An island smaller than a step draws nothing.
            if (x1 - x0) * self.world < MIN_STEP && (y1 - y0) * self.world < MIN_STEP {
                continue;
            }
            for ring in &shape.rings {
                self.ring(ring);
                if self.points.len() < least {
                    continue;
                }
                let (x, y) = self.points[0];
                builder.move_to(x, y);
                for &(x, y) in &self.points[1..] {
                    builder.line_to(x, y);
                }
                if closed {
                    builder.close();
                }
            }
        }
        builder.finish()
    }

    /// `ring`'s points on the tile in [`TilePainter::points`]: snapped to a grid of
    /// `1 / SNAP` pixel, never twice the same in a row, and of a run of points beyond one side of the tile (and its margin),
    /// only the first and the last. The lines between the points left out stay beyond
    /// that side, so what the tile shows of the ring, filled or stroked, is the same.
    fn ring(&mut self, ring: &[[f32; 2]]) {
        let (lo, hi) = (-self.margin, self.size + self.margin);
        let outside = |x: f64, y: f64| -> u8 {
            u8::from(x < lo) | u8::from(x > hi) << 1 | u8::from(y < lo) << 2 | u8::from(y > hi) << 3
        };
        self.points.clear();
        let mut last: Option<(f32, f32)> = None;
        // The sides every point of the run beyond them shares, and its length.
        let (mut run, mut run_len) = (0u8, 0usize);
        for &[x, y] in ring {
            let sx = ((f64::from(x) * self.world - self.origin.0) * SNAP).round() / SNAP;
            let sy = ((f64::from(y) * self.world - self.origin.1) * SNAP).round() / SNAP;
            let point = (sx as f32, sy as f32);
            if last == Some(point) {
                continue;
            }
            last = Some(point);
            let code = outside(sx, sy);
            if code & run != 0 && run_len > 0 {
                run &= code;
                // The run's last point so far is now inside it: left out.
                if run_len >= 2 {
                    self.points.pop();
                }
                self.points.push(point);
                run_len += 1;
            } else {
                self.points.push(point);
                (run, run_len) = (code, usize::from(code != 0));
            }
        }
    }
}

fn paint(color: Color) -> Paint<'static> {
    let mut paint = Paint::default();
    paint.set_color(skia(color));
    paint.anti_alias = true;
    paint
}

fn skia(color: Color) -> tiny_skia::Color {
    let [r, g, b, a] = color.to_rgba();
    tiny_skia::Color::from_rgba8(r, g, b, a)
}

#[cfg(test)]
#[cfg(test)]
mod tests {
    use super::*;
    use crate::tiles::TileId;

    fn square(x0: f32, y0: f32, x1: f32, y1: f32) -> Shape {
        Shape {
            bounds: [x0, y0, x1, y1],
            rings: vec![vec![[x0, y0], [x1, y0], [x1, y1], [x0, y1]]],
        }
    }

    const SEA: Color = Color::rgb(10, 20, 30);
    const LAND: Color = Color::rgb(200, 210, 220);

    fn painter(id: TileId, size: u32) -> TilePainter {
        let style = Style::default().with_sea(SEA).with_land(LAND);
        TilePainter::new(&TileRequest::new(id, size).with_style(style)).unwrap()
    }

    #[test]
    fn land_is_drawn_where_it_is_on_the_tile() {
        // The world's top left quarter is land: tile 1/0/0 is all land, 1/1/0 all sea,
        // and the world's tile half and half.
        let land = [square(0., 0., 0.5, 0.5)];
        let mut tile = painter(TileId::new(1, 0, 0).unwrap(), 64);
        tile.fill_land(&land);
        let image = tile.finish();
        assert_eq!(image.pixel(32, 32), Some(LAND));
        assert_eq!(image.pixel(0, 0), Some(LAND));
        let mut tile = painter(TileId::new(1, 1, 0).unwrap(), 64);
        tile.fill_land(&land);
        assert_eq!(tile.finish().pixel(32, 32), Some(SEA));
        let mut tile = painter(TileId::new(0, 0, 0).unwrap(), 64);
        tile.fill_land(&land);
        let image = tile.finish();
        assert_eq!((image.width(), image.height()), (64, 64));
        assert_eq!(image.pixel(10, 10), Some(LAND));
        assert_eq!(image.pixel(50, 10), Some(SEA));
        assert_eq!(image.pixel(10, 50), Some(SEA));
        assert_eq!(image.pixel(64, 0), None);
    }

    #[test]
    fn a_lake_is_a_hole_and_an_island_in_it_land() {
        let shape = Shape {
            bounds: [0., 0., 1., 1.],
            rings: vec![
                vec![[0., 0.], [1., 0.], [1., 1.], [0., 1.]],
                vec![[0.25, 0.25], [0.75, 0.25], [0.75, 0.75], [0.25, 0.75]],
            ],
        };
        let island = square(0.4, 0.4, 0.6, 0.6);
        let mut tile = painter(TileId::new(0, 0, 0).unwrap(), 100);
        tile.fill_land(&[shape, island]);
        let image = tile.finish();
        assert_eq!(image.pixel(10, 10), Some(LAND));
        assert_eq!(image.pixel(30, 30), Some(SEA));
        assert_eq!(image.pixel(50, 50), Some(LAND));
    }

    #[test]
    fn far_points_are_left_out_without_changing_the_tile() {
        // A ring around tile 4/5/5 with many points far west of it.
        let mut ring = vec![[0.0, 0.0]];
        ring.extend((0..1000).map(|i| [0.01, i as f32 / 1000.]));
        ring.extend([[0.0, 1.0], [1.0, 1.0], [1.0, 0.0]]);
        let id = TileId::new(4, 5, 5).unwrap();
        let mut tile = painter(id, 256);
        tile.ring(&ring);
        assert!(tile.points.len() < 10, "{}", tile.points.len());
        let shape = Shape {
            bounds: [0., 0., 1., 1.],
            rings: vec![ring],
        };
        tile.fill_land(&[shape]);
        let image = tile.finish();
        assert_eq!(image.pixel(0, 0), Some(LAND));
        assert_eq!(image.pixel(255, 255), Some(LAND));
    }

    #[test]
    fn a_transparent_sea_stays_transparent_and_bgra_swaps_red_and_blue() {
        let style = Style::default()
            .with_sea(Color::rgba(0, 0, 0, 0))
            .with_land(Color::rgb(255, 0, 0));
        let request = TileRequest::new(TileId::new(0, 0, 0).unwrap(), 8).with_style(style);
        let mut tile = TilePainter::new(&request).unwrap();
        tile.fill_land(&[square(0., 0., 0.5, 1.)]);
        let image = tile.finish();
        assert_eq!(image.pixel(1, 1), Some(Color::rgb(255, 0, 0)));
        assert_eq!(image.pixel(6, 1), Some(Color::rgba(0, 0, 0, 0)));
        let bgra = image.into_bgra();
        assert_eq!(&bgra[..4], &[0, 0, 255, 255]);
    }

    #[test]
    fn a_wide_border_just_outside_the_tile_still_reaches_into_it() {
        // A line 5 pixels west of tile 1/1/0 (512 pixels), 12 pixels wide.
        let x = 0.5 - 5. / 1024.;
        let line = Shape {
            bounds: [x, 0.1, x, 0.4],
            rings: vec![vec![[x, 0.1], [x, 0.4]]],
        };
        let style = Style::default()
            .with_sea(SEA)
            .with_border(LAND)
            .with_border_width(6.);
        let request = TileRequest::new(TileId::new(1, 1, 0).unwrap(), 512).with_style(style);
        let mut tile = TilePainter::new(&request).unwrap();
        tile.stroke_borders(&[line]);
        let image = tile.finish();
        assert_eq!(image.pixel(0, 256), Some(LAND));
        assert_eq!(image.pixel(2, 256), Some(SEA));
    }

    #[test]
    fn a_tile_of_no_pixels_fails() {
        let request = TileRequest::new(TileId::new(0, 0, 0).unwrap(), 0);
        assert!(matches!(
            TilePainter::new(&request),
            Err(TileError::Failed(_))
        ));
    }
}
