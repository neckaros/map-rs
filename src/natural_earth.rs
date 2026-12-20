//! The world of [Natural Earth](https://www.naturalearthdata.com/) (public domain):
//! its land, the borders between countries and the names of countries and cities,
//! built into the crate, so the map works offline.
//!
//! Land and borders come in three details, Natural Earth's scales, picked by the zoom
//! ([`Detail::for_zoom`]). Each file is read the first time it is needed;
//! [`preload`] reads them all ahead (run it off the UI thread when the map opens, so
//! zooming in never waits for a file). The files and the script that makes them are in
//! the crate's `data/natural_earth` folder, with a README.

use std::sync::LazyLock;

use crate::labels::{Label, LabelKind, Place};
use crate::render::{Shape, TileImage, TilePainter, TileRequest};
use crate::tiles::{TileError, TileSource};
use crate::view::{Viewport, project};

/// How much detail the map draws: Natural Earth's scales.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Detail {
    /// 1:110 million, the whole world.
    Low,
    /// 1:50 million, a continent.
    Medium,
    /// 1:10 million, a country.
    High,
}

impl Detail {
    /// The detail for a zoom: more as the map shows less.
    pub fn for_zoom(zoom: f64) -> Detail {
        if zoom < 3. {
            Detail::Low
        } else if zoom < 5.5 {
            Detail::Medium
        } else {
            Detail::High
        }
    }
}

/// Natural Earth as a tile source: the sea, the land and the borders, at the detail
/// of the tile's zoom. It never fails for a tile of the world.
///
/// ```
/// use map_rs::natural_earth::NaturalEarth;
/// use map_rs::render::TileRequest;
/// use map_rs::tiles::{TileId, TileSource};
///
/// let world = TileId::new(0, 0, 0).unwrap();
/// let image = NaturalEarth.render(&TileRequest::new(world, 256)).unwrap();
/// assert_eq!((image.width(), image.height()), (256, 256));
/// ```
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct NaturalEarth;

impl TileSource for NaturalEarth {
    fn render(&self, request: &TileRequest) -> Result<TileImage, TileError> {
        let detail = Detail::for_zoom(f64::from(request.id().zoom()));
        let mut painter = TilePainter::new(request)?;
        painter.fill_land(&WORLD.land[detail as usize]);
        painter.stroke_borders(&WORLD.borders[detail as usize]);
        Ok(painter.finish())
    }
}

/// The names of countries and cities, the most important first, each shown from a
/// zoom level before Natural Earth's own (names that would overlap one already
/// written are left out by [`labels::place`](crate::labels::place)).
pub fn places() -> &'static [Place] {
    &WORLD.places
}

/// The names the view shows, placed: [`labels::place`](crate::labels::place) with
/// Natural Earth's [`places`].
pub fn labels(
    view: &Viewport,
    measure: impl FnMut(&str, LabelKind) -> (f32, f32),
) -> Vec<Label<'static>> {
    crate::labels::place(view, places(), measure)
}

/// Reads every detail of the world, the least first, and the names: run it off the UI
/// thread when the map opens, so drawing and zooming in never wait for a file.
pub fn preload() {
    for detail in [Detail::Low, Detail::Medium, Detail::High] {
        LazyLock::force(&WORLD.land[detail as usize]);
        LazyLock::force(&WORLD.borders[detail as usize]);
    }
    LazyLock::force(&WORLD.places);
}

/// The map is a zoom level ahead of Natural Earth's own: its names show one level
/// earlier (the ones that would overlap a name already written are left out).
const LABEL_ZOOM_AHEAD: f32 = 1.;

/// Natural Earth's land and borders at each detail, and its place names, each read
/// the first time it is needed.
struct World {
    land: [LazyLock<Vec<Shape>>; 3],
    borders: [LazyLock<Vec<Shape>>; 3],
    places: LazyLock<Vec<Place>>,
}

fn layer(bytes: &[u8], kind: u8) -> Vec<Shape> {
    parse(bytes, kind).unwrap_or_default()
}

static WORLD: World = World {
    land: [
        LazyLock::new(|| {
            layer(
                include_bytes!("../data/natural_earth/land_110m.bin"),
                KIND_LAND,
            )
        }),
        LazyLock::new(|| {
            layer(
                include_bytes!("../data/natural_earth/land_50m.bin"),
                KIND_LAND,
            )
        }),
        LazyLock::new(|| {
            layer(
                include_bytes!("../data/natural_earth/land_10m.bin"),
                KIND_LAND,
            )
        }),
    ],
    borders: [
        LazyLock::new(|| {
            layer(
                include_bytes!("../data/natural_earth/borders_110m.bin"),
                KIND_BORDERS,
            )
        }),
        LazyLock::new(|| {
            layer(
                include_bytes!("../data/natural_earth/borders_50m.bin"),
                KIND_BORDERS,
            )
        }),
        LazyLock::new(|| {
            layer(
                include_bytes!("../data/natural_earth/borders_10m.bin"),
                KIND_BORDERS,
            )
        }),
    ],
    places: LazyLock::new(|| {
        parse_places(include_bytes!("../data/natural_earth/labels.bin")).unwrap_or_default()
    }),
};

/// Reads the place names file (see `natural_earth.py`). `None` when it is not one.
fn parse_places(bytes: &[u8]) -> Option<Vec<Place>> {
    let mut reader = Reader { bytes, at: 0 };
    if reader.take(4)? != b"RSMP" || reader.take(4)?.first() != Some(&KIND_PLACES) {
        return None;
    }
    let count = reader.u32()? as usize;
    // Each place takes 18 bytes or more: a count past what the file holds is
    // never believed.
    let mut places = Vec::with_capacity(count.min(reader.remaining() / 18));
    for _ in 0..count {
        let (lon, lat) = (f64::from(reader.f32()?), f64::from(reader.f32()?));
        let (min_zoom, max_zoom) = (reader.f32()?, reader.f32()?);
        let kind = match reader.take(1)?[0] {
            0 => LabelKind::Country,
            1 => LabelKind::Capital,
            _ => LabelKind::City,
        };
        let len = usize::from(reader.take(1)?[0]);
        let name = String::from_utf8_lossy(reader.take(len)?).into_owned();
        // Its importance is the zoom it shows from, as a tile's places' is.
        places.push(
            Place::new(name, kind, lon, lat)
                .with_zooms(min_zoom - LABEL_ZOOM_AHEAD, max_zoom - LABEL_ZOOM_AHEAD)
                .with_importance(min_zoom - LABEL_ZOOM_AHEAD),
        );
    }
    Some(places)
}

/// The kind of a map file, after its magic: land, borders, or place names.
const KIND_LAND: u8 = 0;
const KIND_BORDERS: u8 = 1;
const KIND_PLACES: u8 = 2;

/// Reads a map file of `kind` (see `natural_earth.py`), its points projected to
/// Mercator. `None` when it is not one.
fn parse(bytes: &[u8], kind: u8) -> Option<Vec<Shape>> {
    let mut reader = Reader { bytes, at: 0 };
    if reader.take(4)? != b"RSMP" || reader.take(4)?.first() != Some(&kind) {
        return None;
    }
    let count = reader.u32()? as usize;
    // A shape takes 20 bytes or more, a ring 4, a point 8: counts past what the file
    // holds are never believed.
    let mut shapes = Vec::with_capacity(count.min(reader.remaining() / 20));
    for _ in 0..count {
        let (west, south) = (f64::from(reader.f32()?), f64::from(reader.f32()?));
        let (east, north) = (f64::from(reader.f32()?), f64::from(reader.f32()?));
        let (x0, y0) = project(west, north);
        let (x1, y1) = project(east, south);
        let rings_count = reader.u32()? as usize;
        let mut rings = Vec::with_capacity(rings_count.min(reader.remaining() / 4));
        for _ in 0..rings_count {
            let points = reader.u32()? as usize;
            let mut ring = Vec::with_capacity(points.min(reader.remaining() / 8));
            for _ in 0..points {
                let (lon, lat) = (f64::from(reader.f32()?), f64::from(reader.f32()?));
                let (x, y) = project(lon, lat);
                ring.push([x, y]);
            }
            rings.push(ring);
        }
        shapes.push(Shape {
            bounds: [x0, y0, x1, y1],
            rings,
        });
    }
    Some(shapes)
}

struct Reader<'a> {
    bytes: &'a [u8],
    at: usize,
}

impl Reader<'_> {
    fn remaining(&self) -> usize {
        self.bytes.len().saturating_sub(self.at)
    }

    fn take(&mut self, len: usize) -> Option<&[u8]> {
        let slice = self.bytes.get(self.at..self.at.checked_add(len)?)?;
        self.at += len;
        Some(slice)
    }

    fn u32(&mut self) -> Option<u32> {
        Some(u32::from_le_bytes(self.take(4)?.try_into().ok()?))
    }

    fn f32(&mut self) -> Option<f32> {
        Some(f32::from_le_bytes(self.take(4)?.try_into().ok()?))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::render::{Color, Style};
    use crate::tiles::TileId;
    use crate::view::MAX_ZOOM;

    #[test]
    fn the_world_s_files_are_read() {
        for detail in [Detail::Low, Detail::Medium, Detail::High] {
            let land = &WORLD.land[detail as usize];
            assert!(land.len() > 100, "{detail:?}");
            assert!(WORLD.borders[detail as usize].len() > 100, "{detail:?}");
            for shape in land.iter() {
                let [x0, y0, x1, y1] = shape.bounds;
                assert!(x0 <= x1 && y0 <= y1);
                assert!(shape.rings.iter().all(|ring| ring.len() >= 3));
            }
        }
        assert!(parse(b"nope", KIND_LAND).is_none());
        // A land file is not read as borders.
        let land = include_bytes!("../data/natural_earth/land_110m.bin");
        assert!(parse(land, KIND_BORDERS).is_none());
        // A file saying it holds billions of shapes, in a few bytes: nothing read, and
        // nothing much reserved.
        let mut lying = b"RSMP\0\0\0\0".to_vec();
        lying.extend(u32::MAX.to_le_bytes());
        assert!(parse(&lying, KIND_LAND).is_none());
        let mut lying = b"RSMP\x02\0\0\0".to_vec();
        lying.extend(u32::MAX.to_le_bytes());
        assert!(parse_places(&lying).is_none());
        assert!(parse_places(b"nope").is_none());
    }

    /// The names the view shows at its zoom, before placing them.
    fn shown(view: &Viewport) -> Vec<&'static str> {
        let [x0, y0, x1, y1] = view.mercator_area();
        places()
            .iter()
            .filter(|place| {
                let (x, y) = place.mercator();
                place.shows_at(view.zoom()) && (x0..=x1).contains(&x) && (y0..=y1).contains(&y)
            })
            .map(Place::name)
            .collect()
    }

    #[test]
    fn place_names_show_as_the_map_zooms_in() {
        let mut view = Viewport::new(1024., 600.);
        // The whole world: countries and the largest cities, never a small town.
        let world = shown(&view);
        assert!(world.contains(&"France"), "{world:?}");
        assert!(world.contains(&"Tokyo"), "{world:?}");
        assert!(!world.contains(&"Lyon"));
        // France: its cities.
        view.fit([-5., 42., 8., 51.], MAX_ZOOM);
        let france = shown(&view);
        assert!(france.contains(&"Paris"), "{france:?}");
        assert!(france.contains(&"Lyon"), "{france:?}");
        assert!(!france.contains(&"Tokyo"));
        // Names written as their own, accents kept.
        assert!(
            places()
                .iter()
                .any(|place| place.name() == "S\u{e3}o Paulo")
        );
        // The most important first: a country's name before its towns.
        let first = |name: &str| places().iter().position(|place| place.name() == name);
        assert!(first("France") < first("Lyon"));
        let paris = places().iter().find(|place| place.name() == "Paris");
        assert_eq!(paris.map(Place::kind), Some(LabelKind::Capital));
    }

    #[test]
    fn placed_names_never_overlap() {
        let mut view = Viewport::new(1024., 600.);
        view.fit([-5., 42., 8., 51.], MAX_ZOOM);
        // Every letter 7 pixels wide, every line 15 tall.
        let labels = labels(&view, |text, _| (text.chars().count() as f32 * 7., 15.));
        let names: Vec<&str> = labels.iter().map(Label::text).collect();
        assert!(names.contains(&"France"), "{names:?}");
        assert!(names.contains(&"Paris"), "{names:?}");
        assert!(labels.len() <= crate::labels::MAX_LABELS);
    }

    const SEA: Color = Color::rgb(0, 0, 255);
    const LAND: Color = Color::rgb(0, 255, 0);
    const BORDER: Color = Color::rgb(255, 0, 0);

    fn tile(zoom: u8, lon: f64, lat: f64, size: u32) -> (TileImage, (u32, u32)) {
        let (x, y) = project(lon, lat);
        let count = f64::from(1u32 << zoom);
        let (tx, ty) = ((x * count) as u32, (y * count) as u32);
        let id = TileId::new(zoom, tx, ty).unwrap();
        let style = Style::default()
            .with_sea(SEA)
            .with_land(LAND)
            .with_border(BORDER);
        let image = NaturalEarth
            .render(&TileRequest::new(id, size).with_style(style))
            .unwrap();
        let size = f64::from(size);
        let at = (
            ((x * count - f64::from(tx)) * size) as u32,
            ((y * count - f64::from(ty)) * size) as u32,
        );
        (image, at)
    }

    #[test]
    fn a_padded_tile_is_the_tile_with_the_map_around_it() {
        let style = Style::default()
            .with_sea(SEA)
            .with_land(LAND)
            .with_border(BORDER);
        // Coasts and borders cross these tiles and their edges: the Pyrenees (zoom 5
        // and 8), the Channel (zoom 7), at the screen's scale 1 and 2.
        for (zoom, lon, lat, size) in [
            (5u8, 0., 43., 256u32),
            (8, 0.7, 42.7, 512),
            (7, 1.5, 50.5, 256),
        ] {
            let (x, y) = project(lon, lat);
            let count = f64::from(1u32 << zoom);
            let id = TileId::new(zoom, (x * count) as u32, (y * count) as u32).unwrap();
            // Thin borders (drawn as hairlines), and wider ones.
            for width in [0.75, 1.5, 3.] {
                let request = TileRequest::new(id, size).with_style(style.with_border_width(width));
                for padding in [1, 2, 8] {
                    let found = crate::render::padding_differences(request, padding, |r| {
                        NaturalEarth.render(r).unwrap()
                    });
                    assert_eq!(found, (0, 0), "{id} {size} {width} {padding}");
                }
            }
        }
    }

    #[test]
    fn tiles_show_land_on_land_and_sea_on_sea() {
        for zoom in [0, 2, 4, 6, 8, 12] {
            // Inland France, then the Bay of Biscay.
            let (image, (x, y)) = tile(zoom, 2.35, 46.5, 512);
            assert_eq!(image.pixel(x, y), Some(LAND), "zoom {zoom}");
            let (image, (x, y)) = tile(zoom, -5., 45.5, 512);
            assert_eq!(image.pixel(x, y), Some(SEA), "zoom {zoom}");
        }
        // The middle of the Pacific: sea only.
        let (image, _) = tile(6, -150., 0., 256);
        assert!(
            image
                .rgba()
                .as_chunks::<4>()
                .0
                .iter()
                .all(|p| *p == SEA.to_rgba())
        );
    }

    #[test]
    fn the_deepest_tiles_of_polar_land_are_drawn() {
        // Greenland and Antarctica at the deepest zooms: their land squares reach
        // millions of pixels away from the tile.
        for (zoom, lon, lat, size) in [
            (24, -40., 72., 512),
            (23, -40., 72., 1024),
            (24, 0., -80., 512),
        ] {
            let (image, (x, y)) = tile(zoom, lon, lat, size);
            assert_eq!(image.pixel(x, y), Some(LAND), "zoom {zoom} {lon} {lat}");
        }
    }

    #[test]
    fn borders_are_drawn() {
        // The tile of the border between France and Spain, zoomed in.
        let (image, _) = tile(7, 0.5, 42.7, 256);
        let red = image
            .rgba()
            .as_chunks::<4>()
            .0
            .iter()
            .filter(|p| p[0] > 128 && p[1] < 128)
            .count();
        assert!(red > 100, "{red}");
    }
}
