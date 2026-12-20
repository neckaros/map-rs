//! Place names as data: which names a view writes and where.
//!
//! Text never becomes pixels in a tile: fonts and colours are the app's. The app
//! gives the view and a measure of a text (its width and height in pixels, for a kind
//! of name), and [`place`] answers the names to write, the most important first, none
//! overlapping another, all inside the view, each with its position. The app writes
//! them over the tiles, a city's dot too (a circle of [`DOT_RADIUS`]).
//!
//! Names come from Natural Earth (built in, the whole world, about 7,300 places) and
//! from the tiles of a source that gives its places with its images (OpenFreeMap: the
//! towns, villages, suburbs and waters of each tile). [`merge`] makes one list of
//! them, by one rule: where a tile shown gives its places, they are used; elsewhere,
//! Natural Earth's.

use std::collections::HashMap;
use std::sync::Arc;

use crate::tiles::TileId;
use crate::view::{Viewport, project, unproject};

/// Pixels each name keeps clear around it: the box of every name written is grown by
/// this on each side, and two grown boxes never overlap, so two names stay at least
/// twice this apart.
pub const GAP: f32 = 6.;

/// The most names a view writes.
pub const MAX_LABELS: usize = 150;

/// The radius of a city's dot, in pixels; its name starts a diameter to its right.
pub const DOT_RADIUS: f32 = 2.5;

/// What a place name names: the app picks a font and a colour for each.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
#[non_exhaustive]
pub enum LabelKind {
    /// A country.
    Country,
    /// A country's capital.
    Capital,
    /// A city (Natural Earth's cities and towns are all cities).
    City,
    /// A state, a province or a region of a country.
    State,
    /// A town.
    Town,
    /// A village or a hamlet.
    Village,
    /// A part of a city: a suburb, a quarter, a neighbourhood.
    Suburb,
    /// An ocean or a sea.
    Sea,
    /// Other water: a lake, a bay, a strait, a lagoon, a reservoir.
    Water,
}

impl LabelKind {
    /// How its name sits on its place: a settlement's beside its dot, the others'
    /// centered.
    pub fn anchor(self) -> Anchor {
        match self {
            LabelKind::Capital | LabelKind::City | LabelKind::Town | LabelKind::Village => {
                Anchor::BesideDot
            }
            LabelKind::Country
            | LabelKind::State
            | LabelKind::Suburb
            | LabelKind::Sea
            | LabelKind::Water => Anchor::Center,
        }
    }
}

/// How a name sits on its place.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
#[non_exhaustive]
pub enum Anchor {
    /// Centered on it.
    Center,
    /// To the right of a dot on it, centered on the dot's height.
    BesideDot,
}

/// A place with a name: where it is, what it is, how important it is and the zooms of
/// the view it shows at.
#[derive(Debug, Clone, PartialEq)]
pub struct Place {
    name: String,
    kind: LabelKind,
    x: f64,
    y: f64,
    min_zoom: f32,
    max_zoom: f32,
    importance: f32,
}

impl Place {
    /// The place `name` at `lon`, `lat` (degrees), shown at every zoom, of importance
    /// 0.
    pub fn new(name: impl Into<String>, kind: LabelKind, lon: f64, lat: f64) -> Place {
        let (x, y) = project(lon, lat);
        Self::at_mercator(name, kind, x, y)
    }

    /// The place `name` at `x`, `y` in Mercator.
    pub(crate) fn at_mercator(name: impl Into<String>, kind: LabelKind, x: f64, y: f64) -> Place {
        Place {
            name: name.into(),
            kind,
            x,
            y,
            min_zoom: f32::NEG_INFINITY,
            max_zoom: f32::INFINITY,
            importance: 0.,
        }
    }

    /// The place shown only from the view's zoom `min` to `max`.
    pub fn with_zooms(mut self, min: f32, max: f32) -> Place {
        self.min_zoom = min;
        self.max_zoom = max;
        self
    }

    /// The place with another importance: [`merge`] puts the places in order of it,
    /// the lowest first, which [`place`] writes first. It reads as the zoom from which
    /// the place is worth naming: a Natural Earth place's is the zoom it shows from
    /// (New York 0.7, Lyon 3.7, Hartford 5). A tile's comes from its rank in the tile:
    /// a city's as Natural Earth's (rank 1 is 1, rank 4 is 3.25, the smallest end near
    /// 6.5); another place's is its class (a state 4, a town 8, a village 11, a
    /// neighbourhood 13.5, an ocean 1, a sea 3, a lake 9) plus less than 0.5 for its
    /// rank. Not a number counts as 0.
    pub fn with_importance(mut self, importance: f32) -> Place {
        self.importance = if importance.is_nan() { 0. } else { importance };
        self
    }

    /// How important it is: the lowest first. See [`Place::with_importance`].
    pub fn importance(&self) -> f32 {
        self.importance
    }

    /// Its name.
    pub fn name(&self) -> &str {
        &self.name
    }

    /// What it is.
    pub fn kind(&self) -> LabelKind {
        self.kind
    }

    /// Where it is, in Mercator.
    pub fn mercator(&self) -> (f64, f64) {
        (self.x, self.y)
    }

    /// Where it is, longitude and latitude.
    pub fn lon_lat(&self) -> (f64, f64) {
        unproject(self.x, self.y)
    }

    /// Whether a view at `zoom` shows it.
    pub fn shows_at(&self, zoom: f64) -> bool {
        (self.min_zoom..=self.max_zoom).contains(&(zoom as f32))
    }
}

/// How close a place of a tile must be to a place of Natural Earth of the same name
/// for [`merge`] to take them as one: 1/2048 of the world's width, about 20 km at the
/// equator (14 at 45 degrees).
pub const SAME_PLACE: f64 = 1. / 2048.;

/// The places of a tile shown: the tile, and its places inside its own area (never in
/// the buffer around it, so two tiles never give the same place). A source that knows
/// its tiles' places gives them with each image it draws
/// ([`TileImage::places`](crate::render::TileImage::places)); cloning them is cheap.
#[derive(Debug, Clone, PartialEq)]
pub struct TilePlaces {
    id: TileId,
    places: Arc<[Place]>,
}

// A place's position is always a number (projected from degrees, or from a tile's
// units): equal to itself.
impl Eq for TilePlaces {}

impl TilePlaces {
    /// The places of the tile `id`: those inside its own area are kept.
    pub fn new(id: TileId, places: Vec<Place>) -> TilePlaces {
        let mut tile = TilePlaces {
            id,
            places: Arc::from([]),
        };
        let inside: Vec<Place> = places
            .into_iter()
            .filter(|place| tile.covers(place.x, place.y))
            .collect();
        tile.places = inside.into();
        tile
    }

    /// The places of the tile `id`, all inside its own area already (found so in
    /// its own units, which the Mercator bounds could round otherwise).
    #[cfg(feature = "openfreemap")]
    pub(crate) fn inside(id: TileId, places: Vec<Place>) -> TilePlaces {
        TilePlaces {
            id,
            places: places.into(),
        }
    }

    /// The tile.
    pub fn id(&self) -> TileId {
        self.id
    }

    /// Its places.
    pub fn places(&self) -> &[Place] {
        &self.places
    }

    /// Whether the tile's own area holds `x`, `y` in Mercator: its left and top edges
    /// in, its right and bottom edges out, so a point is in one tile only.
    pub fn covers(&self, x: f64, y: f64) -> bool {
        let [x0, y0, x1, y1] = self.id.mercator_bounds();
        (x0..x1).contains(&x) && (y0..y1).contains(&y)
    }
}

/// The places to name, the most important first (their
/// [`importance`](Place::importance), lowest first; in the order given when equal):
/// those of `tiles`, the tiles shown that give their places, then `fallback`'s
/// (Natural Earth's `natural_earth::places`) by one rule:
///
/// - where a tile of `tiles` covers a place, its places are used, not `fallback`'s;
/// - elsewhere `fallback`'s are, except one of the same name as a tile's place within
///   [`SAME_PLACE`] (the same town just across a tile's edge);
/// - countries come from `fallback` everywhere.
///
/// A stand-in gives no places ([`TileImage::places`](crate::render::TileImage::places)
/// is `None`): where only stand-ins show, Natural Earth names the map. Pass the tiles
/// of one zoom, the one shown. The result goes to [`place`].
///
/// ```
/// use map_rs::labels::{LabelKind, Place, TilePlaces, merge, place};
/// use map_rs::tiles::TileId;
/// use map_rs::view::Viewport;
///
/// // The tile of Lyon at zoom 9 gave its places; Natural Earth's Lyon is not needed.
/// let lyon = TileId::new(9, 262, 182).unwrap();
/// let tiles = [TilePlaces::new(
///     lyon,
///     vec![Place::new("Villeurbanne", LabelKind::Town, 4.88, 45.77).with_importance(8.)],
/// )];
/// let fallback = [
///     Place::new("Lyon", LabelKind::City, 4.83, 45.76).with_importance(4.),
///     Place::new("Grenoble", LabelKind::City, 5.72, 45.19).with_importance(5.),
/// ];
/// let names: Vec<&str> = merge(&tiles, &fallback).iter().map(|p| p.name()).collect();
/// assert_eq!(names, ["Grenoble", "Villeurbanne"]);
///
/// let mut view = Viewport::new(800., 600.);
/// view.fit([4., 45., 6., 46.], 12.);
/// let labels = place(&view, merge(&tiles, &fallback), |text, _| (text.len() as f32 * 7., 15.));
/// assert_eq!(labels.len(), 2);
/// ```
pub fn merge<'a>(tiles: &'a [TilePlaces], fallback: &'a [Place]) -> Vec<&'a Place> {
    let mut names: HashMap<&str, Vec<(f64, f64)>> = HashMap::new();
    let mut merged: Vec<&Place> = Vec::new();
    for place in tiles.iter().flat_map(|tile| tile.places.iter()) {
        names
            .entry(place.name.as_str())
            .or_default()
            .push((place.x, place.y));
        merged.push(place);
    }
    for place in fallback {
        let keep = place.kind == LabelKind::Country
            || (!tiles.iter().any(|tile| tile.covers(place.x, place.y))
                && !names.get(place.name.as_str()).is_some_and(|spots| {
                    spots.iter().any(|&(x, y)| {
                        (x - place.x).abs() <= SAME_PLACE && (y - place.y).abs() <= SAME_PLACE
                    })
                }));
        if keep {
            merged.push(place);
        }
    }
    merged.sort_by(|a, b| a.importance.total_cmp(&b.importance));
    merged
}

/// A name to write: its place, and where it goes in the view.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Label<'a> {
    place: &'a Place,
    point: (f32, f32),
    origin: (f32, f32),
    size: (f32, f32),
}

impl<'a> Label<'a> {
    /// The text to write.
    pub fn text(&self) -> &'a str {
        &self.place.name
    }

    /// What it names.
    pub fn kind(&self) -> LabelKind {
        self.place.kind
    }

    /// How it sits on its place: for [`Anchor::BesideDot`], the app draws a dot of
    /// [`DOT_RADIUS`] at [`Label::point`].
    pub fn anchor(&self) -> Anchor {
        self.place.kind.anchor()
    }

    /// The place it names.
    pub fn place(&self) -> &'a Place {
        self.place
    }

    /// The place on screen, in pixels of the view: a city's dot goes there.
    pub fn point(&self) -> (f32, f32) {
        self.point
    }

    /// The text's top left corner, in pixels of the view.
    pub fn text_origin(&self) -> (f32, f32) {
        self.origin
    }

    /// The text's width and height, as measured.
    pub fn text_size(&self) -> (f32, f32) {
        self.size
    }
}

/// The names of `places` the view writes, the most important first (`places`' own
/// order). A place is a candidate when the view's zoom shows it and the view holds it;
/// its name is left out when it would overlap one already written (each grown by
/// [`GAP`] on every side) or leave the view, and after [`MAX_LABELS`]. A city's box
/// holds its dot too.
///
/// `measure` gives a text's width and height in pixels, for its kind (the app's font
/// for it). It is asked only for the places that may be written: not for one under a
/// name already written. A place whose measure is negative, or not a finite number, is
/// left out.
///
/// ```
/// use map_rs::labels::{Anchor, LabelKind, Place, place};
/// use map_rs::view::Viewport;
///
/// let places = [
///     Place::new("Paris", LabelKind::Capital, 2.35, 48.85),
///     Place::new("Versailles", LabelKind::City, 2.13, 48.8),
/// ];
/// let mut view = Viewport::new(800., 600.);
/// view.fit([2., 48.7, 2.6, 49.], 12.);
/// let labels = place(&view, &places, |text, _| (text.len() as f32 * 7., 15.));
/// assert_eq!(labels[0].text(), "Paris");
/// assert_eq!(labels[0].anchor(), Anchor::BesideDot);
/// ```
pub fn place<'a>(
    view: &Viewport,
    places: impl IntoIterator<Item = &'a Place>,
    mut measure: impl FnMut(&str, LabelKind) -> (f32, f32),
) -> Vec<Label<'a>> {
    let (width, height) = view.size();
    let (width, height) = (width as f32, height as f32);
    let [x0, y0, x1, y1] = view.mercator_area();
    let mut labels: Vec<Label<'a>> = Vec::new();
    let mut taken: Vec<[f32; 4]> = Vec::new();
    for place in places {
        if labels.len() >= MAX_LABELS {
            break;
        }
        if !place.shows_at(view.zoom())
            || !(x0..=x1).contains(&place.x)
            || !(y0..=y1).contains(&place.y)
        {
            continue;
        }
        let (sx, sy) = view.screen_point(place.x, place.y);
        let (sx, sy) = (sx as f32, sy as f32);
        // Under a name already written: its own box, which holds its place, would
        // overlap it. Text is not measured for nothing.
        let under =
            |other: &[f32; 4]| other[0] < sx && sx < other[2] && other[1] < sy && sy < other[3];
        if taken.iter().any(under) {
            continue;
        }
        let (text_width, text_height) = measure(&place.name, place.kind);
        if !(text_width.is_finite() && text_height.is_finite())
            || text_width < 0.
            || text_height < 0.
        {
            continue;
        }
        let dot = place.kind.anchor() == Anchor::BesideDot;
        let origin = if dot {
            (sx + DOT_RADIUS * 2., sy - text_height / 2.)
        } else {
            (sx - text_width / 2., sy - text_height / 2.)
        };
        let room = if dot {
            [
                sx - DOT_RADIUS,
                origin.1.min(sy - DOT_RADIUS),
                origin.0 + text_width,
                (origin.1 + text_height).max(sy + DOT_RADIUS),
            ]
        } else {
            [
                origin.0,
                origin.1,
                origin.0 + text_width,
                origin.1 + text_height,
            ]
        };
        if room[0] < 0. || room[1] < 0. || room[2] > width || room[3] > height {
            continue;
        }
        let padded = [room[0] - GAP, room[1] - GAP, room[2] + GAP, room[3] + GAP];
        let overlaps = |other: &[f32; 4]| {
            padded[0] < other[2]
                && other[0] < padded[2]
                && padded[1] < other[3]
                && other[1] < padded[3]
        };
        if taken.iter().any(overlaps) {
            continue;
        }
        taken.push(padded);
        labels.push(Label {
            place,
            point: (sx, sy),
            origin,
            size: (text_width, text_height),
        });
    }
    labels
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Every letter 7 pixels wide, every line 15 tall.
    fn measure(text: &str, _: LabelKind) -> (f32, f32) {
        (text.chars().count() as f32 * 7., 15.)
    }

    #[test]
    fn a_name_overlapping_a_more_important_one_is_left_out() {
        let places = [
            Place::new("Paris", LabelKind::Capital, 2.35, 48.85),
            // A hair away: overlaps Paris.
            Place::new("Montreuil", LabelKind::City, 2.44, 48.86),
            Place::new("Lyon", LabelKind::City, 4.83, 45.76),
        ];
        let mut view = Viewport::new(800., 600.);
        view.fit([-5., 42., 8., 51.], 6.);
        let labels = place(&view, &places, measure);
        let names: Vec<&str> = labels.iter().map(Label::text).collect();
        assert_eq!(names, ["Paris", "Lyon"]);
        // Paris' text to the right of its dot, centered on its height.
        let paris = labels[0];
        let (x, y) = paris.point();
        assert_eq!(paris.text_origin(), (x + DOT_RADIUS * 2., y - 7.5));
        assert_eq!(paris.text_size(), (35., 15.));
        // Zoomed in, Paris and Montreuil both fit; Lyon is out of view.
        view.fit([2.2, 48.75, 2.6, 48.95], 12.);
        let names: Vec<&str> = place(&view, &places, measure)
            .iter()
            .map(Label::text)
            .collect();
        assert_eq!(names, ["Paris", "Montreuil"]);
    }

    #[test]
    fn a_country_s_name_is_centered_and_names_stay_in_the_view() {
        let places = [
            Place::new("France", LabelKind::Country, 2.35, 46.5),
            // At the view's edge: its name would leave it.
            Place::new("Brest", LabelKind::City, -4.49, 48.39),
        ];
        let mut view = Viewport::new(800., 600.);
        view.fit([-5., 42., 8., 51.], 6.);
        // Brest a pixel from the view's left edge: its dot would cross it.
        let (x, y) = project(-4.49, 48.39);
        let (sx, _) = view.screen_point(x, y);
        view.pan(1. - sx, 0.);
        assert!((view.screen_point(x, y).0 - 1.).abs() < 1e-6);
        let labels = place(&view, &places, measure);
        assert_eq!(labels.len(), 1);
        let france = labels[0];
        assert_eq!(france.anchor(), Anchor::Center);
        let (x, y) = france.point();
        assert_eq!(france.text_origin(), (x - 21., y - 7.5));
    }

    #[test]
    fn a_name_under_another_is_not_measured_and_bad_measures_are_left_out() {
        let places = [
            Place::new("Paris", LabelKind::Capital, 2.35, 48.85),
            Place::new("Montreuil", LabelKind::City, 2.44, 48.86),
            Place::new("Lyon", LabelKind::City, 4.83, 45.76),
        ];
        let mut view = Viewport::new(800., 600.);
        view.fit([-5., 42., 8., 51.], 6.);
        let mut measured = Vec::new();
        let labels = place(&view, &places, |text, kind| {
            measured.push(text.to_owned());
            measure(text, kind)
        });
        assert_eq!(labels.len(), 2);
        assert_eq!(measured, ["Paris", "Lyon"]);
        // A measure that is not a number, or negative: left out.
        let labels = place(&view, &places, |text, _| match text {
            "Paris" => (f32::NAN, 15.),
            "Montreuil" => (-1., 15.),
            _ => (28., 15.),
        });
        let names: Vec<&str> = labels.iter().map(Label::text).collect();
        assert_eq!(names, ["Lyon"]);
        // A text shorter than its dot: the box holds the dot.
        let labels = place(&view, &places[2..], |_, _| (10., 1.));
        let (_, y) = labels[0].point();
        assert_eq!(labels[0].text_origin().1, y - 0.5);
    }

    fn names<'a>(places: impl IntoIterator<Item = &'a Place>) -> Vec<&'a str> {
        places.into_iter().map(Place::name).collect()
    }

    /// The tile at `zoom` holding `lon`, `lat`.
    fn tile_at(zoom: u8, lon: f64, lat: f64) -> TileId {
        let (x, y) = project(lon, lat);
        let count = f64::from(1u32 << zoom);
        TileId::new(zoom, (x * count) as u32, (y * count) as u32).unwrap()
    }

    #[test]
    fn a_tile_keeps_only_the_places_of_its_own_area() {
        let id = tile_at(9, 4.83, 45.76);
        let [x0, y0, x1, y1] = id.mercator_bounds();
        let at = |name: &str, x, y| Place::at_mercator(name, LabelKind::Town, x, y);
        let tile = TilePlaces::new(
            id,
            vec![
                at("Inside", (x0 + x1) / 2., (y0 + y1) / 2.),
                at("Top left corner", x0, y0),
                at("Right edge", x1, (y0 + y1) / 2.),
                at("Bottom edge", (x0 + x1) / 2., y1),
                at("Left", x0 - 1e-9, y0),
            ],
        );
        assert_eq!(tile.id(), id);
        assert_eq!(names(tile.places()), ["Inside", "Top left corner"]);
    }

    #[test]
    fn where_a_street_tile_shows_its_places_are_used() {
        let lyon = tile_at(9, 4.83, 45.76);
        let tiles = [TilePlaces::new(
            lyon,
            vec![
                Place::new("Lyon", LabelKind::City, 4.835, 45.758).with_importance(5.01),
                Place::new("Villeurbanne", LabelKind::Town, 4.88, 45.77).with_importance(8.),
            ],
        )];
        let [x0, _, x1, _] = lyon.mercator_bounds();
        let (_, y) = project(4.83, 45.76);
        let fallback = [
            // Under the tile: the tile's places name it.
            Place::new("Lyon", LabelKind::City, 4.83, 45.76).with_importance(4.),
            Place::new("Vaulx", LabelKind::City, 4.92, 45.78).with_importance(6.),
            // Countries stay, under the tile too.
            Place::new("France", LabelKind::Country, 4.84, 45.76).with_importance(2.),
            // Elsewhere, Natural Earth's places stay.
            Place::new("Grenoble", LabelKind::City, 5.72, 45.19).with_importance(5.),
            // Just across the tile's edge, a place it names: the same town.
            Place::at_mercator("Villeurbanne", LabelKind::City, x1 + SAME_PLACE / 2., y)
                .with_importance(7.),
            // Across the edge but far from the tile's place of that name.
            Place::at_mercator("Lyon", LabelKind::City, x0 - SAME_PLACE / 2., y)
                .with_importance(7.5),
        ];
        let merged = merge(&tiles, &fallback);
        assert_eq!(
            names(merged.iter().copied()),
            ["France", "Grenoble", "Lyon", "Lyon", "Villeurbanne"]
        );
        // The Lyon kept first is the tile's.
        assert_eq!(merged[2].importance(), 5.01);
        assert_eq!(merged[3].importance(), 7.5);
    }

    #[test]
    fn where_only_stand_ins_show_natural_earth_names_the_map() {
        let fallback = [
            Place::new("Lyon", LabelKind::City, 4.83, 45.76).with_importance(4.),
            Place::new("Paris", LabelKind::Capital, 2.35, 48.85).with_importance(3.),
            Place::new("Grenoble", LabelKind::City, 5.72, 45.19).with_importance(4.),
        ];
        // Stand-ins give no places: no tile is passed for them.
        assert_eq!(names(merge(&[], &fallback)), ["Paris", "Lyon", "Grenoble"]);
        // A street tile with no places still covers its area.
        let empty = [TilePlaces::new(tile_at(9, 4.83, 45.76), Vec::new())];
        assert_eq!(names(merge(&empty, &fallback)), ["Paris", "Grenoble"]);
        // An importance that is not a number reads as 0.
        assert_eq!(
            Place::new("x", LabelKind::Town, 0., 0.)
                .with_importance(f32::NAN)
                .importance(),
            0.
        );
    }

    #[test]
    fn placed_names_never_overlap_and_the_most_important_stay() {
        // A crowded tile: a hundred places packed around a city.
        let lyon = tile_at(12, 4.835, 45.758);
        let mut places: Vec<Place> = (0..100)
            .map(|i| {
                let (dx, dy) = (f64::from(i % 10) * 0.002, f64::from(i / 10) * 0.0015);
                Place::new(
                    format!("Place {i}"),
                    LabelKind::Suburb,
                    4.822 + dx,
                    45.751 + dy,
                )
                .with_importance(13. + i as f32 / 100.)
            })
            .collect();
        places.push(Place::new("Lyon", LabelKind::City, 4.835, 45.758).with_importance(5.));
        let tiles = [TilePlaces::new(lyon, places)];
        let merged = merge(&tiles, &[]);
        assert_eq!(merged[0].name(), "Lyon");
        let mut view = Viewport::new(800., 600.);
        view.fit([4.81, 45.74, 4.86, 45.77], 14.);
        let labels = place(&view, merged, measure);
        assert_eq!(labels[0].text(), "Lyon");
        assert!(labels.len() > 3 && labels.len() < 100, "{}", labels.len());
        let boxes: Vec<[f32; 4]> = labels
            .iter()
            .map(|label| {
                let ((x, y), (w, h)) = (label.text_origin(), label.text_size());
                [x, y, x + w, y + h]
            })
            .collect();
        for (i, a) in boxes.iter().enumerate() {
            for b in &boxes[i + 1..] {
                let apart = a[2] + GAP <= b[0]
                    || b[2] + GAP <= a[0]
                    || a[3] + GAP <= b[1]
                    || b[3] + GAP <= a[1];
                assert!(apart, "{a:?} {b:?}");
            }
        }
    }

    #[test]
    fn names_show_at_their_zooms_only_and_at_most_max_labels() {
        let city = Place::new("Lyon", LabelKind::City, 4.83, 45.76).with_zooms(5., 99.);
        assert!(!city.shows_at(4.9));
        assert!(city.shows_at(5.));
        assert!(city.shows_at(30.));
        // Past the views' default deepest zoom too.
        let deep = Place::new("x", LabelKind::City, 0., 0.).with_zooms(18., 20.);
        assert!(deep.shows_at(19.) && !deep.shows_at(17.));
        let shallow = Place::new("x", LabelKind::City, 0., 0.).with_zooms(0., 17.);
        assert!(!shallow.shows_at(20.));
        let (lon, lat) = city.lon_lat();
        assert!((lon - 4.83).abs() < 1e-9 && (lat - 45.76).abs() < 1e-9);

        // A grid of tiny names over the world: no more than MAX_LABELS.
        let places: Vec<Place> = (0..40)
            .flat_map(|i| {
                (0..40).map(move |j| {
                    let (lon, lat) = (-170. + f64::from(i) * 8.5, -70. + f64::from(j) * 3.5);
                    Place::new("x", LabelKind::Country, lon, lat)
                })
            })
            .collect();
        let view = Viewport::new(4000., 4000.);
        let labels = place(&view, &places, |_, _| (1., 1.));
        assert_eq!(labels.len(), MAX_LABELS);
    }
}
