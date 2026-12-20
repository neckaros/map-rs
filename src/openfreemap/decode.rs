//! Reading a Mapbox Vector Tile of the OpenMapTiles schema into the shapes drawn, in
//! Mercator, in `f64`, and the places named.

use super::mvt::{self, Feature, GeomType, Layer, Value};
use crate::labels::{LabelKind, Place};
use crate::render::{RoadClass, Shape};
use crate::tiles::TileId;

/// The most places kept of a tile: the busiest hold a few hundred. Past it, the
/// others are left out.
const MAX_PLACES: usize = 4096;

/// The longest name kept, in bytes: a longer one is left out (one long text shared
/// by every feature of a hostile tile would otherwise be copied for each).
const MAX_NAME: usize = 200;

/// A place of a tile: where it is in the tile's units (inside its own area), and the
/// place.
pub(crate) struct TilePlace {
    pub at: (i64, i64),
    pub extent: u32,
    pub place: Place,
}

/// The shapes of a tile, sorted by how they are drawn.
#[derive(Default)]
pub(crate) struct Layers {
    /// Seas, lakes and riverbanks: polygons.
    pub water: Vec<Shape>,
    /// Parks, gardens, lawns, sports grounds, cemeteries: polygons.
    pub parks: Vec<Shape>,
    /// Woods, wetlands and natural grass (meadows, heath, scrub): polygons.
    pub wild: Vec<Shape>,
    /// Buildings: polygons.
    pub buildings: Vec<Shape>,
    /// Rivers and canals: lines.
    pub rivers: Vec<Shape>,
    /// Streams, ditches and drains: lines.
    pub streams: Vec<Shape>,
    /// Roads and railways on the ground or on bridges, by [`RoadClass`]: lines.
    pub roads: [Vec<Shape>; RoadClass::ALL.len()],
    /// Roads and railways in tunnels, by [`RoadClass`]: lines.
    pub tunnels: [Vec<Shape>; RoadClass::ALL.len()],
    /// Borders between countries on land: lines.
    pub countries: Vec<Shape>,
    /// Borders between regions (states, provinces) on land: lines.
    pub regions: Vec<Shape>,
    /// The tile they are of.
    pub data: Option<TileId>,
    /// The places named, inside the tile's own area: settlements, parts of cities,
    /// regions, waters.
    pub places: Vec<TilePlace>,
}

impl Layers {
    /// Whether it holds nothing to draw.
    #[cfg(test)]
    pub fn is_empty(&self) -> bool {
        self.water.is_empty()
            && self.parks.is_empty()
            && self.wild.is_empty()
            && self.buildings.is_empty()
            && self.rivers.is_empty()
            && self.streams.is_empty()
            && self.roads.iter().all(Vec::is_empty)
            && self.tunnels.iter().all(Vec::is_empty)
            && self.countries.is_empty()
            && self.regions.is_empty()
            && self.places.is_empty()
    }

    /// The places inside the own area of the tile `id`: the data's tile, or one inside
    /// it (overzoomed). Found in the tile's units, so each place is in one tile only.
    pub fn places_in(&self, id: TileId) -> Vec<Place> {
        let Some(data) = self.data else {
            return Vec::new();
        };
        let Some(dz) = id.zoom().checked_sub(data.zoom()) else {
            return Vec::new();
        };
        if id.ancestor(data.zoom()) != Some(data) {
            return Vec::new();
        }
        let scale = 1i64 << dz;
        let column = i64::from(id.x()) - i64::from(data.x()) * scale;
        let row = i64::from(id.y()) - i64::from(data.y()) * scale;
        self.places
            .iter()
            .filter(|place| {
                let extent = i64::from(place.extent);
                place.at.0 * scale / extent == column && place.at.1 * scale / extent == row
            })
            .map(|place| place.place.clone())
            .collect()
    }
}

/// Where a feature of a layer goes.
enum Kind {
    Water,
    Park,
    Wild,
    Building,
    River,
    Stream,
    Road(RoadClass, bool),
    Country,
    Region,
}

/// Reads the vector tile `bytes`, the tile `id`, its places named in `language`
/// (`name:<language>`) where they have such a name, else in their own (`name`). An
/// error when they are not one, or hold more than [`mvt::MAX_FEATURES`] features,
/// [`mvt::MAX_TABLE`] keys and values or [`mvt::MAX_VERTICES`] points.
pub(crate) fn decode(bytes: &[u8], id: TileId, language: Option<&str>) -> Result<Layers, String> {
    let mut layers = Layers {
        data: Some(id),
        ..Layers::default()
    };
    let count = f64::from(1u32 << id.zoom());
    let mut vertices = 0;
    let language = language.map(|language| format!("name:{language}"));
    for layer in mvt::layers(bytes) {
        let layer = layer?;
        let named: Option<NameClassifier> = match layer.name {
            "place" => Some(place),
            "water_name" => Some(water_name),
            _ => None,
        };
        if let Some(classify) = named {
            read_places(
                &layer,
                id,
                classify,
                language.as_deref(),
                &mut layers.places,
            )?;
            continue;
        }
        let classify: fn(&Props) -> Result<Option<Kind>, mvt::Error> = match layer.name {
            "water" => water,
            "landcover" => landcover,
            "landuse" => landuse,
            "building" => |_| Ok(Some(Kind::Building)),
            "waterway" => waterway,
            "transportation" => transportation,
            "boundary" => boundary,
            _ => continue,
        };
        // Tile units to Mercator: the tile's corner, plus its share of the tile.
        let unit = 1. / f64::from(layer.extent.max(1));
        let (x0, y0) = (f64::from(id.x()), f64::from(id.y()));
        let to_mercator = |x: i64, y: i64| {
            [
                (x0 + x as f64 * unit) / count,
                (y0 + y as f64 * unit) / count,
            ]
        };
        for feature in layer.features() {
            let feature = feature?;
            if !matches!(feature.kind, GeomType::Line | GeomType::Polygon) {
                continue;
            }
            let props = Props {
                layer: &layer,
                feature: &feature,
            };
            let Some(kind) = classify(&props)? else {
                continue;
            };
            let rings = feature.rings(to_mercator, &mut vertices)?;
            let Some(shape) = shape(rings) else {
                continue;
            };
            let bucket = match kind {
                Kind::Water => &mut layers.water,
                Kind::Park => &mut layers.parks,
                Kind::Wild => &mut layers.wild,
                Kind::Building => &mut layers.buildings,
                Kind::River => &mut layers.rivers,
                Kind::Stream => &mut layers.streams,
                Kind::Road(class, false) => &mut layers.roads[road_index(class)],
                Kind::Road(class, true) => &mut layers.tunnels[road_index(class)],
                Kind::Country => &mut layers.countries,
                Kind::Region => &mut layers.regions,
            };
            bucket.push(shape);
        }
    }
    Ok(layers)
}

/// What a named place is, and the importance its kind gives it.
type NameClassifier = fn(&Props) -> Result<Option<(LabelKind, f32)>, mvt::Error>;

/// Reads the places of `layer`, a layer of points of the tile `id`: those `classify`
/// keeps, with a name, inside the tile's own area (not its buffer).
fn read_places(
    layer: &Layer,
    id: TileId,
    classify: NameClassifier,
    language: Option<&str>,
    out: &mut Vec<TilePlace>,
) -> Result<(), mvt::Error> {
    let extent = layer.extent.max(1);
    let count = f64::from(1u32 << id.zoom());
    let (x0, y0) = (f64::from(id.x()), f64::from(id.y()));
    for feature in layer.features() {
        if out.len() >= MAX_PLACES {
            break;
        }
        let feature = feature?;
        if feature.kind != GeomType::Point {
            continue;
        }
        let props = Props {
            layer,
            feature: &feature,
        };
        let Some((kind, importance)) = classify(&props)? else {
            continue;
        };
        let Some(name) = props.name(language)? else {
            continue;
        };
        let Some((x, y)) = feature.first_point()? else {
            continue;
        };
        let own = 0..i64::from(extent);
        if !own.contains(&x) || !own.contains(&y) {
            continue;
        }
        // Its rank in the tile orders the places of a kind: the lowest first.
        let rank = props
            .number("rank")?
            .filter(|rank| rank.is_finite())
            .map_or(0., |rank| rank.clamp(0., 99.));
        let unit = 1. / f64::from(extent);
        let place = Place::at_mercator(
            name,
            kind,
            (x0 + x as f64 * unit) / count,
            (y0 + y as f64 * unit) / count,
        )
        .with_importance(importance + rank as f32 / 100.);
        out.push(TilePlace {
            at: (x, y),
            extent,
            place,
        });
    }
    Ok(())
}

/// A settlement, a part of a city or a region. Countries are left out (Natural
/// Earth's are used everywhere), as are continents, islands and isolated dwellings.
fn place(props: &Props) -> Result<Option<(LabelKind, f32)>, mvt::Error> {
    Ok(match props.str("class")? {
        Some("city") if props.number("capital")? == Some(2.) => Some((LabelKind::Capital, 3.)),
        Some("city") => Some((LabelKind::City, 5.)),
        Some("state" | "province") => Some((LabelKind::State, 4.)),
        Some("town") => Some((LabelKind::Town, 8.)),
        Some("village") => Some((LabelKind::Village, 11.)),
        Some("hamlet") => Some((LabelKind::Village, 12.)),
        Some("suburb") => Some((LabelKind::Suburb, 11.5)),
        Some("quarter") => Some((LabelKind::Suburb, 12.5)),
        Some("neighbourhood") => Some((LabelKind::Suburb, 13.5)),
        _ => None,
    })
}

/// An ocean, a sea, or other water (a lake, a bay, a strait…).
fn water_name(props: &Props) -> Result<Option<(LabelKind, f32)>, mvt::Error> {
    Ok(Some(match props.str("class")? {
        Some("ocean") => (LabelKind::Sea, 1.),
        Some("sea") => (LabelKind::Sea, 3.),
        _ => (LabelKind::Water, 9.),
    }))
}

/// The rings as a shape with its bounds: polygons' rings (filled by winding, holes
/// turning the other way), or lines. `None` when there are none.
fn shape(rings: Vec<Vec<[f64; 2]>>) -> Option<Shape> {
    let mut bounds = [f64::MAX, f64::MAX, f64::MIN, f64::MIN];
    for &[x, y] in rings.iter().flatten() {
        bounds = [
            bounds[0].min(x),
            bounds[1].min(y),
            bounds[2].max(x),
            bounds[3].max(y),
        ];
    }
    (!rings.is_empty()).then_some(Shape { bounds, rings })
}

/// Where `class` is in [`RoadClass::ALL`] and in [`Layers::roads`].
pub(crate) fn road_index(class: RoadClass) -> usize {
    RoadClass::ALL
        .iter()
        .position(|&c| c == class)
        .unwrap_or_default()
}

/// A feature's properties.
struct Props<'a> {
    layer: &'a Layer<'a>,
    feature: &'a Feature<'a>,
}

impl Props<'_> {
    fn str(&self, key: &str) -> Result<Option<&str>, mvt::Error> {
        Ok(match self.layer.property(self.feature, key)? {
            Some(Value::Str(text)) => Some(text),
            _ => None,
        })
    }

    fn number(&self, key: &str) -> Result<Option<f64>, mvt::Error> {
        Ok(match self.layer.property(self.feature, key)? {
            Some(Value::Number(n)) => Some(n),
            _ => None,
        })
    }

    /// Its name in `language` (a key `name:<language>`) if it has one, else its own:
    /// `None` when it has none (or only an empty one, or one past [`MAX_NAME`]).
    fn name(&self, language: Option<&str>) -> Result<Option<String>, mvt::Error> {
        let usable = |name: Option<&str>| {
            name.map(str::trim)
                .filter(|name| !name.is_empty() && name.len() <= MAX_NAME)
                .map(str::to_owned)
        };
        if let Some(key) = language
            && let Some(name) = usable(self.str(key)?)
        {
            return Ok(Some(name));
        }
        Ok(usable(self.str("name")?))
    }

    fn is_tunnel(&self) -> Result<bool, mvt::Error> {
        Ok(self.str("brunnel")? == Some("tunnel"))
    }
}

type Classified = Result<Option<Kind>, mvt::Error>;

fn water(props: &Props) -> Classified {
    // Water under ground (culverts) is not seen.
    Ok((!props.is_tunnel()?).then_some(Kind::Water))
}

fn landcover(props: &Props) -> Classified {
    // Farmland, ice, rock and sand stay the land's colour: a quiet map. The `park`
    // layer is left out too: it holds protected areas (national parks, reserves),
    // whole regions; a city's parks are grass here.
    Ok(match props.str("class")? {
        Some("grass") => match props.str("subclass")? {
            Some(
                "park" | "garden" | "grass" | "golf_course" | "recreation_ground" | "village_green"
                | "allotments" | "flowerbed",
            ) => Some(Kind::Park),
            _ => Some(Kind::Wild),
        },
        Some("wood" | "wetland") => Some(Kind::Wild),
        _ => None,
    })
}

fn landuse(props: &Props) -> Classified {
    let park = matches!(
        props.str("class")?,
        Some("cemetery" | "pitch" | "playground")
    );
    Ok(park.then_some(Kind::Park))
}

fn waterway(props: &Props) -> Classified {
    if props.is_tunnel()? {
        return Ok(None);
    }
    Ok(match props.str("class")? {
        Some("river" | "canal") => Some(Kind::River),
        Some("stream" | "ditch" | "drain") => Some(Kind::Stream),
        _ => None,
    })
}

fn transportation(props: &Props) -> Classified {
    let class = match props.str("class")? {
        Some("motorway" | "trunk") => RoadClass::Motorway,
        Some("primary") => RoadClass::Primary,
        Some("secondary" | "tertiary") => RoadClass::Secondary,
        Some("minor" | "service" | "track" | "busway" | "raceway") => RoadClass::Minor,
        Some("path" | "pedestrian") => RoadClass::Path,
        Some("rail" | "transit") => RoadClass::Rail,
        // Ferries, piers, lifts and roads under construction are left out.
        _ => return Ok(None),
    };
    Ok(Some(Kind::Road(class, props.is_tunnel()?)))
}

fn boundary(props: &Props) -> Classified {
    // Borders at sea are left out, as the map's own style does.
    if props.number("maritime")?.unwrap_or(0.) != 0. {
        return Ok(None);
    }
    Ok(match props.number("admin_level")? {
        Some(level) if level <= 2. => Some(Kind::Country),
        Some(level) if level <= 4. => Some(Kind::Region),
        _ => None,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::openfreemap::testing::{Feature as F, TileBuilder};

    #[test]
    fn features_land_in_their_layers_in_mercator() {
        let id = TileId::new(1, 1, 0).unwrap();
        let bytes = TileBuilder::new()
            .layer(
                "water",
                vec![
                    F::polygon(&[(0, 0), (2048, 0), (2048, 4096), (0, 4096)]).tag("class", "ocean"),
                ],
            )
            .layer(
                "transportation",
                vec![
                    F::line(&[(0, 100), (4096, 100)]).tag("class", "motorway"),
                    F::line(&[(0, 200), (4096, 200)])
                        .tag("class", "minor")
                        .tag("brunnel", "tunnel"),
                    F::line(&[(0, 300), (4096, 300)]).tag("class", "ferry"),
                ],
            )
            .layer(
                "boundary",
                vec![
                    F::line(&[(0, 0), (10, 10)]).int("admin_level", 2),
                    F::line(&[(0, 0), (10, 10)])
                        .int("admin_level", 2)
                        .int("maritime", 1),
                    F::line(&[(0, 0), (10, 10)]).int("admin_level", 4),
                    F::line(&[(0, 0), (10, 10)]).int("admin_level", 8),
                ],
            )
            .layer(
                "landcover",
                vec![
                    F::polygon(&[(0, 0), (10, 0), (10, 10)]).tag("class", "wood"),
                    F::polygon(&[(0, 0), (10, 0), (10, 10)]).tag("class", "farmland"),
                    F::polygon(&[(0, 0), (10, 0), (10, 10)])
                        .tag("class", "grass")
                        .tag("subclass", "park"),
                    F::polygon(&[(0, 0), (10, 0), (10, 10)])
                        .tag("class", "grass")
                        .tag("subclass", "meadow"),
                ],
            )
            .layer("park", vec![F::polygon(&[(0, 0), (10, 0), (10, 10)])])
            .layer("poi", vec![F::line(&[(0, 0), (10, 10)])])
            .build();
        let layers = decode(&bytes, id, None).unwrap();
        assert_eq!(layers.water.len(), 1);
        // Tile 1/1/0 is the world's top right quarter: its left half from x 0.5 to 0.75.
        assert_eq!(layers.water[0].bounds, [0.5, 0., 0.75, 0.5]);
        assert_eq!(layers.roads[road_index(RoadClass::Motorway)].len(), 1);
        assert_eq!(layers.tunnels[road_index(RoadClass::Minor)].len(), 1);
        assert_eq!(layers.roads[road_index(RoadClass::Minor)].len(), 0);
        let road = &layers.roads[road_index(RoadClass::Motorway)][0];
        assert_eq!(road.rings[0], [[0.5, 100. / 8192.], [1., 100. / 8192.]]);
        assert_eq!(layers.countries.len(), 1);
        assert_eq!(layers.regions.len(), 1);
        assert_eq!(layers.parks.len(), 1);
        assert_eq!(layers.wild.len(), 2);
        assert!(layers.buildings.is_empty() && layers.rivers.is_empty());
    }

    #[test]
    fn a_hole_is_kept_turning_the_other_way() {
        let id = TileId::new(0, 0, 0).unwrap();
        let bytes = TileBuilder::new()
            .layer(
                "water",
                vec![F::polygon_with_hole(
                    &[(0, 0), (4096, 0), (4096, 4096), (0, 4096)],
                    &[(1024, 1024), (1024, 3072), (3072, 3072), (3072, 1024)],
                )],
            )
            .build();
        let layers = decode(&bytes, id, None).unwrap();
        assert_eq!(layers.water.len(), 1);
        assert_eq!(layers.water[0].rings.len(), 2);
    }

    fn names(places: &[Place]) -> Vec<&str> {
        places.iter().map(Place::name).collect()
    }

    fn city(name: &str, x: i32, y: i32) -> F {
        F::point(x, y).tag("class", "city").tag("name", name)
    }

    #[test]
    fn places_are_read_with_their_kind_and_importance_not_from_the_buffer() {
        let id = TileId::new(1, 1, 0).unwrap();
        let bytes = TileBuilder::new()
            .layer(
                "place",
                vec![
                    city("Capital", 2048, 2048).int("rank", 1).int("capital", 2),
                    city("City", 100, 100).int("rank", 3),
                    F::point(200, 200)
                        .tag("class", "town")
                        .tag("name", "Town")
                        .int("rank", 12),
                    F::point(300, 300)
                        .tag("class", "village")
                        .tag("name", "Village"),
                    F::point(400, 400)
                        .tag("class", "hamlet")
                        .tag("name", "Hamlet"),
                    F::point(500, 500)
                        .tag("class", "suburb")
                        .tag("name", "Suburb"),
                    F::point(600, 600)
                        .tag("class", "neighbourhood")
                        .tag("name", "Neighbourhood"),
                    F::point(700, 700)
                        .tag("class", "state")
                        .tag("name", "State"),
                    // Natural Earth's countries are used, and these are not places.
                    F::point(800, 800)
                        .tag("class", "country")
                        .tag("name", "Country"),
                    F::point(900, 900)
                        .tag("class", "island")
                        .tag("name", "Island"),
                    // In the buffer: the neighbouring tiles' places.
                    city("West", -10, 100),
                    city("East", 4096, 100),
                    city("North", 100, -1),
                    city("South", 100, 4100),
                    // No usable name.
                    F::point(1000, 1000).tag("class", "city"),
                    F::point(1000, 1000).tag("class", "city").tag("name", "  "),
                    F::point(1000, 1000).tag("class", "city").int("name", 7),
                    city(&"x".repeat(MAX_NAME + 1), 1000, 1000),
                    // Not a point.
                    F::line(&[(0, 0), (10, 10)])
                        .tag("class", "city")
                        .tag("name", "Line"),
                ],
            )
            .layer(
                "water_name",
                vec![
                    F::point(1100, 1100)
                        .tag("class", "ocean")
                        .tag("name", "Ocean"),
                    F::point(1200, 1200).tag("class", "sea").tag("name", "Sea"),
                    F::point(1300, 1300)
                        .tag("class", "lake")
                        .tag("name", "Lake"),
                    // Names along a line are not points.
                    F::line(&[(0, 0), (10, 10)])
                        .tag("class", "lake")
                        .tag("name", "Long lake"),
                ],
            )
            .build();
        let layers = decode(&bytes, id, None).unwrap();
        let places: Vec<Place> = layers.places.iter().map(|p| p.place.clone()).collect();
        assert_eq!(
            names(&places),
            [
                "Capital",
                "City",
                "Town",
                "Village",
                "Hamlet",
                "Suburb",
                "Neighbourhood",
                "State",
                "Ocean",
                "Sea",
                "Lake"
            ]
        );
        let kinds: Vec<LabelKind> = places.iter().map(Place::kind).collect();
        assert_eq!(
            kinds,
            [
                LabelKind::Capital,
                LabelKind::City,
                LabelKind::Town,
                LabelKind::Village,
                LabelKind::Village,
                LabelKind::Suburb,
                LabelKind::Suburb,
                LabelKind::State,
                LabelKind::Sea,
                LabelKind::Sea,
                LabelKind::Water
            ]
        );
        let expected = [3.01, 5.03, 8.12, 11., 12., 11.5, 13.5, 4., 1., 3., 9.];
        for (place, expected) in places.iter().zip(expected) {
            assert!((place.importance() - expected).abs() < 1e-5, "{place:?}");
        }
        // Tile 1/1/0 is the world's top right quarter: its middle at 0.75, 0.25.
        assert_eq!(places[0].mercator(), (0.75, 0.25));
    }

    #[test]
    fn a_place_is_named_in_the_language_asked_or_else_in_its_own() {
        let id = TileId::new(0, 0, 0).unwrap();
        let bytes = TileBuilder::new()
            .layer(
                "place",
                vec![
                    city("London", 10, 10).tag("name:fr", "Londres"),
                    city("Berlin", 20, 20),
                    city("Wien", 30, 30).tag("name:fr", ""),
                    city("Roma", 40, 40).int("name:fr", 3),
                ],
            )
            .build();
        let named = |language| {
            let layers = decode(&bytes, id, language).unwrap();
            let places = layers.places_in(id);
            names(&places)
                .iter()
                .map(|n| n.to_string())
                .collect::<Vec<_>>()
        };
        assert_eq!(named(Some("fr")), ["Londres", "Berlin", "Wien", "Roma"]);
        assert_eq!(named(None), ["London", "Berlin", "Wien", "Roma"]);
        assert_eq!(named(Some("de")), ["London", "Berlin", "Wien", "Roma"]);
    }

    #[test]
    fn neighbouring_tiles_never_repeat_a_place() {
        // Each tile holds the other's places in its buffer, at the same spot.
        let west = TileId::new(14, 8300, 5600).unwrap();
        let east = TileId::new(14, 8301, 5600).unwrap();
        let tile = |shift: i32| {
            TileBuilder::new()
                .layer(
                    "place",
                    vec![
                        city("A", 4000 + shift, 100),
                        city("B", 4095 + shift, 200),
                        city("C", 4096 + shift, 300),
                        city("D", 4200 + shift, 400),
                    ],
                )
                .build()
        };
        let west_layers = decode(&tile(0), west, None).unwrap();
        let east_layers = decode(&tile(-4096), east, None).unwrap();
        let west_places = west_layers.places_in(west);
        let east_places = east_layers.places_in(east);
        assert_eq!(names(&west_places), ["A", "B"]);
        assert_eq!(names(&east_places), ["C", "D"]);
        // C sits on the line between them: in the east tile only, at the same spot.
        assert_eq!(east_places[0].mercator().0, f64::from(east.x()) / 16384.);
    }

    #[test]
    fn an_overzoomed_tile_gives_only_the_places_in_its_own_area() {
        let data = TileId::new(14, 8300, 5600).unwrap();
        let bytes = TileBuilder::new()
            .layer(
                "place",
                vec![
                    city("Top left", 10, 10),
                    city("Top right", 2048, 10),
                    city("Bottom left", 2047, 2048),
                    city("Bottom right", 4095, 4095),
                    city("Buffer", -5, 10),
                ],
            )
            .build();
        let layers = decode(&bytes, data, None).unwrap();
        let child = |dx: u32, dy: u32| TileId::new(15, 2 * 8300 + dx, 2 * 5600 + dy).unwrap();
        assert_eq!(names(&layers.places_in(child(0, 0))), ["Top left"]);
        assert_eq!(names(&layers.places_in(child(1, 0))), ["Top right"]);
        assert_eq!(names(&layers.places_in(child(0, 1))), ["Bottom left"]);
        assert_eq!(names(&layers.places_in(child(1, 1))), ["Bottom right"]);
        // Two zooms deeper: one sixteenth of the tile.
        let deeper = TileId::new(16, 4 * 8300 + 3, 4 * 5600 + 3).unwrap();
        assert_eq!(names(&layers.places_in(deeper)), ["Bottom right"]);
        // The data tile itself, and tiles it does not hold.
        assert_eq!(layers.places_in(data).len(), 4);
        assert!(layers.places_in(TileId::new(15, 0, 0).unwrap()).is_empty());
        assert!(
            layers
                .places_in(TileId::new(13, 4150, 2800).unwrap())
                .is_empty()
        );
    }

    #[test]
    fn broken_places_are_an_error_not_a_panic() {
        let id = TileId::new(0, 0, 0).unwrap();
        // A point drawn with a line.
        let line = TileBuilder::new()
            .layer(
                "place",
                vec![
                    F::raw(1, vec![2 | 1 << 3, 2, 2])
                        .tag("class", "city")
                        .tag("name", "X"),
                ],
            )
            .build();
        assert!(decode(&line, id, None).is_err());
        // A name past the tables.
        let past = TileBuilder::new()
            .layer("place", vec![city("X", 1, 1).raw_tags(vec![0, 0, 1, 99])])
            .build();
        assert!(decode(&past, id, Some("fr")).is_err());
        // Half a point, and no point at all.
        let half = TileBuilder::new()
            .layer(
                "water_name",
                vec![F::raw(1, vec![1 | 1 << 3, 2]).tag("name", "X")],
            )
            .build();
        assert!(decode(&half, id, None).is_err());
        let none = TileBuilder::new()
            .layer("water_name", vec![F::raw(1, vec![]).tag("name", "X")])
            .build();
        assert!(decode(&none, id, None).unwrap().places.is_empty());
    }

    #[test]
    fn the_places_of_a_tile_are_capped() {
        let id = TileId::new(0, 0, 0).unwrap();
        let features = (0..MAX_PLACES as i32 + 10)
            .map(|i| city("X", i % 4096, i / 4096))
            .collect();
        let bytes = TileBuilder::new().layer("place", features).build();
        assert_eq!(decode(&bytes, id, None).unwrap().places.len(), MAX_PLACES);
    }

    #[test]
    fn what_is_not_a_tile_is_an_error() {
        let id = TileId::new(0, 0, 0).unwrap();
        assert!(decode(&[0xff, 0xff, 0xff], id, None).is_err());
        assert!(decode(&[], id, None).unwrap().is_empty());
    }
}
