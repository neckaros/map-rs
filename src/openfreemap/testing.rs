//! What the tests share: vector tiles built in the test, and temporary folders.

use std::path::PathBuf;

/// A feature to put in a test tile.
pub(crate) struct Feature {
    kind: u32,
    geometry: Vec<u32>,
    tags: Vec<(String, TagValue)>,
    /// Tags written as given, past the tables if need be.
    raw_tags: Option<Vec<u32>>,
}

enum TagValue {
    Str(String),
    Int(i64),
    Float(f32),
    Double(f64),
    Bool(bool),
    /// A text's field holding these bytes, UTF-8 or not.
    Bytes(Vec<u8>),
}

fn command(id: u32, count: u32) -> u32 {
    (id & 7) | (count << 3)
}

fn zigzag(value: i32) -> u32 {
    ((value << 1) ^ (value >> 31)) as u32
}

/// The commands drawing `points` from `cursor`: a move to the first, lines to the
/// others.
fn path(points: &[(i32, i32)], cursor: &mut (i32, i32), out: &mut Vec<u32>) {
    for (i, &(x, y)) in points.iter().enumerate() {
        if i == 0 {
            out.push(command(1, 1));
        } else if i == 1 {
            out.push(command(2, points.len() as u32 - 1));
        }
        out.push(zigzag(x - cursor.0));
        out.push(zigzag(y - cursor.1));
        *cursor = (x, y);
    }
}

impl Feature {
    /// A point at `x`, `y`, in tile units.
    pub fn point(x: i32, y: i32) -> Feature {
        Feature {
            kind: 1,
            geometry: vec![command(1, 1), zigzag(x), zigzag(y)],
            tags: Vec::new(),
            raw_tags: None,
        }
    }

    /// A line through `points`, in tile units.
    pub fn line(points: &[(i32, i32)]) -> Feature {
        let mut geometry = Vec::new();
        path(points, &mut (0, 0), &mut geometry);
        Feature {
            kind: 2,
            geometry,
            tags: Vec::new(),
            raw_tags: None,
        }
    }

    /// A polygon of one ring, clockwise on screen (y down), unclosed.
    pub fn polygon(ring: &[(i32, i32)]) -> Feature {
        Self::polygon_with_hole(ring, &[])
    }

    /// A polygon with a hole, the hole counter-clockwise on screen.
    pub fn polygon_with_hole(ring: &[(i32, i32)], hole: &[(i32, i32)]) -> Feature {
        let mut geometry = Vec::new();
        let mut cursor = (0, 0);
        for ring in [ring, hole] {
            if ring.is_empty() {
                continue;
            }
            path(ring, &mut cursor, &mut geometry);
            geometry.push(command(7, 1));
        }
        Feature {
            kind: 3,
            geometry,
            tags: Vec::new(),
            raw_tags: None,
        }
    }

    /// A feature of `kind` (1 a point, 2 a line, 3 a polygon) whose geometry is `commands`,
    /// as given.
    pub fn raw(kind: u32, commands: Vec<u32>) -> Feature {
        Feature {
            kind,
            geometry: commands,
            tags: Vec::new(),
            raw_tags: None,
        }
    }

    /// The feature with these tag indices, as given.
    pub fn raw_tags(mut self, tags: Vec<u32>) -> Feature {
        self.raw_tags = Some(tags);
        self
    }

    /// The feature with a text property.
    pub fn tag(mut self, key: &str, value: &str) -> Feature {
        self.tags.push((key.into(), TagValue::Str(value.into())));
        self
    }

    /// The feature with a number property.
    pub fn int(mut self, key: &str, value: i64) -> Feature {
        self.tags.push((key.into(), TagValue::Int(value)));
        self
    }

    /// The feature with a number property written as a 32-bit float.
    pub fn float(mut self, key: &str, value: f32) -> Feature {
        self.tags.push((key.into(), TagValue::Float(value)));
        self
    }

    /// The feature with a number property written as a 64-bit float.
    pub fn double(mut self, key: &str, value: f64) -> Feature {
        self.tags.push((key.into(), TagValue::Double(value)));
        self
    }

    /// The feature with a boolean property.
    pub fn boolean(mut self, key: &str, value: bool) -> Feature {
        self.tags.push((key.into(), TagValue::Bool(value)));
        self
    }

    /// The feature with a text property of these bytes, UTF-8 or not.
    pub fn bytes(mut self, key: &str, value: &[u8]) -> Feature {
        self.tags
            .push((key.into(), TagValue::Bytes(value.to_vec())));
        self
    }
}

/// A Mapbox Vector Tile, built layer by layer, in protobuf.
#[derive(Default)]
pub(crate) struct TileBuilder {
    bytes: Vec<u8>,
}

fn varint(mut value: u64, out: &mut Vec<u8>) {
    while value >= 0x80 {
        out.push((value as u8) | 0x80);
        value >>= 7;
    }
    out.push(value as u8);
}

fn key(field: u32, wire: u32, out: &mut Vec<u8>) {
    varint(u64::from(field << 3 | wire), out);
}

fn bytes_field(field: u32, bytes: &[u8], out: &mut Vec<u8>) {
    key(field, 2, out);
    varint(bytes.len() as u64, out);
    out.extend_from_slice(bytes);
}

fn packed(field: u32, values: &[u32], out: &mut Vec<u8>) {
    let mut body = Vec::new();
    for &value in values {
        varint(u64::from(value), &mut body);
    }
    bytes_field(field, &body, out);
}

impl TileBuilder {
    pub fn new() -> TileBuilder {
        TileBuilder::default()
    }

    /// The tile with a layer `name` of `features`, its extent 4096.
    pub fn layer(self, name: &str, features: Vec<Feature>) -> TileBuilder {
        self.layer_with_extent(name, 4096, features)
    }

    /// The tile with a layer `name` of `features`, its extent `extent`.
    pub fn layer_with_extent(
        mut self,
        name: &str,
        extent: u32,
        features: Vec<Feature>,
    ) -> TileBuilder {
        let mut layer = Vec::new();
        key(15, 0, &mut layer);
        varint(2, &mut layer);
        bytes_field(1, name.as_bytes(), &mut layer);
        let (mut keys, mut values) = (Vec::<String>::new(), Vec::<Vec<u8>>::new());
        for feature in &features {
            let mut tags = Vec::new();
            for (name, value) in &feature.tags {
                let key_index = keys.iter().position(|k| k == name).unwrap_or_else(|| {
                    keys.push(name.clone());
                    keys.len() - 1
                });
                let mut encoded = Vec::new();
                match value {
                    TagValue::Str(text) => bytes_field(1, text.as_bytes(), &mut encoded),
                    TagValue::Int(n) => {
                        key(4, 0, &mut encoded);
                        varint(*n as u64, &mut encoded);
                    }
                    TagValue::Float(n) => {
                        key(2, 5, &mut encoded);
                        encoded.extend_from_slice(&n.to_le_bytes());
                    }
                    TagValue::Double(n) => {
                        key(3, 1, &mut encoded);
                        encoded.extend_from_slice(&n.to_le_bytes());
                    }
                    TagValue::Bool(b) => {
                        key(7, 0, &mut encoded);
                        varint(u64::from(*b), &mut encoded);
                    }
                    TagValue::Bytes(bytes) => bytes_field(1, bytes, &mut encoded),
                }
                values.push(encoded);
                tags.extend([key_index as u32, values.len() as u32 - 1]);
            }
            let mut body = Vec::new();
            packed(2, feature.raw_tags.as_ref().unwrap_or(&tags), &mut body);
            key(3, 0, &mut body);
            varint(u64::from(feature.kind), &mut body);
            packed(4, &feature.geometry, &mut body);
            bytes_field(2, &body, &mut layer);
        }
        for name in &keys {
            bytes_field(3, name.as_bytes(), &mut layer);
        }
        for value in &values {
            bytes_field(4, value, &mut layer);
        }
        key(5, 0, &mut layer);
        varint(u64::from(extent), &mut layer);
        bytes_field(3, &layer, &mut self.bytes);
        self
    }

    pub fn build(self) -> Vec<u8> {
        self.bytes
    }
}

/// A new empty folder for a test, removed when dropped.
pub(crate) struct TempDir(pub PathBuf);

impl TempDir {
    pub fn new(name: &str) -> TempDir {
        let dir = std::env::temp_dir().join(format!("map-rs-test-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        TempDir(dir)
    }
}

impl Drop for TempDir {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}
