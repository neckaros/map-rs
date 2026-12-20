//! Reading a Mapbox Vector Tile of the OpenMapTiles schema into the shapes drawn, in
//! Mercator, in `f64`.

use super::mvt::{self, Feature, GeomType, Layer, Value};
use crate::render::{RoadClass, Shape};
use crate::tiles::TileId;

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

/// Reads the vector tile `bytes`, the tile `id`. An error when they are not one, or
/// hold more than [`mvt::MAX_FEATURES`] features or [`mvt::MAX_VERTICES`] points.
pub(crate) fn decode(bytes: &[u8], id: TileId) -> Result<Layers, String> {
    let mut layers = Layers::default();
    let count = f64::from(1u32 << id.zoom());
    let (mut features, mut vertices) = (0usize, 0usize);
    for layer in mvt::layers(bytes) {
        let layer = layer?;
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
            features += 1;
            if features > mvt::MAX_FEATURES {
                return Err("the tile has too many features".into());
            }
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
        let layers = decode(&bytes, id).unwrap();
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
        let layers = decode(&bytes, id).unwrap();
        assert_eq!(layers.water.len(), 1);
        assert_eq!(layers.water[0].rings.len(), 2);
    }

    #[test]
    fn what_is_not_a_tile_is_an_error() {
        let id = TileId::new(0, 0, 0).unwrap();
        assert!(decode(&[0xff, 0xff, 0xff], id).is_err());
        assert!(decode(&[], id).unwrap().is_empty());
    }
}
