//! The view of the map: the Web Mercator projection, the part of the world a map of a
//! given size shows, panned and zoomed, and the tiles it needs.
//!
//! Coordinates: longitude and latitude in degrees; Mercator `x` and `y` from 0 to 1
//! (west to east, north to south); pixels from the view's top left corner.

use crate::tiles::TileId;

/// Pixels of the whole world at zoom 0, and of a tile at any zoom: the size of web
/// map tiles.
pub const TILE_SIZE: f64 = 256.;

/// The last latitude Web Mercator shows, north and south.
pub const MAX_LAT: f64 = 85.051_128_779_806_59;

/// The deepest zoom: a few streets.
pub const MAX_ZOOM: f64 = 17.;

/// Longitude and latitude (degrees) to Mercator `x` and `y`, each from 0 to 1. The
/// latitude is clamped to [`MAX_LAT`].
pub fn project(lon: f64, lat: f64) -> (f64, f64) {
    let lat = lat.clamp(-MAX_LAT, MAX_LAT).to_radians();
    let x = (lon + 180.) / 360.;
    let y = (1. - (lat.tan() + 1. / lat.cos()).ln() / std::f64::consts::PI) / 2.;
    (x, y)
}

/// Mercator `x` and `y` to longitude and latitude (degrees).
pub fn unproject(x: f64, y: f64) -> (f64, f64) {
    let lon = x * 360. - 180.;
    let lat = (std::f64::consts::PI * (1. - 2. * y))
        .sinh()
        .atan()
        .to_degrees();
    (lon, lat)
}

/// What the map shows: its center (Mercator), its zoom (the world is
/// `TILE_SIZE * 2^zoom` pixels wide) and its size in pixels.
///
/// The world shows once, never repeated: the view stays inside it, and centers it when
/// it is smaller than the view.
///
/// ```
/// use map_rs::view::Viewport;
///
/// let mut view = Viewport::new(800., 600.);
/// view.fit([-5., 42., 8., 51.], 12.); // France
/// view.pan(100., 0.);
/// view.zoom_at(1., (400., 300.));
/// let [west, south, east, north] = view.area();
/// assert!(west < east && south < north);
/// ```
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Viewport {
    center: (f64, f64),
    zoom: f64,
    size: (f64, f64),
}

impl Default for Viewport {
    /// The whole world in one tile.
    fn default() -> Self {
        Viewport {
            center: (0.5, 0.5),
            zoom: 0.,
            size: (TILE_SIZE, TILE_SIZE),
        }
    }
}

impl Viewport {
    /// A view of `width × height` pixels showing the whole world.
    pub fn new(width: f64, height: f64) -> Viewport {
        let mut view = Viewport::default();
        view.resize(width, height);
        view
    }

    /// The zoom: the world is `TILE_SIZE * 2^zoom` pixels wide.
    pub fn zoom(&self) -> f64 {
        self.zoom
    }

    /// The center of the view, Mercator `x` and `y`.
    pub fn center(&self) -> (f64, f64) {
        self.center
    }

    /// The size of the view in pixels, width then height.
    pub fn size(&self) -> (f64, f64) {
        self.size
    }

    /// The world's width in pixels.
    pub fn world(&self) -> f64 {
        TILE_SIZE * self.zoom.exp2()
    }

    /// The least zoom: the whole world in the view, as wide or as tall as it (the sea
    /// around it on the other side).
    pub fn min_zoom(&self) -> f64 {
        (self.size.0.min(self.size.1).max(1.) / TILE_SIZE)
            .log2()
            .max(0.)
    }

    /// The view at a new size, its center kept.
    pub fn resize(&mut self, width: f64, height: f64) {
        self.size = (width.max(1.), height.max(1.));
        self.clamp();
    }

    /// Mercator to pixels of the view.
    pub fn screen_point(&self, x: f64, y: f64) -> (f64, f64) {
        let world = self.world();
        (
            (x - self.center.0) * world + self.size.0 / 2.,
            (y - self.center.1) * world + self.size.1 / 2.,
        )
    }

    /// Pixels of the view to Mercator.
    pub fn mercator_point(&self, px: f64, py: f64) -> (f64, f64) {
        let world = self.world();
        (
            self.center.0 + (px - self.size.0 / 2.) / world,
            self.center.1 + (py - self.size.1 / 2.) / world,
        )
    }

    /// Moves the map by a drag of `dx`, `dy` pixels.
    pub fn pan(&mut self, dx: f64, dy: f64) {
        let world = self.world();
        self.center.0 -= dx / world;
        self.center.1 -= dy / world;
        self.clamp();
    }

    /// Zooms by `levels` (1 doubles the scale), keeping the point under `anchor`
    /// (pixels of the view) where it is.
    pub fn zoom_at(&mut self, levels: f64, anchor: (f64, f64)) {
        let under = self.mercator_point(anchor.0, anchor.1);
        self.zoom = (self.zoom + levels).clamp(self.min_zoom(), MAX_ZOOM);
        let world = self.world();
        self.center = (
            under.0 - (anchor.0 - self.size.0 / 2.) / world,
            under.1 - (anchor.1 - self.size.1 / 2.) / world,
        );
        self.clamp();
    }

    /// Zooms by `levels` around the view's center.
    pub fn zoom_by(&mut self, levels: f64) {
        self.zoom_at(levels, (self.size.0 / 2., self.size.1 / 2.));
    }

    /// Shows the area `[west, south, east, north]` (degrees) as large as it fits, with
    /// a margin, at most `max_zoom`.
    pub fn fit(&mut self, area: [f64; 4], max_zoom: f64) {
        let [west, south, east, north] = area;
        let (x0, y0) = project(west, north);
        let (x1, y1) = project(east, south);
        let margin = 0.8;
        let width = (x1 - x0).max(1e-9) * TILE_SIZE;
        let height = (y1 - y0).max(1e-9) * TILE_SIZE;
        let zoom = (self.size.0 * margin / width)
            .min(self.size.1 * margin / height)
            .log2();
        self.zoom = zoom.min(max_zoom).clamp(self.min_zoom(), MAX_ZOOM);
        self.center = ((x0 + x1) / 2., (y0 + y1) / 2.);
        self.clamp();
    }

    /// The area shown, `[west, south, east, north]` in degrees, kept inside the world.
    /// The map's top or bottom edge shown holds the pole beyond it: the latitudes past
    /// [`MAX_LAT`] are drawn on that edge.
    pub fn area(&self) -> [f64; 4] {
        let (x0, y0) = self.mercator_point(0., 0.);
        let (x1, y1) = self.mercator_point(self.size.0, self.size.1);
        let (west, mut north) = unproject(x0.clamp(0., 1.), y0.clamp(0., 1.));
        let (east, mut south) = unproject(x1.clamp(0., 1.), y1.clamp(0., 1.));
        if y0 <= 0. {
            north = 90.;
        }
        if y1 >= 1. {
            south = -90.;
        }
        [west, south, east, north]
    }

    /// The area shown in Mercator, `[x0, y0, x1, y1]`, for culling shapes. It may reach
    /// past the world (below 0 or above 1) when the world is smaller than the view.
    pub fn mercator_area(&self) -> [f64; 4] {
        let (x0, y0) = self.mercator_point(0., 0.);
        let (x1, y1) = self.mercator_point(self.size.0, self.size.1);
        [x0, y0, x1, y1]
    }

    /// The zoom of the tiles drawn for this view: the zoom rounded, so a tile shows
    /// between 0.71 and 1.41 times its own size.
    pub fn tile_zoom(&self) -> u8 {
        // The zoom stays within 0 and `MAX_ZOOM`: the cast keeps it whole.
        self.zoom.round().clamp(0., MAX_ZOOM) as u8
    }

    /// The tiles the view needs at [`Viewport::tile_zoom`], the nearest to its center
    /// first.
    pub fn tiles(&self) -> Vec<VisibleTile> {
        self.tiles_at(self.tile_zoom())
    }

    /// The tiles of zoom `zoom` the view shows, where each sits and how large, the
    /// nearest to the view's center first. Every pixel of the world in view is in one
    /// of them.
    pub fn tiles_at(&self, zoom: u8) -> Vec<VisibleTile> {
        let count = f64::from(1u32 << zoom.min(TileId::MAX_ZOOM));
        let [x0, y0, x1, y1] = self.mercator_area();
        let range = |from: f64, to: f64| {
            let first = (from * count).floor().max(0.);
            let last = ((to * count).ceil() - 1.).min(count - 1.);
            // Both are whole numbers inside the world: the casts keep them.
            (first as u32, last as u32, first <= last)
        };
        let (left, right, any_x) = range(x0, x1);
        let (top, bottom, any_y) = range(y0, y1);
        if !any_x || !any_y {
            return Vec::new();
        }
        let size = self.world() / count;
        let (cx, cy) = (self.size.0 / 2., self.size.1 / 2.);
        let mut tiles: Vec<VisibleTile> = (top..=bottom)
            .flat_map(|y| (left..=right).map(move |x| (x, y)))
            .filter_map(|(x, y)| {
                let id = TileId::new(zoom, x, y)?;
                let origin = self.screen_point(f64::from(x) / count, f64::from(y) / count);
                Some(VisibleTile { id, origin, size })
            })
            .collect();
        let distance = |tile: &VisibleTile| {
            let half = tile.size / 2.;
            (tile.origin.0 + half - cx).powi(2) + (tile.origin.1 + half - cy).powi(2)
        };
        tiles.sort_by(|a, b| distance(a).total_cmp(&distance(b)));
        tiles
    }

    /// Keeps the zoom in its range and the view inside the world.
    fn clamp(&mut self) {
        self.zoom = self.zoom.clamp(self.min_zoom(), MAX_ZOOM);
        let world = self.world();
        let axis = |center: f64, size: f64| {
            let half = size / 2. / world;
            if half >= 0.5 {
                0.5
            } else {
                center.clamp(half, 1. - half)
            }
        };
        self.center = (
            axis(self.center.0, self.size.0),
            axis(self.center.1, self.size.1),
        );
    }
}

/// A tile a view shows: which one, and where it sits in the view.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct VisibleTile {
    id: TileId,
    origin: (f64, f64),
    size: f64,
}

impl VisibleTile {
    /// The tile.
    pub fn id(&self) -> TileId {
        self.id
    }

    /// Its top left corner, in pixels of the view.
    pub fn origin(&self) -> (f64, f64) {
        self.origin
    }

    /// Its width and height on screen, in pixels of the view.
    pub fn size(&self) -> f64 {
        self.size
    }

    /// How much larger than [`TILE_SIZE`] it shows: from 0.71 to 1.41 at the view's
    /// own tile zoom.
    pub fn scale(&self) -> f64 {
        self.size / TILE_SIZE
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn near(a: f64, b: f64) -> bool {
        (a - b).abs() < 1e-6
    }

    #[test]
    fn mercator_goes_back_to_degrees() {
        for (lon, lat) in [(0., 0.), (2.35, 48.85), (-74., 40.7), (178., -17.7)] {
            let (x, y) = project(lon, lat);
            let (lon2, lat2) = unproject(x, y);
            assert!(near(lon, lon2) && near(lat, lat2), "{lon} {lat}");
        }
        assert_eq!(project(-180., MAX_LAT).0, 0.);
        assert!(near(project(0., MAX_LAT).1, 0.));
        assert!(near(project(0., -90.).1, 1.));
    }

    #[test]
    fn the_whole_world_fits_the_view_at_the_least_zoom() {
        let mut view = Viewport::new(1024., 600.);
        let least = (600_f64 / TILE_SIZE).log2();
        assert!(near(view.zoom(), least));
        // Zooming out further does nothing: the world never gets smaller than the view.
        view.zoom_by(-3.);
        assert!(near(view.zoom(), least));
        // All of it, the poles too.
        assert_eq!(view.area(), [-180., -90., 180., 90.]);
        // Zoomed in on the middle: no pole.
        view.zoom_by(3.);
        let [_, south, _, north] = view.area();
        assert!(north < MAX_LAT && south > -MAX_LAT);
    }

    #[test]
    fn zooming_keeps_the_point_under_the_pointer() {
        let mut view = Viewport::new(800., 600.);
        view.zoom_by(3.);
        let anchor = (200., 150.);
        let before = view.mercator_point(anchor.0, anchor.1);
        view.zoom_at(1.5, anchor);
        let after = view.mercator_point(anchor.0, anchor.1);
        assert!(near(before.0, after.0) && near(before.1, after.1));
    }

    #[test]
    fn panning_stays_inside_the_world() {
        let mut view = Viewport::new(800., 600.);
        view.zoom_by(2.);
        view.pan(1e6, 1e6);
        // The top left corner: the pole above the map's top edge.
        let [west, _, _, north] = view.area();
        assert!(near(west, -180.));
        assert!(near(north, 90.));
    }

    #[test]
    fn a_fitted_area_is_shown_whole() {
        let mut view = Viewport::new(800., 600.);
        // France.
        view.fit([-5., 42., 8., 51.], MAX_ZOOM);
        let [west, south, east, north] = view.area();
        assert!(west < -5. && east > 8. && south < 42. && north > 51.);
        assert!(east - west < 40.);
        // One place: as deep as allowed.
        view.fit([2.35, 48.85, 2.35, 48.85], 12.);
        assert!(near(view.zoom(), 12.));
    }

    #[test]
    fn the_tiles_cover_the_view() {
        let mut view = Viewport::new(800., 600.);
        // The whole world at zoom log2(600 / 256) = 1.23: zoom 1, four tiles, the world
        // centered, as tall as the view.
        assert_eq!(view.tile_zoom(), 1);
        let tiles = view.tiles();
        assert_eq!(tiles.len(), 4);
        let scale = 600. / 512.;
        for tile in &tiles {
            assert!(near(tile.size(), 300.) && near(tile.scale(), scale));
        }
        let first = tiles
            .iter()
            .find(|tile| tile.id() == TileId::new(1, 0, 0).unwrap());
        assert_eq!(first.map(|tile| tile.origin()), Some((100., 0.)));

        // Zoomed on Paris: every pixel of the view in a tile, none fully outside.
        view.fit([2.3, 48.8, 2.4, 48.9], 9.6);
        assert_eq!(view.tile_zoom(), 10);
        let tiles = view.tiles();
        let (width, height) = view.size();
        for tile in &tiles {
            let (x, y) = tile.origin();
            assert!(x < width && y < height && x + tile.size() > 0. && y + tile.size() > 0.);
        }
        for (px, py) in [
            (0., 0.),
            (width - 1., height - 1.),
            (400., 300.),
            (0., 599.),
        ] {
            assert!(
                tiles.iter().any(|tile| {
                    let (x, y) = tile.origin();
                    (x..x + tile.size()).contains(&px) && (y..y + tile.size()).contains(&py)
                }),
                "{px} {py}"
            );
        }
        // The nearest to the center first.
        let (x, y) = tiles[0].origin();
        assert!((x..x + tiles[0].size()).contains(&400.));
        assert!((y..y + tiles[0].size()).contains(&300.));
        // Paris' tile at zoom 10 is 518/352.
        assert!(
            tiles
                .iter()
                .any(|tile| tile.id() == TileId::new(10, 518, 352).unwrap())
        );
    }
}
