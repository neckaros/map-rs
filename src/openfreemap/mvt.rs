//! A Mapbox Vector Tile (2.1) reader: the protobuf of the tile, its layers, features
//! and values, read in place, and the geometry commands decoded straight into the
//! caller's points.
//!
//! Tiles come from the network or from files on disk: anything may be in them. Every
//! read is checked (a varint past 10 bytes, a field past the end, a command past its
//! data, an index past its table are errors, never panics), buffers grow only with
//! what the data really holds, and a tile is refused past [`MAX_FEATURES`] features,
//! [`MAX_TABLE`] keys and values or [`MAX_VERTICES`] points, counted in every layer
//! (those not drawn too) before anything past them is kept.

/// The most features read in a tile. The busiest tiles of OpenFreeMap hold about
/// 20,000.
pub(crate) const MAX_FEATURES: usize = 200_000;

/// The most keys and values read in a tile, its layers together. The busiest tiles of
/// OpenFreeMap hold about 16,000.
pub(crate) const MAX_TABLE: usize = 200_000;

/// The most points read in a tile (32 MB of them). The busiest tiles of OpenFreeMap
/// hold about 100,000.
pub(crate) const MAX_VERTICES: usize = 2_000_000;

/// Why a tile cannot be read.
pub(crate) type Error = &'static str;

/// A protobuf message being read.
struct Message<'a> {
    data: &'a [u8],
    at: usize,
}

/// How a field is written.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Wire {
    Varint,
    Fixed64,
    Bytes,
    Fixed32,
}

impl<'a> Message<'a> {
    fn new(data: &'a [u8]) -> Message<'a> {
        Message { data, at: 0 }
    }

    fn is_done(&self) -> bool {
        self.at >= self.data.len()
    }

    fn varint(&mut self) -> Result<u64, Error> {
        let mut value = 0u64;
        for shift in 0..10 {
            let byte = *self.data.get(self.at).ok_or("a number is cut short")?;
            self.at += 1;
            if shift == 9 && byte > 1 {
                return Err("a number is too long");
            }
            value |= u64::from(byte & 0x7f) << (7 * shift);
            if byte < 0x80 {
                return Ok(value);
            }
        }
        Err("a number is too long")
    }

    /// The next field's number and how it is written.
    fn field(&mut self) -> Result<(u64, Wire), Error> {
        let key = self.varint()?;
        let wire = match key & 7 {
            0 => Wire::Varint,
            1 => Wire::Fixed64,
            2 => Wire::Bytes,
            5 => Wire::Fixed32,
            _ => return Err("a field of an unknown kind"),
        };
        Ok((key >> 3, wire))
    }

    fn take(&mut self, len: usize) -> Result<&'a [u8], Error> {
        let end = self
            .at
            .checked_add(len)
            .filter(|&end| end <= self.data.len())
            .ok_or("a field goes past the end")?;
        let bytes = &self.data[self.at..end];
        self.at = end;
        Ok(bytes)
    }

    fn bytes(&mut self) -> Result<&'a [u8], Error> {
        let len = usize::try_from(self.varint()?).map_err(|_| "a field goes past the end")?;
        self.take(len)
    }

    fn fixed32(&mut self) -> Result<[u8; 4], Error> {
        let mut out = [0; 4];
        out.copy_from_slice(self.take(4)?);
        Ok(out)
    }

    fn fixed64(&mut self) -> Result<[u8; 8], Error> {
        let mut out = [0; 8];
        out.copy_from_slice(self.take(8)?);
        Ok(out)
    }

    fn skip(&mut self, wire: Wire) -> Result<(), Error> {
        match wire {
            Wire::Varint => self.varint().map(drop),
            Wire::Fixed64 => self.take(8).map(drop),
            Wire::Bytes => self.bytes().map(drop),
            Wire::Fixed32 => self.take(4).map(drop),
        }
    }

    /// A field written as a `u32` varint.
    fn u32(&mut self) -> Result<u32, Error> {
        u32::try_from(self.varint()?).map_err(|_| "a number is too large")
    }
}

/// What a tile has used of its budgets so far, its layers together.
#[derive(Default)]
struct Budget {
    features: usize,
    table: usize,
}

impl Budget {
    /// Counts one more feature: an error past [`MAX_FEATURES`].
    fn feature(&mut self) -> Result<(), Error> {
        if self.features >= MAX_FEATURES {
            return Err("the tile has too many features");
        }
        self.features += 1;
        Ok(())
    }

    /// Counts one more key or value: an error past [`MAX_TABLE`].
    fn entry(&mut self) -> Result<(), Error> {
        if self.table >= MAX_TABLE {
            return Err("the tile has too many keys and values");
        }
        self.table += 1;
        Ok(())
    }
}

/// The layers of a tile, each read when asked; the tile's budgets of features, keys and
/// values are counted in each one read.
pub(crate) fn layers(tile: &[u8]) -> impl Iterator<Item = Result<Layer<'_>, Error>> {
    let mut message = Message::new(tile);
    let mut budget = Budget::default();
    std::iter::from_fn(move || {
        while !message.is_done() {
            let found = (|| {
                let (field, wire) = message.field()?;
                if field == 3 && wire == Wire::Bytes {
                    return Layer::read(message.bytes()?, &mut budget).map(Some);
                }
                message.skip(wire)?;
                Ok(None)
            })();
            match found {
                Ok(None) => continue,
                Ok(Some(layer)) => return Some(Ok(layer)),
                Err(error) => {
                    // Nothing more is read after an error.
                    message.at = message.data.len();
                    return Some(Err(error));
                }
            }
        }
        None
    })
}

/// A value of a layer's table.
#[derive(Debug, Clone, Copy, PartialEq)]
pub(crate) enum Value<'a> {
    Str(&'a str),
    Number(f64),
    /// A text not in UTF-8, or no value.
    Other,
}

/// A layer: its name, its extent, its tables, and its features still unread.
pub(crate) struct Layer<'a> {
    pub name: &'a str,
    /// The units of the tile's width.
    pub extent: u32,
    keys: Vec<&'a str>,
    values: Vec<Value<'a>>,
    features: Vec<&'a [u8]>,
}

impl<'a> Layer<'a> {
    /// Reads a layer, counting its features, keys and values in `budget` before
    /// keeping each.
    fn read(data: &'a [u8], budget: &mut Budget) -> Result<Layer<'a>, Error> {
        let mut message = Message::new(data);
        let mut layer = Layer {
            name: "",
            extent: 4096,
            keys: Vec::new(),
            values: Vec::new(),
            features: Vec::new(),
        };
        while !message.is_done() {
            match message.field()? {
                (1, Wire::Bytes) => {
                    layer.name =
                        std::str::from_utf8(message.bytes()?).map_err(|_| "a layer's name")?;
                }
                (2, Wire::Bytes) => {
                    budget.feature()?;
                    layer.features.push(message.bytes()?);
                }
                (3, Wire::Bytes) => {
                    budget.entry()?;
                    // A key not in UTF-8 matches no name looked for.
                    layer
                        .keys
                        .push(std::str::from_utf8(message.bytes()?).unwrap_or(""));
                }
                (4, Wire::Bytes) => {
                    budget.entry()?;
                    layer.values.push(read_value(message.bytes()?)?);
                }
                (5, Wire::Varint) => layer.extent = message.u32()?,
                (15, Wire::Varint) => match message.varint()? {
                    1 | 2 => {}
                    _ => return Err("a layer of an unknown version"),
                },
                (_, wire) => message.skip(wire)?,
            }
        }
        Ok(layer)
    }

    /// Its features, each read when asked.
    pub fn features(&self) -> impl Iterator<Item = Result<Feature<'a>, Error>> + '_ {
        self.features.iter().map(|&data| Feature::read(data))
    }

    /// The value of the property `key` of `feature`; `None` when it has none.
    pub fn property(&self, feature: &Feature, key: &str) -> Result<Option<Value<'a>>, Error> {
        for pair in feature.tags.chunks(2) {
            let &[k, v] = pair else {
                return Err("a feature's tags are odd");
            };
            let name = self.keys.get(k as usize).ok_or("a tag's key is missing")?;
            if *name == key {
                let value = self
                    .values
                    .get(v as usize)
                    .ok_or("a tag's value is missing")?;
                return Ok(Some(*value));
            }
        }
        Ok(None)
    }
}

fn read_value(data: &[u8]) -> Result<Value<'_>, Error> {
    let mut message = Message::new(data);
    let mut value = Value::Other;
    while !message.is_done() {
        value = match message.field()? {
            (1, Wire::Bytes) => {
                std::str::from_utf8(message.bytes()?).map_or(Value::Other, Value::Str)
            }
            (2, Wire::Fixed32) => Value::Number(f64::from(f32::from_le_bytes(message.fixed32()?))),
            (3, Wire::Fixed64) => Value::Number(f64::from_le_bytes(message.fixed64()?)),
            (4, Wire::Varint) => Value::Number(message.varint()? as i64 as f64),
            (5, Wire::Varint) => Value::Number(message.varint()? as f64),
            (6, Wire::Varint) => {
                let n = message.varint()?;
                Value::Number(((n >> 1) as i64 ^ -((n & 1) as i64)) as f64)
            }
            (7, Wire::Varint) => Value::Number(if message.varint()? == 0 { 0. } else { 1. }),
            (_, wire) => {
                message.skip(wire)?;
                continue;
            }
        };
    }
    Ok(value)
}

/// What a feature's geometry is.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum GeomType {
    Unknown,
    Point,
    Line,
    Polygon,
}

/// A feature: its kind, its tags, and its geometry still undecoded.
pub(crate) struct Feature<'a> {
    pub kind: GeomType,
    tags: Vec<u32>,
    geometry: &'a [u8],
}

impl<'a> Feature<'a> {
    fn read(data: &'a [u8]) -> Result<Feature<'a>, Error> {
        let mut message = Message::new(data);
        let mut feature = Feature {
            kind: GeomType::Unknown,
            tags: Vec::new(),
            geometry: &[],
        };
        while !message.is_done() {
            match message.field()? {
                (2, Wire::Bytes) => {
                    let mut packed = Message::new(message.bytes()?);
                    while !packed.is_done() {
                        feature.tags.push(packed.u32()?);
                    }
                }
                (2, Wire::Varint) => feature.tags.push(message.u32()?),
                (3, Wire::Varint) => {
                    feature.kind = match message.varint()? {
                        1 => GeomType::Point,
                        2 => GeomType::Line,
                        3 => GeomType::Polygon,
                        _ => GeomType::Unknown,
                    };
                }
                (4, Wire::Bytes) => feature.geometry = message.bytes()?,
                (_, wire) => message.skip(wire)?,
            }
        }
        Ok(feature)
    }

    /// Decodes its geometry, a line or a polygon, into rings of points (`point` makes
    /// each from the tile's units): a polygon's rings as written (holes turning the
    /// other way), or a line's parts. Parts of fewer than two points are left out.
    /// `vertices` counts the points read in the tile, and refuses past
    /// [`MAX_VERTICES`].
    pub fn rings<P>(
        &self,
        point: impl Fn(i64, i64) -> P,
        vertices: &mut usize,
    ) -> Result<Vec<Vec<P>>, Error> {
        let mut data = Message::new(self.geometry);
        let mut rings: Vec<Vec<P>> = Vec::new();
        let (mut x, mut y) = (0i64, 0i64);
        while !data.is_done() {
            let command = data.u32()?;
            let (id, count) = (command & 7, command >> 3);
            match id {
                1 | 2 => {
                    // Each point takes two numbers of a byte at least.
                    if (count as usize).saturating_mul(2) > self.geometry.len() - data.at {
                        return Err("a command goes past its data");
                    }
                    if id == 1 {
                        if count != 1 {
                            return Err("a move to more than one point");
                        }
                        // A part too short to draw is reused, not kept.
                        match rings.last_mut() {
                            Some(last) if last.len() < 2 => last.clear(),
                            _ => rings.push(Vec::new()),
                        }
                    }
                    let ring = rings.last_mut().ok_or("a line before any move")?;
                    for _ in 0..count {
                        *vertices += 1;
                        if *vertices > MAX_VERTICES {
                            return Err("the tile has too many points");
                        }
                        x += zigzag(data.u32()?);
                        y += zigzag(data.u32()?);
                        ring.push(point(x, y));
                    }
                }
                7 => {
                    if rings.last().is_none_or(Vec::is_empty) {
                        return Err("a close before any move");
                    }
                }
                _ => return Err("an unknown command"),
            }
        }
        if rings.last().is_some_and(|last| last.len() < 2) {
            rings.pop();
        }
        Ok(rings)
    }
}

impl Feature<'_> {
    /// The first point of its geometry, a point (or the first of several): `None`
    /// when it has none.
    pub fn first_point(&self) -> Result<Option<(i64, i64)>, Error> {
        let mut data = Message::new(self.geometry);
        if data.is_done() {
            return Ok(None);
        }
        let command = data.u32()?;
        if command & 7 != 1 || command >> 3 == 0 {
            return Err("a point that is not a move");
        }
        let x = zigzag(data.u32()?);
        let y = zigzag(data.u32()?);
        Ok(Some((x, y)))
    }
}

fn zigzag(value: u32) -> i64 {
    i64::from((value >> 1) as i32 ^ -((value & 1) as i32))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::openfreemap::testing::{Feature as F, TileBuilder};

    /// How many rings the tile's features hold.
    fn all_rings(tile: &[u8]) -> Result<usize, Error> {
        let mut out = 0;
        let mut vertices = 0;
        for layer in layers(tile) {
            let layer = layer?;
            for feature in layer.features() {
                out += feature?.rings(|x, y| (x, y), &mut vertices)?.len();
            }
        }
        Ok(out)
    }

    #[test]
    fn layers_features_and_properties_are_read() {
        let tile = TileBuilder::new()
            .layer(
                "roads",
                vec![
                    F::line(&[(1, 2), (3, 5)])
                        .tag("class", "motorway")
                        .int("level", -3),
                    F::polygon(&[(0, 0), (4, 0), (4, 4)]),
                ],
            )
            .layer("empty", Vec::new())
            .build();
        let layers: Vec<_> = layers(&tile).collect::<Result<_, _>>().unwrap();
        assert_eq!(layers.len(), 2);
        assert_eq!((layers[0].name, layers[0].extent), ("roads", 4096));
        let features: Vec<_> = layers[0].features().collect::<Result<_, _>>().unwrap();
        assert_eq!(features[0].kind, GeomType::Line);
        assert_eq!(features[1].kind, GeomType::Polygon);
        let layer = &layers[0];
        assert_eq!(
            layer.property(&features[0], "class"),
            Ok(Some(Value::Str("motorway")))
        );
        assert_eq!(
            layer.property(&features[0], "level"),
            Ok(Some(Value::Number(-3.)))
        );
        assert_eq!(layer.property(&features[0], "none"), Ok(None));
        let mut vertices = 0;
        let rings = features[0].rings(|x, y| (x, y), &mut vertices).unwrap();
        assert_eq!(rings, [vec![(1, 2), (3, 5)]]);
        let rings = features[1].rings(|x, y| (x, y), &mut vertices).unwrap();
        assert_eq!(rings, [vec![(0, 0), (4, 0), (4, 4)]]);
        assert_eq!(vertices, 5);
    }

    /// A feature's geometry of raw commands.
    fn geometry_tile(commands: &[u32]) -> Vec<u8> {
        TileBuilder::new()
            .layer("x", vec![F::raw(3, commands.to_vec())])
            .build()
    }

    #[test]
    fn many_short_parts_take_memory_by_what_they_hold() {
        // 100,000 parts of one point each, closed: none drawn, none kept.
        let mut commands = Vec::new();
        for _ in 0..100_000 {
            commands.extend([9, 2, 2, 15]);
        }
        let tile = geometry_tile(&commands);
        let mut vertices = 0;
        let layer = layers(&tile).next().unwrap().unwrap();
        let feature = layer.features().next().unwrap().unwrap();
        let rings = feature.rings(|x, y| (x, y), &mut vertices).unwrap();
        assert!(rings.is_empty());
        assert_eq!(vertices, 100_000);
        // 10,000 triangles: each ring holds its three points, no more than it grew to.
        let mut commands = Vec::new();
        for _ in 0..10_000 {
            commands.extend([9, 2, 2, 18, 2, 0, 0, 2, 15]);
        }
        let tile = geometry_tile(&commands);
        let layer = layers(&tile).next().unwrap().unwrap();
        let feature = layer.features().next().unwrap().unwrap();
        let rings = feature.rings(|x, y| (x, y), &mut 0).unwrap();
        assert_eq!(rings.len(), 10_000);
        let capacity: usize = rings.iter().map(Vec::capacity).sum();
        assert!(capacity <= 4 * 10_000, "{capacity}");
    }

    #[test]
    fn a_tile_past_its_budget_is_refused() {
        let tile = geometry_tile(&[9, 0, 0, 10, 2, 2]);
        let layer = layers(&tile).next().unwrap().unwrap();
        let feature = layer.features().next().unwrap().unwrap();
        let mut vertices = MAX_VERTICES - 1;
        assert!(feature.rings(|x, y| (x, y), &mut vertices).is_err());
    }

    /// A tile of `layers` layers named `name`, each of `fields` copies of `field`
    /// (a field of a layer, written whole).
    fn tile_of(name: &str, layers: usize, field: &[u8], fields: usize) -> Vec<u8> {
        fn varint(mut value: usize, out: &mut Vec<u8>) {
            while value >= 0x80 {
                out.push((value as u8 & 0x7f) | 0x80);
                value >>= 7;
            }
            out.push(value as u8);
        }
        let mut layer = vec![0x0a, name.len() as u8];
        layer.extend_from_slice(name.as_bytes());
        layer.extend_from_slice(&[0x78, 0x02]);
        for _ in 0..fields {
            layer.extend_from_slice(field);
        }
        let mut tile = Vec::new();
        for _ in 0..layers {
            tile.push(0x1a);
            varint(layer.len(), &mut tile);
            tile.extend_from_slice(&layer);
        }
        tile
    }

    /// Reads every layer of `tile`: how many features they hold.
    fn count_features(tile: &[u8]) -> Result<usize, Error> {
        layers(tile).try_fold(0, |count, layer| Ok(count + layer?.features.len()))
    }

    #[test]
    fn features_keys_and_values_past_the_budget_are_refused_while_read() {
        const EMPTY_FEATURE: [u8; 2] = [0x12, 0x00];
        const EMPTY_KEY: [u8; 2] = [0x1a, 0x00];
        const EMPTY_VALUE: [u8; 2] = [0x22, 0x00];
        // Up to the budget: read.
        let full = tile_of("unused", 1, &EMPTY_FEATURE, MAX_FEATURES);
        assert_eq!(count_features(&full), Ok(MAX_FEATURES));
        // One more, in a layer never drawn: refused.
        let over = tile_of("unused", 1, &EMPTY_FEATURE, MAX_FEATURES + 1);
        assert!(count_features(&over).is_err());
        let id = crate::tiles::TileId::new(0, 0, 0).unwrap();
        assert!(crate::openfreemap::decode::decode(&full, id, None).is_ok());
        assert!(crate::openfreemap::decode::decode(&over, id, None).is_err());
        // Counted across layers.
        let split = tile_of("unused", 2, &EMPTY_FEATURE, MAX_FEATURES / 2 + 1);
        assert!(count_features(&split).is_err());
        // Keys and values, together.
        let table = tile_of("unused", 2, &EMPTY_KEY, MAX_TABLE / 2);
        assert!(count_features(&table).is_ok());
        let mut over = tile_of("unused", 2, &EMPTY_KEY, MAX_TABLE / 2);
        over.extend(tile_of("unused", 1, &EMPTY_VALUE, 1));
        assert!(count_features(&over).is_err());
    }

    #[test]
    fn broken_data_is_an_error_never_a_panic() {
        // A number of 11 bytes; a field longer than the tile; a field of a kind
        // unknown; a command claiming more points than its data; a line before a
        // move; a close before a move; an unknown command; a tag past the table.
        for tile in [
            vec![
                0x1a, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0x01,
            ],
            vec![0x1a, 0x7f, 0x00],
            vec![0x1b],
        ] {
            assert!(all_rings(&tile).is_err(), "{tile:?}");
        }
        for commands in [
            &[9, 0, 0, (1000 << 3) | 2][..],
            &[10, 2, 2],
            &[15],
            &[9, 0, 0, 3],
            &[17, 0, 0, 2, 2],
        ] {
            assert!(all_rings(&geometry_tile(commands)).is_err(), "{commands:?}");
        }
        let tile = TileBuilder::new()
            .layer(
                "x",
                vec![F::raw(2, vec![9, 0, 0, 10, 2, 2]).raw_tags(vec![0, 9])],
            )
            .build();
        let layer = layers(&tile).next().unwrap().unwrap();
        let feature = layer.features().next().unwrap().unwrap();
        assert!(layer.property(&feature, "anything").is_err());
        // Every cut of a real tile reads or fails, without panicking.
        let tile = TileBuilder::new()
            .layer(
                "roads",
                vec![
                    F::line(&[(1, 2), (3, 5), (8, 13)]).tag("class", "minor"),
                    F::polygon_with_hole(&[(0, 0), (9, 0), (9, 9)], &[(1, 1), (1, 2), (2, 2)]),
                ],
            )
            .build();
        assert_eq!(all_rings(&tile), Ok(3));
        for len in 0..tile.len() {
            let _ = all_rings(&tile[..len]);
        }
    }
}
