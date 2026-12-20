//! Place names as data: which names a view writes and where.
//!
//! Text never becomes pixels in a tile: fonts and colours are the app's. The app
//! gives the view and a measure of a text (its width and height in pixels, for a kind
//! of name), and [`place`] answers the names to write, the most important first, none
//! overlapping another, all inside the view, each with its position. The app writes
//! them over the tiles, a city's dot too (a circle of [`DOT_RADIUS`]).

use crate::view::{Viewport, project, unproject};

/// Pixels each name keeps clear around it: the box of every name written is grown by
/// this on each side, and two grown boxes never overlap, so two names stay at least
/// twice this apart.
pub const GAP: f32 = 6.;

/// The most names a view writes.
pub const MAX_LABELS: usize = 150;

/// The radius of a city's dot, in pixels; its name starts a diameter to its right.
pub const DOT_RADIUS: f32 = 2.5;

/// What a place name names.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
#[non_exhaustive]
pub enum LabelKind {
    /// A country.
    Country,
    /// A country's capital.
    Capital,
    /// A city or a town.
    City,
}

impl LabelKind {
    /// How its name sits on its place: a country's centered, a city's beside its dot.
    pub fn anchor(self) -> Anchor {
        match self {
            LabelKind::Country => Anchor::Center,
            LabelKind::Capital | LabelKind::City => Anchor::BesideDot,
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

/// A place with a name: where it is, what it is and the zooms of the view it shows at.
#[derive(Debug, Clone, PartialEq)]
pub struct Place {
    name: String,
    kind: LabelKind,
    x: f64,
    y: f64,
    min_zoom: f32,
    max_zoom: f32,
}

impl Place {
    /// The place `name` at `lon`, `lat` (degrees), shown at every zoom.
    pub fn new(name: impl Into<String>, kind: LabelKind, lon: f64, lat: f64) -> Place {
        let (x, y) = project(lon, lat);
        Place {
            name: name.into(),
            kind,
            x,
            y,
            min_zoom: f32::NEG_INFINITY,
            max_zoom: f32::INFINITY,
        }
    }

    /// The place shown only from the view's zoom `min` to `max`.
    pub fn with_zooms(mut self, min: f32, max: f32) -> Place {
        self.min_zoom = min;
        self.max_zoom = max;
        self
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
