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

/// What a named place is, and how its importance comes from its rank.
type NameClassifier = fn(&Props) -> Result<Option<(LabelKind, Scale)>, mvt::Error>;

/// How a place's importance comes from its rank in the tile (1 the most important).
#[derive(Debug, Clone, Copy, PartialEq)]
enum Scale {
    /// A city or a capital: from 1 (rank 1, the largest) to 6.5, as Natural Earth's
    /// cities (their label zoom: New York and Paris 0.7, Geneva 2.7, Lyon 3.7,
    /// Hartford 5), so the two kinds of places compare. OpenMapTiles' city ranks 1 to
    /// 10 come from Natural Earth; the smaller cities, ranked further, end near 6.5.
    City,
    /// Another kind: its class's importance, plus at most [`RANK_BAND`] for its rank,
    /// so a rank never puts a place past another class.
    Class(f32),
}

/// The part of a class's importance its rank spans: less than the 0.5 between the
/// closest classes (a village 11, a suburb 11.5, a hamlet 12, a quarter 12.5).
const RANK_BAND: f32 = 0.45;

/// The worst rank read: a place with no rank (or not a number) has it.
const WORST_RANK: f64 = 99.;

impl Scale {
    /// The importance of a place of rank `rank`, if it has one.
    fn importance(self, rank: Option<f64>) -> f32 {
        let rank = rank
            .filter(|rank| rank.is_finite())
            .map_or(WORST_RANK, |rank| rank.clamp(1., WORST_RANK));
        let importance = match self {
            // The ranks of Natural Earth's cities: 0.75 a rank.
            Scale::City if rank <= 8. => 0.75 * rank + 0.25,
            Scale::City => 6.25 + (rank - 8.).min(25.) / 100.,
            Scale::Class(base) => {
                f64::from(base) + (rank - 1.) / (WORST_RANK - 1.) * f64::from(RANK_BAND)
            }
        };
        importance as f32
    }
}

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
        let Some((kind, scale)) = classify(&props)? else {
            continue;
        };
        let Some((x, y)) = feature.first_point()? else {
            continue;
        };
        let own = 0..i64::from(extent);
        if !own.contains(&x) || !own.contains(&y) {
            continue;
        }
        let Some(name) = props.name(language)? else {
            continue;
        };
        let importance = scale.importance(props.number("rank")?);
        let unit = 1. / f64::from(extent);
        let place = Place::at_mercator(
            name,
            kind,
            (x0 + x as f64 * unit) / count,
            (y0 + y as f64 * unit) / count,
        )
        .with_importance(importance);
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
fn place(props: &Props) -> Result<Option<(LabelKind, Scale)>, mvt::Error> {
    Ok(match props.str("class")? {
        Some("city") if props.number("capital")? == Some(2.) => {
            Some((LabelKind::Capital, Scale::City))
        }
        Some("city") => Some((LabelKind::City, Scale::City)),
        Some("state" | "province") => Some((LabelKind::State, Scale::Class(4.))),
        Some("town") => Some((LabelKind::Town, Scale::Class(8.))),
        Some("village") => Some((LabelKind::Village, Scale::Class(11.))),
        Some("hamlet") => Some((LabelKind::Village, Scale::Class(12.))),
        Some("suburb") => Some((LabelKind::Suburb, Scale::Class(11.5))),
        Some("quarter") => Some((LabelKind::Suburb, Scale::Class(12.5))),
        Some("neighbourhood") => Some((LabelKind::Suburb, Scale::Class(13.5))),
        _ => None,
    })
}

/// An ocean, a sea, or other water (a lake, a bay, a strait…).
fn water_name(props: &Props) -> Result<Option<(LabelKind, Scale)>, mvt::Error> {
    Ok(Some(match props.str("class")? {
        Some("ocean") => (LabelKind::Sea, Scale::Class(1.)),
        Some("sea") => (LabelKind::Sea, Scale::Class(3.)),
        _ => (LabelKind::Water, Scale::Class(9.)),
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
    /// `None` when it has none (or only a blank one, or one past [`MAX_NAME`]).
    fn name(&self, language: Option<&str>) -> Result<Option<&str>, mvt::Error> {
        // The length first: a long text is never scanned (one text may be shared by
        // every feature of a tile).
        fn usable(name: Option<&str>) -> Option<&str> {
            name.filter(|name| name.len() <= MAX_NAME)
                .map(str::trim)
                .filter(|name| !name.is_empty())
        }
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
        // Cities by rank as Natural Earth's (rank 1: 1, rank 3: 2.5); the others their
        // class, the worst of its band with no rank.
        let town = 8. + 11. / 98. * RANK_BAND;
        let expected = [
            1., 2.5, town, 11.45, 12.45, 11.95, 13.95, 4.45, 1.45, 3.45, 9.45,
        ];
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
    fn a_rank_orders_places_within_their_class_only() {
        let city = |rank| Scale::City.importance(rank);
        assert_eq!(city(Some(1.)), 1.);
        assert_eq!(city(Some(4.)), 3.25);
        assert_eq!(city(Some(8.)), 6.25);
        assert!(city(Some(8.)) < city(Some(9.)) && city(Some(9.)) < city(Some(14.)));
        // No rank, or not a number: the worst. Below 1: as 1.
        assert_eq!(city(None), 6.5);
        assert_eq!(city(Some(f64::NAN)), 6.5);
        assert_eq!(city(Some(f64::INFINITY)), 6.5);
        assert_eq!(city(Some(0.)), 1.);
        assert_eq!(city(Some(-5.)), 1.);
        assert_eq!(city(Some(1e9)), 6.5);
        // The worst city before the best town.
        assert!(city(None) < Scale::Class(8.).importance(Some(1.)));
        // Each class's worst before the next class's best.
        let classes = [1., 3., 4., 8., 9., 11., 11.5, 12., 12.5, 13.5];
        for pair in classes.windows(2) {
            let worst = Scale::Class(pair[0]).importance(None);
            let best = Scale::Class(pair[1]).importance(Some(1.));
            assert!(worst < best, "{pair:?}: {worst} {best}");
        }
        assert_eq!(Scale::Class(11.).importance(Some(1.)), 11.);
        assert_eq!(Scale::Class(11.).importance(None), 11.45);
    }

    #[test]
    #[cfg(feature = "natural_earth")]
    fn a_major_city_of_a_tile_comes_before_a_minor_one_of_natural_earth() {
        let natural_earth = |name: &str| {
            crate::natural_earth::places()
                .iter()
                .find(|place| place.name() == name)
                .map(Place::importance)
                .unwrap()
        };
        // New York (rank 1 in the tiles) before Bridgeport, Lyon (rank 4) before
        // Grenoble; Hartford (rank 6) about where Natural Earth has it.
        assert!(Scale::City.importance(Some(1.)) < natural_earth("Bridgeport"));
        assert!(Scale::City.importance(Some(4.)) < natural_earth("Grenoble"));
        assert!((Scale::City.importance(Some(6.)) - natural_earth("Hartford")).abs() < 0.5);
        assert!((Scale::City.importance(Some(1.)) - natural_earth("New York")).abs() < 0.5);
    }

    #[test]
    fn values_of_another_type_never_break_a_place() {
        let id = TileId::new(0, 0, 0).unwrap();
        let bytes = TileBuilder::new()
            .layer(
                "place",
                vec![
                    // A rank in a float: read; a NaN, a text or a missing one: the worst.
                    city("Float", 10, 10).float("rank", 2.5),
                    city("Double", 20, 20).double("rank", 3.),
                    city("NaN", 30, 30).double("rank", f64::NAN),
                    city("Text rank", 40, 40).tag("rank", "1"),
                    // A capital in a float is one; in a text or a boolean, not.
                    city("Float capital", 50, 50).double("capital", 2.),
                    city("Text capital", 60, 60).tag("capital", "2"),
                    city("Bool capital", 70, 70).boolean("capital", true),
                    // A class or a name that is not a text: left out.
                    F::point(80, 80).int("class", 1).tag("name", "Number class"),
                    F::point(90, 90)
                        .boolean("class", true)
                        .tag("name", "Bool class"),
                    F::point(100, 100)
                        .bytes("class", b"c\xffity")
                        .tag("name", "Bad class"),
                    F::point(110, 110)
                        .tag("class", "city")
                        .bytes("name", b"\xff\xfe"),
                    F::point(120, 120).tag("class", "city").double("name", 1.5),
                    F::point(130, 130)
                        .tag("class", "city")
                        .boolean("name", false),
                    // A translation that is not text: the own name.
                    city("Own", 140, 140).bytes("name:fr", b"\xff"),
                ],
            )
            .build();
        let layers = decode(&bytes, id, Some("fr")).unwrap();
        let places = layers.places_in(id);
        assert_eq!(
            names(&places),
            [
                "Float",
                "Double",
                "NaN",
                "Text rank",
                "Float capital",
                "Text capital",
                "Bool capital",
                "Own"
            ]
        );
        let importance: Vec<f32> = places.iter().map(Place::importance).collect();
        assert_eq!(importance[..4], [2.125, 2.5, 6.5, 6.5]);
        let kinds: Vec<LabelKind> = places[4..7].iter().map(Place::kind).collect();
        assert_eq!(
            kinds,
            [LabelKind::Capital, LabelKind::City, LabelKind::City]
        );
    }

    #[test]
    fn a_name_is_kept_up_to_max_name_bytes_however_many_letters() {
        let id = TileId::new(0, 0, 0).unwrap();
        let two_bytes = "\u{e9}".repeat(MAX_NAME / 2);
        let three_bytes = "\u{20ac}".repeat(MAX_NAME / 3);
        let bytes = TileBuilder::new()
            .layer(
                "place",
                vec![
                    city(&two_bytes, 10, 10),
                    city(&format!("{two_bytes}a"), 20, 20),
                    city(&three_bytes, 30, 30),
                    city(&format!("{three_bytes}\u{20ac}"), 40, 40),
                    // Spaces count: checked before they are trimmed.
                    city(&format!(" {}", "a".repeat(MAX_NAME - 1)), 50, 50),
                    city(&format!("{} ", "b".repeat(MAX_NAME)), 60, 60),
                    // A translation too long: the own name.
                    city("Own", 70, 70).tag("name:fr", &"c".repeat(MAX_NAME + 1)),
                ],
            )
            .build();
        let layers = decode(&bytes, id, Some("fr")).unwrap();
        let places = layers.places_in(id);
        let a = "a".repeat(MAX_NAME - 1);
        assert_eq!(
            names(&places),
            [two_bytes.as_str(), three_bytes.as_str(), a.as_str(), "Own"]
        );
    }

    #[test]
    fn tiles_around_a_corner_never_repeat_a_place() {
        // Four tiles meeting at a corner, each holding every place around it in its
        // own units (the others' in its buffer).
        let (x, y) = (8300, 5600);
        let spots = [
            (-1, -1),
            (0, -1),
            (-1, 0),
            (0, 0),
            (4095, 0),
            (0, 4095),
            (-4096, -4096),
            (-30, 25),
            (25, -30),
        ];
        let mut seen = Vec::new();
        for (dx, dy) in [(0, 0), (1, 0), (0, 1), (1, 1)] {
            let id = TileId::new(14, x - 1 + dx, y - 1 + dy).unwrap();
            let (ox, oy) = (4096 * (dx as i32 - 1), 4096 * (dy as i32 - 1));
            let features = spots
                .iter()
                .map(|&(sx, sy)| city(&format!("{sx},{sy}"), sx - ox, sy - oy))
                .collect();
            let bytes = TileBuilder::new().layer("place", features).build();
            let layers = decode(&bytes, id, None).unwrap();
            for place in layers.places_in(id) {
                seen.push(place.name().to_owned());
            }
        }
        seen.sort();
        let mut expected: Vec<String> = spots.iter().map(|(a, b)| format!("{a},{b}")).collect();
        expected.sort();
        // (-4096, -4096) is the top left corner of the top left tile: in it, once.
        assert_eq!(seen, expected);
    }

    #[test]
    fn layers_of_any_extent_give_their_places() {
        let data = TileId::new(14, 8300, 5600).unwrap();
        let bytes = TileBuilder::new()
            .layer_with_extent(
                "place",
                512,
                vec![city("Place", 300, 100), city("Out", 512, 0)],
            )
            .layer_with_extent(
                "water_name",
                8192,
                vec![F::point(100, 5000).tag("class", "lake").tag("name", "Lake")],
            )
            .build();
        let layers = decode(&bytes, data, None).unwrap();
        assert_eq!(names(&layers.places_in(data)), ["Place", "Lake"]);
        let child = |dx: u32, dy: u32| TileId::new(15, 2 * 8300 + dx, 2 * 5600 + dy).unwrap();
        assert_eq!(names(&layers.places_in(child(1, 0))), ["Place"]);
        assert_eq!(names(&layers.places_in(child(0, 1))), ["Lake"]);
        // Where it is: 300/512 of the way across the tile.
        let (px, _) = layers.places_in(data)[0].mercator();
        assert!((px - (8300. + 300. / 512.) / 16384.).abs() < 1e-12);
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
