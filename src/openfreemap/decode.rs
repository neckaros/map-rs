//! Reading a Mapbox Vector Tile of the OpenMapTiles schema into the shapes drawn, in
//! Mercator, in `f64`.

use geo_types::{Geometry, LineString, Polygon};
use mvt_reader::Reader;
use mvt_reader::feature::{Feature, Value};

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

/// Reads the vector tile `bytes`, the tile `id`. An error when they are not one.
pub(crate) fn decode(bytes: Vec<u8>, id: TileId) -> Result<Layers, String> {
    let reader = Reader::new(bytes).map_err(|e| e.to_string())?;
    let metadata = reader.get_layer_metadata().map_err(|e| e.to_string())?;
    let mut layers = Layers::default();
    let count = f64::from(1u32 << id.zoom());
    for layer in metadata {
        let classify: fn(&Props) -> Option<Kind> = match layer.name.as_str() {
            "water" => water,
            "landcover" => landcover,
            "landuse" => landuse,
            "building" => |_| Some(Kind::Building),
            "waterway" => waterway,
            "transportation" => transportation,
            "boundary" => boundary,
            _ => continue,
        };
        // Tile units to Mercator: the tile's corner, plus its share of the tile.
        let extent = f64::from(layer.extent.max(1));
        let to_mercator = Projection {
            x0: f64::from(id.x()),
            y0: f64::from(id.y()),
            unit: 1. / extent,
            count,
        };
        let features = reader
            .get_features_as::<i32>(layer.layer_index)
            .map_err(|e| e.to_string())?;
        for feature in &features {
            let Some(kind) = classify(&Props(feature)) else {
                continue;
            };
            let Some(shape) = to_mercator.shape(&feature.geometry) else {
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

/// Where `class` is in [`RoadClass::ALL`] and in [`Layers::roads`].
pub(crate) fn road_index(class: RoadClass) -> usize {
    RoadClass::ALL
        .iter()
        .position(|&c| c == class)
        .unwrap_or_default()
}

/// A feature's properties.
struct Props<'a>(&'a Feature<i32>);

impl Props<'_> {
    fn str(&self, key: &str) -> Option<&str> {
        match self.0.properties.as_ref()?.get(key)? {
            Value::String(text) => Some(text),
            _ => None,
        }
    }

    fn number(&self, key: &str) -> Option<f64> {
        Some(match self.0.properties.as_ref()?.get(key)? {
            Value::Int(n) | Value::SInt(n) => *n as f64,
            Value::UInt(n) => *n as f64,
            Value::Float(n) => f64::from(*n),
            Value::Double(n) => *n,
            Value::Bool(b) => f64::from(u8::from(*b)),
            _ => return None,
        })
    }

    fn is_tunnel(&self) -> bool {
        self.str("brunnel") == Some("tunnel")
    }
}

fn water(props: &Props) -> Option<Kind> {
    // Water under ground (culverts) is not seen.
    (!props.is_tunnel()).then_some(Kind::Water)
}

fn landcover(props: &Props) -> Option<Kind> {
    // Farmland, ice, rock and sand stay the land's colour: a quiet map. The `park`
    // layer is left out too: it holds protected areas (national parks, reserves),
    // whole regions; a city's parks are grass here.
    match props.str("class")? {
        "grass" => match props.str("subclass") {
            Some(
                "park" | "garden" | "grass" | "golf_course" | "recreation_ground" | "village_green"
                | "allotments" | "flowerbed",
            ) => Some(Kind::Park),
            _ => Some(Kind::Wild),
        },
        "wood" | "wetland" => Some(Kind::Wild),
        _ => None,
    }
}

fn landuse(props: &Props) -> Option<Kind> {
    matches!(props.str("class")?, "cemetery" | "pitch" | "playground").then_some(Kind::Park)
}

fn waterway(props: &Props) -> Option<Kind> {
    if props.is_tunnel() {
        return None;
    }
    match props.str("class")? {
        "river" | "canal" => Some(Kind::River),
        "stream" | "ditch" | "drain" => Some(Kind::Stream),
        _ => None,
    }
}

fn transportation(props: &Props) -> Option<Kind> {
    let class = match props.str("class")? {
        "motorway" | "trunk" => RoadClass::Motorway,
        "primary" => RoadClass::Primary,
        "secondary" | "tertiary" => RoadClass::Secondary,
        "minor" | "service" | "track" | "busway" | "raceway" => RoadClass::Minor,
        "path" | "pedestrian" => RoadClass::Path,
        "rail" | "transit" => RoadClass::Rail,
        // Ferries, piers, lifts and roads under construction are left out.
        _ => return None,
    };
    Some(Kind::Road(class, props.is_tunnel()))
}

fn boundary(props: &Props) -> Option<Kind> {
    // Borders at sea are left out, as the map's own style does.
    if props.number("maritime").unwrap_or(0.) != 0. {
        return None;
    }
    match props.number("admin_level")? {
        level if level <= 2. => Some(Kind::Country),
        level if level <= 4. => Some(Kind::Region),
        _ => None,
    }
}

/// From a tile's units to Mercator.
struct Projection {
    /// The tile's column and row.
    x0: f64,
    y0: f64,
    /// One unit, in tiles.
    unit: f64,
    /// Tiles across the world at its zoom.
    count: f64,
}

impl Projection {
    fn point(&self, x: i32, y: i32) -> [f64; 2] {
        [
            (self.x0 + f64::from(x) * self.unit) / self.count,
            (self.y0 + f64::from(y) * self.unit) / self.count,
        ]
    }

    fn line(&self, line: &LineString<i32>) -> Vec<[f64; 2]> {
        line.0.iter().map(|c| self.point(c.x, c.y)).collect()
    }

    fn polygon(&self, polygon: &Polygon<i32>, rings: &mut Vec<Vec<[f64; 2]>>) {
        rings.push(self.line(polygon.exterior()));
        rings.extend(polygon.interiors().iter().map(|ring| self.line(ring)));
    }

    /// The geometry as a shape: polygons' rings (filled by winding, holes turning the
    /// other way), or lines. `None` for points, or nothing.
    fn shape(&self, geometry: &Geometry<i32>) -> Option<Shape> {
        let mut rings = Vec::new();
        match geometry {
            Geometry::Polygon(polygon) => self.polygon(polygon, &mut rings),
            Geometry::MultiPolygon(polygons) => {
                for polygon in polygons {
                    self.polygon(polygon, &mut rings);
                }
            }
            Geometry::LineString(line) => rings.push(self.line(line)),
            Geometry::MultiLineString(lines) => {
                rings.extend(lines.iter().map(|line| self.line(line)));
            }
            _ => return None,
        }
        rings.retain(|ring| ring.len() >= 2);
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
        let layers = decode(bytes, id).unwrap();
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
        let layers = decode(bytes, id).unwrap();
        assert_eq!(layers.water.len(), 1);
        assert_eq!(layers.water[0].rings.len(), 2);
    }

    #[test]
    fn what_is_not_a_tile_is_an_error() {
        let id = TileId::new(0, 0, 0).unwrap();
        assert!(decode(vec![0xff, 0xff, 0xff], id).is_err());
        assert!(decode(Vec::new(), id).unwrap().is_empty());
    }
}
