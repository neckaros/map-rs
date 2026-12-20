//! Weighted points: an app's data on the map (the photos taken around a place, say),
//! each a position and a weight. The crate never draws them: it says where each is on
//! screen, how large to draw it, which one is under the pointer, and how coarse a grid
//! to group them in for a zoom.

use crate::view::{TILE_SIZE, Viewport, project, unproject};

/// Pixels of a grid cell on screen, about, for [`cell_size`]: the size of a point
/// drawn at its largest.
pub const CELL_PX: f64 = 32.;

/// The radius of a point of the least weight, in pixels.
pub const MIN_RADIUS: f64 = 6.;

/// The radius of the heaviest point, in pixels.
pub const MAX_RADIUS: f64 = 22.;

/// A point on the map, and its weight (how many things are there).
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct WeightedPoint {
    x: f64,
    y: f64,
    weight: u64,
}

impl WeightedPoint {
    /// A point at `lon`, `lat` (degrees) of `weight`.
    pub fn new(lon: f64, lat: f64, weight: u64) -> WeightedPoint {
        let (x, y) = project(lon, lat);
        WeightedPoint { x, y, weight }
    }

    /// A point at Mercator `x`, `y` of `weight`.
    pub fn from_mercator(x: f64, y: f64, weight: u64) -> WeightedPoint {
        WeightedPoint { x, y, weight }
    }

    /// Where it is, in Mercator.
    pub fn mercator(&self) -> (f64, f64) {
        (self.x, self.y)
    }

    /// Where it is, longitude and latitude.
    pub fn lon_lat(&self) -> (f64, f64) {
        unproject(self.x, self.y)
    }

    /// Its weight.
    pub fn weight(&self) -> u64 {
        self.weight
    }

    /// Where it is in the view, in pixels.
    pub fn screen_position(&self, view: &Viewport) -> (f64, f64) {
        view.screen_point(self.x, self.y)
    }
}

/// The heaviest weight of `points`, 0 without points: the `max` of [`radius`],
/// [`share`] and [`point_at`].
pub fn max_weight(points: &[WeightedPoint]) -> u64 {
    points.iter().map(|point| point.weight).max().unwrap_or(0)
}

/// A weight's share of the heaviest, from 0 to 1, on a log scale: a point of a
/// hundred things is not a hundred times as large as one of one.
pub fn share(weight: u64, max: u64) -> f64 {
    let share = (weight as f64).ln_1p() / (max.max(1) as f64).ln_1p();
    share.clamp(0., 1.)
}

/// The radius of a point in pixels, from its share of the heaviest: from a dot
/// ([`MIN_RADIUS`]) to a large blot ([`MAX_RADIUS`]).
pub fn radius(weight: u64, max: u64) -> f64 {
    MIN_RADIUS + (MAX_RADIUS - MIN_RADIUS) * share(weight, max)
}

/// The point under `at` (pixels of the view): within 1.3 times its [`radius`], the
/// nearest when several are.
pub fn point_at<'a>(
    view: &Viewport,
    points: &'a [WeightedPoint],
    max: u64,
    at: (f64, f64),
) -> Option<&'a WeightedPoint> {
    points
        .iter()
        .filter_map(|point| {
            let (sx, sy) = point.screen_position(view);
            let distance = ((sx - at.0).powi(2) + (sy - at.1).powi(2)).sqrt();
            (distance <= radius(point.weight, max) * 1.3).then_some((distance, point))
        })
        .min_by(|a, b| a.0.total_cmp(&b.0))
        .map(|(_, point)| point)
}

/// The size in degrees of a grid cell to group points in at `zoom`: about [`CELL_PX`]
/// on screen, one of the sizes `45 / 2^n`, so the cells stay the same while the map
/// pans and zooms within a level.
pub fn cell_size(zoom: f64) -> f64 {
    let level = zoom.floor().max(0.);
    let pixels = TILE_SIZE * level.exp2();
    // `CELL_PX` of a world `pixels` wide, as a power of two of 360 degrees.
    let degrees = 360. * CELL_PX / pixels;
    45. / (45. / degrees).log2().round().exp2()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_point_grows_with_its_weight() {
        assert!(radius(1, 1000) < radius(100, 1000));
        assert_eq!(radius(1000, 1000), 22.);
        assert!(radius(0, 0) >= 6.);
        assert_eq!(share(1000, 1000), 1.);
        assert_eq!(share(0, 1000), 0.);
        let points = [WeightedPoint::new(0., 0., 3), WeightedPoint::new(1., 1., 9)];
        assert_eq!(max_weight(&points), 9);
        assert_eq!(max_weight(&[]), 0);
    }

    #[test]
    fn the_point_under_the_pointer_is_found() {
        let mut view = Viewport::new(800., 600.);
        view.zoom_by(3.);
        let paris = WeightedPoint::new(2.35, 48.85, 10);
        let (sx, sy) = paris.screen_position(&view);
        assert_eq!(point_at(&view, &[paris], 10, (sx + 3., sy)), Some(&paris));
        assert_eq!(point_at(&view, &[paris], 10, (sx + 200., sy)), None);
        let (lon, lat) = paris.lon_lat();
        assert!((lon - 2.35).abs() < 1e-9 && (lat - 48.85).abs() < 1e-9);
    }

    #[test]
    fn cells_are_about_a_point_wide_and_stay_within_a_level() {
        let mut view = Viewport::new(1024., 1024.);
        let world = cell_size(view.zoom());
        assert_eq!(world, 45. / 4.);
        view.zoom_by(0.5);
        assert_eq!(cell_size(view.zoom()), world);
        view.zoom_by(0.6);
        assert_eq!(cell_size(view.zoom()), world / 2.);
        // On screen, about CELL_PX.
        let pixels = cell_size(view.zoom()) / 360. * TILE_SIZE * view.zoom().floor().exp2();
        assert!(
            (CELL_PX / 1.5..=CELL_PX * 1.5).contains(&pixels),
            "{pixels}"
        );
    }
}
