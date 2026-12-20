//! Drawing vector shapes on a tile with tiny-skia: what the built-in sources use.
//!
//! Each point is snapped to a grid of the world's pixels, then each ring is clipped to
//! the tile and a margin (Sutherland–Hodgman, so even-odd filling is unchanged inside
//! the tile) and each line cut to it (Liang–Barsky), in `f64`: what reaches tiny-skia
//! stays within a few pixels of the tile, at any zoom.

// Each source uses part of it: without both, the rest is unused.
#![cfg_attr(
    not(all(feature = "natural_earth", feature = "openfreemap")),
    allow(dead_code)
)]

pub(crate) use tiny_skia::FillRule;
use tiny_skia::{Paint, PathBuilder, Pixmap, Stroke, Transform};

use super::{Color, MAX_TILE_SIZE, Style, TileImage, TileRequest};
use crate::tiles::TileError;
use crate::view::TILE_SIZE;

/// A shape of a vector layer, in Mercator, in `f64`: an `f32` between 0 and 1 is off
/// by up to 3e-8, which is pixels from zoom 17 (and 256 pixels at zoom 24 with tiles of
/// 512), while labels and an app's points are placed in `f64`. Only a tile's own
/// pixels become `f32`, for tiny-skia.
pub(crate) struct Shape {
    /// `[x0, y0, x1, y1]` in Mercator, smallest first.
    pub bounds: [f64; 4],
    /// Filled: closed rings, filled even-odd (holes are lakes). Stroked: open lines.
    pub rings: Vec<Vec<[f64; 2]>>,
}

/// Shapes smaller than this, in pixels, are skipped.
const MIN_STEP: f64 = 0.75;

/// Points are snapped to a grid of `1 / SNAP` pixel of the world (not of the tile, so
/// a point near a tile's edge lands on the same spot in both tiles), and a point
/// snapped onto the last one is skipped. Snapping (rather than skipping the points
/// near the last one) keeps the edges two shapes share on top of each other: Natural
/// Earth's land is cut into squares, and a moved point would open a seam between two
/// of them.
const SNAP: f64 = 4.;

/// The least pixels around a tile still drawn; wide borders draw more (`margin`).
const MARGIN: f64 = 4.;

/// Pixels drawn past the image on every side, then cut off. tiny-skia clips what it
/// strokes at the edge of what it draws, which changes the anti-aliasing of lines
/// (thin ones most) within a few pixels of it: past the guard, the image's own pixels,
/// its edges too, are drawn as anywhere else, the same as in the next tile or in a
/// padding.
const GUARD: u32 = 8;

/// How far a stroke reaches past its line, in widths: half a width, and up to twice a
/// width at a mitered corner (tiny-skia's miter limit is 4).
const STROKE_REACH: f64 = 2.;

type Point = (f64, f64);

/// Draws vector shapes on a tile.
pub(crate) struct TilePainter {
    pixmap: Pixmap,
    /// Pixels of the whole world at this tile's zoom and size.
    world: f64,
    /// The top left corner of what is drawn, in pixels of that world: the tile's, less
    /// the padding and the guard.
    origin: Point,
    /// The tile's width, without its padding: strokes are as wide as in a tile of
    /// this size.
    size: f64,
    /// The width drawn: the tile's, its padding and the guard on both sides.
    extent: f64,
    style: Style,
    /// Whether the background is opaque: then every pixel is.
    opaque: bool,
    /// Pixels around the image still drawn: what the widest stroke reaches into it,
    /// at least [`MARGIN`].
    margin: f64,
    /// The image in Mercator, grown by `margin`: shapes outside it are skipped.
    cull: [f64; 4],
    /// The pieces of the last ring or line on the tile, end to end.
    points: Vec<(f32, f32)>,
    /// Where each piece starts in `points`.
    pieces: Vec<usize>,
    /// The ring's points snapped, then clipped (reused buffers).
    snapped: Vec<Point>,
    clipped: Vec<Point>,
}

impl TilePainter {
    /// A tile of the sea's colour, whose widest stroke is a border.
    pub fn new(request: &TileRequest) -> Result<TilePainter, TileError> {
        Self::with_widest_stroke(request, request.style().border_width)
    }

    /// A tile of the sea's colour, whose widest stroke is `widest` pixels wide in a
    /// tile shown at its own size: lines that far outside the tile are still drawn.
    pub fn with_widest_stroke(
        request: &TileRequest,
        widest: f32,
    ) -> Result<TilePainter, TileError> {
        let (size, padding, extent) = (request.size(), request.padding(), request.image_size());
        if size == 0 || extent > MAX_TILE_SIZE {
            return Err(TileError::Failed(format!(
                "a tile image cannot be {extent} pixels wide (a tile of {size} and its \
                 padding; at most {MAX_TILE_SIZE})"
            )));
        }
        let drawn = extent + 2 * GUARD;
        let mut pixmap = Pixmap::new(drawn, drawn).ok_or_else(|| {
            TileError::Failed(format!("a tile image cannot be {extent} pixels wide"))
        })?;
        let style = *request.style();
        pixmap.fill(skia(style.sea));
        let id = request.id();
        let count = f64::from(1u32 << id.zoom());
        let (size, padding) = (f64::from(size), f64::from(padding));
        let world = count * size;
        let stroke = f64::from(widest.max(0.)) * size / TILE_SIZE;
        let margin = MARGIN.max(stroke * STROKE_REACH + 1.);
        // The padding is drawn as the tile is: what reaches into it is kept, the
        // margin counted past it.
        let padding = padding + f64::from(GUARD);
        let reach = (margin + padding) / world;
        let [x0, y0, x1, y1] = id.mercator_bounds();
        Ok(TilePainter {
            pixmap,
            world,
            origin: (
                f64::from(id.x()) * size - padding,
                f64::from(id.y()) * size - padding,
            ),
            size,
            extent: f64::from(drawn),
            style,
            opaque: style.sea.to_rgba()[3] == 255,
            margin,
            cull: [x0 - reach, y0 - reach, x1 + reach, y1 + reach],
            points: Vec::new(),
            pieces: Vec::new(),
            snapped: Vec::new(),
            clipped: Vec::new(),
        })
    }

    /// Paints the whole tile `color`, over what is drawn.
    pub fn fill_background(&mut self, color: Color) {
        self.pixmap.fill(skia(color));
        self.opaque = color.to_rgba()[3] == 255;
    }

    /// Fills `shapes` with the land's colour, even-odd.
    pub fn fill_land(&mut self, shapes: &[Shape]) {
        self.fill(shapes, self.style.land, FillRule::EvenOdd);
    }

    /// Strokes `shapes`' lines with the borders' colour and width.
    pub fn stroke_borders(&mut self, shapes: &[Shape]) {
        self.stroke(shapes, self.style.border, self.style.border_width);
    }

    /// Fills `shapes` with `color`: even-odd (holes are rings inside rings), or by
    /// winding (holes turn the other way, and shapes over each other stay filled).
    pub fn fill(&mut self, shapes: &[Shape], color: Color, rule: FillRule) {
        if color.to_rgba()[3] == 0 {
            return;
        }
        if let Some(path) = self.path(shapes, true) {
            self.pixmap
                .fill_path(&path, &paint(color), rule, Transform::identity(), None);
        }
    }

    /// Strokes `shapes`' lines with `color`, `width` pixels wide in a tile shown at its
    /// own size (wider on a larger tile).
    pub fn stroke(&mut self, shapes: &[Shape], color: Color, width: f32) {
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

    /// The image's pixels: the tile's and its padding's.
    pub fn finish(self) -> TileImage {
        let drawn = self.pixmap.width() as usize;
        let side = drawn - 2 * GUARD as usize;
        // Drawn over an opaque background, every pixel is opaque: premultiplied is the
        // same.
        let pixels = if self.opaque {
            self.pixmap.take()
        } else {
            self.pixmap.take_demultiplied()
        };
        let guard = GUARD as usize;
        // The guard cut off, in place: each row moves to its place, never after its own.
        let mut pixels = pixels;
        for row in 0..side {
            let from = ((row + guard) * drawn + guard) * 4;
            pixels.copy_within(from..from + side * 4, row * side * 4);
        }
        pixels.truncate(side * side * 4);
        TileImage {
            width: side as u32,
            height: side as u32,
            pixels,
            stand_in: false,
            attribution: None,
            places: None,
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
            let [x0, y0, x1, y1] = shape.bounds;
            if x1 < cx0 || x0 > cx1 || y1 < cy0 || y0 > cy1 {
                continue;
            }
            // An island smaller than a step draws nothing.
            if (x1 - x0) * self.world < MIN_STEP && (y1 - y0) * self.world < MIN_STEP {
                continue;
            }
            for ring in &shape.rings {
                self.ring(ring, closed);
                let total = self.points.len();
                let ends = self.pieces.iter().skip(1).copied().chain([total]);
                for (start, end) in self.pieces.iter().copied().zip(ends) {
                    let piece = &self.points[start..end];
                    if piece.len() < least {
                        continue;
                    }
                    builder.move_to(piece[0].0, piece[0].1);
                    for &(x, y) in &piece[1..] {
                        builder.line_to(x, y);
                    }
                    if closed {
                        builder.close();
                    }
                }
            }
        }
        builder.finish()
    }

    /// The pieces of `ring` on the tile, in [`TilePainter::points`] and
    /// [`TilePainter::pieces`]: its points snapped to the world's grid of `1 / SNAP`
    /// pixel, never twice the same in a row, in the tile's pixels; then, when it
    /// reaches past the tile and its margin, a closed ring clipped to them (one piece)
    /// or an open line cut to them (a piece each time it comes back in).
    fn ring(&mut self, ring: &[[f64; 2]], closed: bool) {
        let (lo, hi) = (-self.margin, self.extent + self.margin);
        self.snapped.clear();
        let mut inside = true;
        for &[x, y] in ring {
            let snap =
                |value: f64, origin: f64| (value * self.world * SNAP).round() / SNAP - origin;
            let point = (snap(x, self.origin.0), snap(y, self.origin.1));
            if self.snapped.last() == Some(&point) {
                continue;
            }
            inside &= (lo..=hi).contains(&point.0) && (lo..=hi).contains(&point.1);
            self.snapped.push(point);
        }
        self.points.clear();
        self.pieces.clear();
        if inside {
            self.pieces.push(0);
            let points = self.snapped.iter().map(|&(x, y)| (x as f32, y as f32));
            self.points.extend(points);
        } else if closed {
            clip_ring(&mut self.snapped, &mut self.clipped, lo, hi);
            self.pieces.push(0);
            push_points(&mut self.points, &self.snapped);
        } else {
            cut_line(&self.snapped, lo, hi, &mut self.points, &mut self.pieces);
        }
    }
}

/// `points` as `f32`, each different from the last.
fn push_points(out: &mut Vec<(f32, f32)>, points: &[Point]) {
    for &(x, y) in points {
        let point = (x as f32, y as f32);
        if out.last() != Some(&point) {
            out.push(point);
        }
    }
}

/// Clips the closed ring `ring` to the square from `lo` to `hi` on both axes, in place
/// (Sutherland–Hodgman; `spare` is a buffer). What it covers inside the square, filled
/// even-odd, is unchanged: the parts outside are replaced by lines along its sides.
fn clip_ring(ring: &mut Vec<Point>, spare: &mut Vec<Point>, lo: f64, hi: f64) {
    // Each side: whether a point is on the square's side of it, and where a line
    // from `a` to `b` crosses it.
    let cross_x = |a: Point, b: Point, x: f64| (x, a.1 + (b.1 - a.1) * (x - a.0) / (b.0 - a.0));
    let cross_y = |a: Point, b: Point, y: f64| (a.0 + (b.0 - a.0) * (y - a.1) / (b.1 - a.1), y);
    type Side<'a> = (&'a dyn Fn(Point) -> bool, &'a dyn Fn(Point, Point) -> Point);
    let sides: [Side; 4] = [
        (&|p| p.0 >= lo, &|a, b| cross_x(a, b, lo)),
        (&|p| p.0 <= hi, &|a, b| cross_x(a, b, hi)),
        (&|p| p.1 >= lo, &|a, b| cross_y(a, b, lo)),
        (&|p| p.1 <= hi, &|a, b| cross_y(a, b, hi)),
    ];
    for (keeps, cross) in sides {
        let Some(&last) = ring.last() else {
            return;
        };
        spare.clear();
        let mut previous = last;
        for &point in ring.iter() {
            match (keeps(previous), keeps(point)) {
                (true, true) => spare.push(point),
                (true, false) => spare.push(cross(previous, point)),
                (false, true) => {
                    spare.push(cross(previous, point));
                    spare.push(point);
                }
                (false, false) => {}
            }
            previous = point;
        }
        std::mem::swap(ring, spare);
    }
}

/// Cuts the line `line` to the square from `lo` to `hi` on both axes (Liang–Barsky):
/// its pieces inside, appended to `points`, each one's start in `pieces`.
fn cut_line(
    line: &[Point],
    lo: f64,
    hi: f64,
    points: &mut Vec<(f32, f32)>,
    pieces: &mut Vec<usize>,
) {
    // Whether the last segment kept ended at its own end, inside: the next one, if it
    // starts there, goes on with the same piece.
    let mut open = false;
    for pair in line.windows(2) {
        let (a, b) = (pair[0], pair[1]);
        let Some((t0, t1)) = segment_inside(a, b, lo, hi) else {
            open = false;
            continue;
        };
        let at = |t: f64| (a.0 + (b.0 - a.0) * t, a.1 + (b.1 - a.1) * t);
        if !(open && t0 == 0.) {
            pieces.push(points.len());
            push_points(points, &[at(t0)]);
        }
        let end = at(t1);
        let end = (end.0 as f32, end.1 as f32);
        if points.last() != Some(&end) {
            points.push(end);
        }
        open = t1 == 1.;
    }
}

/// The part of the segment from `a` to `b` inside the square from `lo` to `hi`, as the
/// fractions of the segment where it starts and ends; `None` when it stays outside.
fn segment_inside(a: Point, b: Point, lo: f64, hi: f64) -> Option<(f64, f64)> {
    let (dx, dy) = (b.0 - a.0, b.1 - a.1);
    let (mut t0, mut t1) = (0_f64, 1_f64);
    for (p, q) in [
        (-dx, a.0 - lo),
        (dx, hi - a.0),
        (-dy, a.1 - lo),
        (dy, hi - a.1),
    ] {
        if p == 0. {
            if q < 0. {
                return None;
            }
            continue;
        }
        let t = q / p;
        if p < 0. {
            t0 = t0.max(t);
        } else {
            t1 = t1.min(t);
        }
        if t0 > t1 {
            return None;
        }
    }
    Some((t0, t1))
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
mod tests {
    use super::*;
    use crate::tiles::TileId;

    fn square(x0: f64, y0: f64, x1: f64, y1: f64) -> Shape {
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
    fn far_points_are_clipped_without_changing_the_tile() {
        // A ring around tile 4/5/5 with many points far west of it.
        let mut ring = vec![[0.0, 0.0]];
        ring.extend((0..1000).map(|i| [0.01, f64::from(i) / 1000.]));
        ring.extend([[0.0, 1.0], [1.0, 1.0], [1.0, 0.0]]);
        let id = TileId::new(4, 5, 5).unwrap();
        let mut tile = painter(id, 256);
        tile.ring(&ring, true);
        assert_eq!(tile.pieces, [0]);
        assert!(tile.points.len() < 10, "{}", tile.points.len());
        let (lo, hi) = (-tile.margin as f32, (tile.extent + tile.margin) as f32);
        assert!(
            tile.points
                .iter()
                .all(|&(x, y)| (lo..=hi).contains(&x) && (lo..=hi).contains(&y))
        );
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
    fn a_line_is_cut_into_its_pieces_on_the_tile() {
        // Tile 1/0/0, 100 pixels: a line in, out past its right side, and back in. In
        // the pixels drawn, the guard's 8 included: cut at 100 + 2 * 8 + 4 (the margin).
        let mut tile = painter(TileId::new(1, 0, 0).unwrap(), 100);
        let line = [[0.1, 0.1], [0.4, 0.1], [0.9, 0.1], [0.4, 0.2], [0.3, 0.2]];
        tile.ring(&line, false);
        assert_eq!(tile.pieces, [0, 3]);
        assert_eq!(
            tile.points,
            [
                (28., 28.),
                (88., 28.),
                (120., 28.),
                (120., 41.6),
                (88., 48.),
                (68., 48.)
            ]
        );
        // Wholly outside: nothing.
        tile.ring(&[[0.9, 0.9], [0.95, 0.95]], false);
        assert!(tile.pieces.is_empty() && tile.points.is_empty());
    }

    #[test]
    fn a_point_near_a_tile_s_edge_lands_on_the_same_spot_in_both_tiles() {
        // 255.875 pixels of a world of 512: an eighth of a pixel west of the edge
        // between tiles 1/0/0 and 1/1/0, a half step of the grid. Snapped in the
        // tile's own pixels, it would round to 256 in one and 255.75 in the other.
        let x = 255.875 / 512.;
        let ring = [[x, 0.1], [x + 0.1, 0.1], [x + 0.1, 0.2]];
        let mut spots = Vec::new();
        for column in [0, 1] {
            let mut tile = painter(TileId::new(1, column, 0).unwrap(), 256);
            tile.ring(&ring, false);
            spots.push(f64::from(tile.points[0].0) + tile.origin.0);
        }
        assert_eq!(spots[0], spots[1]);
    }

    #[test]
    fn a_vertex_lands_on_the_pixel_of_its_projection_at_the_deepest_zooms() {
        // A border vertex of the Pyrenees, at zoom 24 with tiles of 512 pixels: in
        // `f32` Mercator it would move by up to 256 pixels.
        // Stored as Natural Earth's files hold it: longitude and latitude in `f32`.
        let (x, y) = crate::view::project(f64::from(2.429856_f32), f64::from(42.367542_f32));
        for (zoom, size) in [(17u8, 512u32), (24, 512), (24, 1024)] {
            let world = f64::from(1u32 << zoom) * f64::from(size);
            let id = TileId::new(
                zoom,
                (x * world / f64::from(size)) as u32,
                (y * world / f64::from(size)) as u32,
            )
            .unwrap();
            let mut tile = painter(id, size);
            tile.ring(&[[x, y], [x + 1e-9, y]], false);
            let (px, py) = tile.points[0];
            let (ox, oy) = tile.origin;
            // Through `f32` Mercator it would be 2 pixels off at zoom 17, 256 at zoom 24.
            assert!((f64::from(x as f32) - x).abs() * world >= 2., "zoom {zoom}");
            // Within the snapping grid (a quarter pixel) of where the view puts it.
            assert!(
                (f64::from(px) + ox - x * world).abs() <= 0.125,
                "zoom {zoom}"
            );
            assert!(
                (f64::from(py) + oy - y * world).abs() <= 0.125,
                "zoom {zoom}"
            );
        }
    }

    #[test]
    fn the_deepest_tiles_of_polar_land_are_drawn() {
        // Land around a pole at the deepest zooms: its far points are millions of
        // pixels away, clipped before tiny-skia sees them.
        let polar = [square(0.2, 0.0, 0.25, 0.01), square(0.4, 0.97, 0.45, 1.0)];
        for (zoom, size, x, y) in [
            (24u8, 512u32, 0.22, 0.005),
            (23, 1024, 0.22, 0.005),
            (24, 512, 0.42, 0.99),
        ] {
            let count = f64::from(1u32 << zoom);
            let id = TileId::new(zoom, (x * count) as u32, (y * count) as u32).unwrap();
            let mut tile = painter(id, size);
            tile.fill_land(&polar);
            assert_eq!(tile.finish().pixel(10, 10), Some(LAND), "{id}");
        }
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
    fn a_tile_of_no_pixels_or_too_many_fails() {
        for size in [0, MAX_TILE_SIZE + 1] {
            let request = TileRequest::new(TileId::new(0, 0, 0).unwrap(), size);
            assert!(matches!(
                TilePainter::new(&request),
                Err(TileError::Failed(_))
            ));
        }
    }
}
