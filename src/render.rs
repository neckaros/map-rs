//! Drawing tiles to RGBA pixels, with [`tiny_skia`].
//!
//! A [`TileRequest`] says which tile, how many pixels wide (256 times the screen's
//! scale, so the map stays sharp on a HiDPI screen) and in which [`Style`]: the
//! colours the app gives from its theme. A [`TileImage`] is what comes back, with a
//! padding of map around the tile if asked ([`TileRequest::with_padding`]), for an app
//! that shows tiles scaled on a GPU.
//!
//! Only the shapes a tile shows are drawn: a shape outside the tile is skipped, as is
//! one smaller than a pixel, a point closer than a pixel to the last one kept, and the
//! points of a line that wander outside the tile.

use std::hash::{Hash, Hasher};

use crate::labels::TilePlaces;
use crate::tiles::{Attribution, TileId};

mod painter;

/// The widest tile image drawn, in pixels, padding included: 16 times 256. A larger
/// request fails.
pub const MAX_TILE_SIZE: u32 = 4096;

/// The widest padding of a tile image, in pixels: see [`TileRequest::with_padding`].
pub const MAX_PADDING: u32 = 64;

#[cfg(feature = "openfreemap")]
pub(crate) use painter::FillRule;
#[cfg(any(feature = "natural_earth", feature = "openfreemap"))]
pub(crate) use painter::{Shape, TilePainter};

/// A colour, red, green, blue and alpha from 0 to 255 (not premultiplied).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct Color([u8; 4]);

impl Color {
    /// An opaque colour.
    pub const fn rgb(r: u8, g: u8, b: u8) -> Color {
        Color([r, g, b, 255])
    }

    /// A colour with its alpha: 0 transparent, 255 opaque.
    pub const fn rgba(r: u8, g: u8, b: u8, a: u8) -> Color {
        Color([r, g, b, a])
    }

    /// Red, green, blue and alpha.
    pub const fn to_rgba(self) -> [u8; 4] {
        self.0
    }

    /// This colour moved toward `other` by `share`, from 0 (this one) to 1 (`other`),
    /// alpha included.
    ///
    /// ```
    /// use map_rs::render::Color;
    ///
    /// let grey = Color::rgb(0, 0, 0).mix(Color::rgb(255, 255, 255), 0.5);
    /// assert_eq!(grey, Color::rgb(128, 128, 128));
    /// ```
    pub fn mix(self, other: Color, share: f32) -> Color {
        let share = if share.is_nan() {
            0.
        } else {
            share.clamp(0., 1.)
        };
        let mut out = [0; 4];
        for (i, channel) in out.iter_mut().enumerate() {
            let (a, b) = (f32::from(self.0[i]), f32::from(other.0[i]));
            *channel = (a + (b - a) * share).round() as u8;
        }
        Color(out)
    }
}

/// The colours of the map, from the app's theme: the crate never picks them.
///
/// Natural Earth draws the sea, the land and the borders. The vector tiles of
/// OpenFreeMap (the `openfreemap` feature) draw more: water, green areas (parks,
/// woods), buildings, roads by [`RoadClass`] and regional borders. Each of those
/// colours derives from the sea, land and border colours unless the app sets it, so a
/// dark theme stays dark: water is the sea, roads and buildings are mixes of the land
/// and the borders, green is the land with a touch of green.
///
/// ```
/// use map_rs::render::{Color, RoadClass, Style};
///
/// let dark = Style::default()
///     .with_sea(Color::rgb(24, 28, 36))
///     .with_land(Color::rgb(44, 48, 56))
///     .with_border(Color::rgb(90, 94, 104));
/// assert_eq!(dark.land(), Color::rgb(44, 48, 56));
/// // Derived until set.
/// assert_eq!(dark.water(), Color::rgb(24, 28, 36));
/// let dark = dark.with_road(RoadClass::Motorway, Color::rgb(120, 110, 90));
/// assert_eq!(dark.road(RoadClass::Motorway), Color::rgb(120, 110, 90));
/// ```
#[derive(Debug, Clone, Copy)]
pub struct Style {
    sea: Color,
    land: Color,
    border: Color,
    border_width: f32,
    water: Option<Color>,
    green: Option<Color>,
    building: Option<Color>,
    region_border: Option<Color>,
    roads: [Option<Color>; RoadClass::COUNT],
}

impl Default for Style {
    /// Light greys, with borders of 0.75 pixel.
    fn default() -> Self {
        Style {
            sea: Color::rgb(226, 230, 236),
            land: Color::rgb(250, 250, 250),
            border: Color::rgb(200, 204, 210),
            border_width: 0.75,
            water: None,
            green: None,
            building: None,
            region_border: None,
            roads: [None; RoadClass::COUNT],
        }
    }
}

/// The tint mixed into the land for green areas.
const GREEN_TINT: Color = Color::rgb(120, 170, 110);

impl Style {
    /// The style with this sea colour: the background of every Natural Earth tile.
    pub fn with_sea(mut self, color: Color) -> Style {
        self.sea = color;
        self
    }

    /// The style with this land colour: the background of every vector tile.
    pub fn with_land(mut self, color: Color) -> Style {
        self.land = color;
        self
    }

    /// The style with this colour for the borders between countries.
    pub fn with_border(mut self, color: Color) -> Style {
        self.border = color;
        self
    }

    /// The style with borders this wide, in pixels of a tile shown at its own size
    /// (they grow with the screen's scale). Negative widths count as 0; a width that
    /// is not a number, or infinite, is ignored.
    pub fn with_border_width(mut self, width: f32) -> Style {
        if width.is_finite() {
            self.border_width = width.max(0.);
        }
        self
    }

    /// The style with this colour for water in vector tiles: seas, lakes, rivers.
    /// Unset, it is the sea's.
    pub fn with_water(mut self, color: Color) -> Style {
        self.water = Some(color);
        self
    }

    /// The style with this colour for green areas in vector tiles: parks, gardens,
    /// sports grounds, cemeteries; woods, wetlands and meadows take half of it, mixed
    /// with the land. Unset, it is the land with a touch of green.
    pub fn with_green(mut self, color: Color) -> Style {
        self.green = Some(color);
        self
    }

    /// The style with this colour for buildings in vector tiles. Unset, it is the land
    /// mixed with a quarter of the borders' colour.
    pub fn with_building(mut self, color: Color) -> Style {
        self.building = Some(color);
        self
    }

    /// The style with this colour for the borders of regions (states, provinces) in
    /// vector tiles. Unset, it is the land mixed with 60% of the borders' colour.
    pub fn with_region_border(mut self, color: Color) -> Style {
        self.region_border = Some(color);
        self
    }

    /// The style with this colour for the roads of `class` in vector tiles. Unset, it
    /// is the land mixed with the borders' colour, more of it for larger roads.
    pub fn with_road(mut self, class: RoadClass, color: Color) -> Style {
        self.roads[class as usize] = Some(color);
        self
    }

    /// The sea's colour.
    pub fn sea(&self) -> Color {
        self.sea
    }

    /// The land's colour.
    pub fn land(&self) -> Color {
        self.land
    }

    /// The borders' colour.
    pub fn border(&self) -> Color {
        self.border
    }

    /// The borders' width, in pixels of a tile shown at its own size.
    pub fn border_width(&self) -> f32 {
        self.border_width
    }

    /// The colour of water in vector tiles.
    pub fn water(&self) -> Color {
        self.water.unwrap_or(self.sea)
    }

    /// The colour of green areas in vector tiles.
    pub fn green(&self) -> Color {
        self.green
            .unwrap_or_else(|| self.land.mix(GREEN_TINT, 0.12))
    }

    /// The colour of buildings in vector tiles.
    pub fn building(&self) -> Color {
        self.building
            .unwrap_or_else(|| self.land.mix(self.border, 0.25))
    }

    /// The colour of regional borders in vector tiles.
    pub fn region_border(&self) -> Color {
        self.region_border
            .unwrap_or_else(|| self.land.mix(self.border, 0.6))
    }

    /// The colour of the roads of `class` in vector tiles.
    pub fn road(&self, class: RoadClass) -> Color {
        self.roads[class as usize].unwrap_or_else(|| {
            let share = match class {
                RoadClass::Motorway => 0.95,
                RoadClass::Primary => 0.8,
                RoadClass::Secondary => 0.65,
                RoadClass::Minor => 0.5,
                RoadClass::Path => 0.4,
                RoadClass::Rail => 0.55,
            };
            self.land.mix(self.border, share)
        })
    }
}

impl PartialEq for Style {
    fn eq(&self, other: &Self) -> bool {
        self.sea == other.sea
            && self.land == other.land
            && self.border == other.border
            && self.border_width.to_bits() == other.border_width.to_bits()
            && self.water == other.water
            && self.green == other.green
            && self.building == other.building
            && self.region_border == other.region_border
            && self.roads == other.roads
    }
}

impl Eq for Style {}

impl Hash for Style {
    fn hash<H: Hasher>(&self, state: &mut H) {
        self.sea.hash(state);
        self.land.hash(state);
        self.border.hash(state);
        self.border_width.to_bits().hash(state);
        self.water.hash(state);
        self.green.hash(state);
        self.building.hash(state);
        self.region_border.hash(state);
        self.roads.hash(state);
    }
}

/// The kinds of roads a vector tile draws, each in its colour
/// ([`Style::with_road`]) and at a width growing with the zoom.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
#[non_exhaustive]
pub enum RoadClass {
    /// Motorways and trunk roads.
    Motorway,
    /// Primary roads.
    Primary,
    /// Secondary and tertiary roads.
    Secondary,
    /// Streets, service roads and tracks.
    Minor,
    /// Footways, cycleways, paths and pedestrian streets.
    Path,
    /// Railways.
    Rail,
}

impl RoadClass {
    /// How many classes there are.
    const COUNT: usize = 6;

    /// Every class, the least first: the order they are drawn in, larger roads on top.
    pub const ALL: [RoadClass; RoadClass::COUNT] = [
        RoadClass::Path,
        RoadClass::Rail,
        RoadClass::Minor,
        RoadClass::Secondary,
        RoadClass::Primary,
        RoadClass::Motorway,
    ];
}

/// A tile to draw: which one, its width and height in pixels, its padding and its
/// style. It is a good key for a cache of tile images.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct TileRequest {
    id: TileId,
    size: u32,
    padding: u32,
    style: Style,
}

impl TileRequest {
    /// The tile `id`, `size` pixels wide and tall (`256 × the screen's scale`, at
    /// most [`MAX_TILE_SIZE`]), in the default style.
    pub fn new(id: TileId, size: u32) -> TileRequest {
        TileRequest {
            id,
            size,
            padding: 0,
            style: Style::default(),
        }
    }

    /// The request with `padding` pixels of map around the tile, on every side (at
    /// most [`MAX_PADDING`]; 0 unless set): the image is
    /// [`image_size`](TileRequest::image_size) pixels wide and tall, the tile itself
    /// from `padding` to `padding + size` on both axes.
    ///
    /// For an app that shows tiles scaled on a GPU: a texture's linear filter reads
    /// half a texel past the edge of what it draws, and without padding it blends
    /// in whatever sits beside the image (another image of an atlas, or nothing),
    /// leaving thin lines between tiles. Draw the image `padding` pixels larger on
    /// every side (scaled as the tile is), clipped to the tile's own bounds: the
    /// filter then reads more of the map. One or two pixels are enough.
    ///
    /// The padding is drawn as the tile is, from the same data: Natural Earth's is
    /// the map around the tile. OpenFreeMap draws it from the data of the tile it
    /// draws from, which reaches a little past that tile (its buffer); past that (a
    /// padding wider than the buffer, at the edge of an overzoomed tile's data) it
    /// may be the land's or the sea's colour.
    pub fn with_padding(mut self, padding: u32) -> TileRequest {
        self.padding = padding.min(MAX_PADDING);
        self
    }

    /// The request in another style.
    pub fn with_style(mut self, style: Style) -> TileRequest {
        self.style = style;
        self
    }

    /// The tile.
    pub fn id(&self) -> TileId {
        self.id
    }

    /// Its width and height in pixels: the tile's, without its padding.
    pub fn size(&self) -> u32 {
        self.size
    }

    /// Pixels of map around the tile, on every side: see
    /// [`with_padding`](TileRequest::with_padding).
    pub fn padding(&self) -> u32 {
        self.padding
    }

    /// The width and height of its image: `size + 2 * padding`. A
    /// [`TileSource`](crate::tiles::TileSource) of one's own returns an image of
    /// that size.
    pub fn image_size(&self) -> u32 {
        self.size.saturating_add(self.padding * 2)
    }

    /// Its style.
    pub fn style(&self) -> &Style {
        &self.style
    }
}

/// A drawn tile: `width × height` pixels, 4 bytes each, row after row from the top.
#[derive(Clone, PartialEq, Eq)]
pub struct TileImage {
    width: u32,
    height: u32,
    pixels: Vec<u8>,
    stand_in: bool,
    attribution: Option<Attribution>,
    places: Option<TilePlaces>,
}

impl std::fmt::Debug for TileImage {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("TileImage")
            .field("width", &self.width)
            .field("height", &self.height)
            .field("stand_in", &self.stand_in)
            .field("attribution", &self.attribution)
            .field("places", &self.places.as_ref().map(|p| p.places().len()))
            .finish_non_exhaustive()
    }
}

impl TileImage {
    /// An image of `width × height` pixels, `rgba` holding red, green, blue and alpha
    /// (not premultiplied) for each, row after row from the top: what a
    /// [`TileSource`](crate::tiles::TileSource) of one's own returns. `None` when
    /// `rgba` is not 4 bytes per pixel, or the image is empty.
    pub fn from_rgba(width: u32, height: u32, rgba: Vec<u8>) -> Option<TileImage> {
        let len = (width as usize)
            .checked_mul(height as usize)?
            .checked_mul(4)?;
        (len > 0 && rgba.len() == len).then_some(TileImage {
            width,
            height,
            pixels: rgba,
            stand_in: false,
            attribution: None,
            places: None,
        })
    }

    /// The image with the places of its tile, as data: names the app writes over the
    /// map (see [`labels::merge`](crate::labels::merge)). A stand-in keeps none: on
    /// one, this changes nothing.
    pub fn with_places(mut self, places: TilePlaces) -> TileImage {
        if !self.stand_in {
            self.places = Some(places);
        }
        self
    }

    /// The places of its tile, inside its own area, when its source gives them
    /// (OpenFreeMap does, Natural Earth does not: its names are
    /// `natural_earth::places`); `None` for a stand-in. Read them before the pixels
    /// are taken ([`into_rgba`](TileImage::into_rgba),
    /// [`into_bgra`](TileImage::into_bgra)), or take them
    /// ([`take_places`](TileImage::take_places)), and hand those of the tiles shown to
    /// [`labels::merge`](crate::labels::merge).
    pub fn places(&self) -> Option<&TilePlaces> {
        self.places.as_ref()
    }

    /// Takes its places out (see [`TileImage::places`]), leaving none.
    pub fn take_places(&mut self) -> Option<TilePlaces> {
        self.places.take()
    }

    /// The image with the credit its source asks to show while it is on screen.
    pub fn with_attribution(mut self, attribution: Attribution) -> TileImage {
        self.attribution = Some(attribution);
        self
    }

    /// The credit to show while this image is on screen: the source that drew it asks
    /// for it (OpenFreeMap does, Natural Earth does not). An app shows each different
    /// credit of the tiles on screen once.
    pub fn attribution(&self) -> Option<Attribution> {
        self.attribution
    }

    /// The image marked as a stand-in: drawn by another source than the one asked,
    /// which could not give the tile for now (offline, say). Show it, but ask for the
    /// tile again later rather than keeping it for good. A [`Fallback`] marks the
    /// images its second source draws for that reason. A stand-in gives no places.
    ///
    /// [`Fallback`]: crate::tiles::Fallback
    pub fn into_stand_in(mut self) -> TileImage {
        self.stand_in = true;
        self.places = None;
        self
    }

    /// Whether it stands in for a tile that could not be drawn for now: see
    /// [`TileImage::into_stand_in`].
    pub fn is_stand_in(&self) -> bool {
        self.stand_in
    }

    /// Its width in pixels.
    pub fn width(&self) -> u32 {
        self.width
    }

    /// Its height in pixels.
    pub fn height(&self) -> u32 {
        self.height
    }

    /// Its pixels, red, green, blue and alpha (not premultiplied).
    pub fn rgba(&self) -> &[u8] {
        &self.pixels
    }

    /// The colour of the pixel at `x`, `y`; `None` outside the image.
    pub fn pixel(&self, x: u32, y: u32) -> Option<Color> {
        if x >= self.width || y >= self.height {
            return None;
        }
        let at = (y as usize * self.width as usize + x as usize) * 4;
        let pixel = self.pixels.get(at..at + 4)?;
        Some(Color::rgba(pixel[0], pixel[1], pixel[2], pixel[3]))
    }

    /// Its pixels, red, green, blue and alpha (not premultiplied).
    pub fn into_rgba(self) -> Vec<u8> {
        self.pixels
    }

    /// Its pixels, blue, green, red and alpha (not premultiplied): the order many GPU
    /// textures take.
    pub fn into_bgra(mut self) -> Vec<u8> {
        for pixel in self.pixels.as_chunks_mut::<4>().0 {
            pixel.swap(0, 2);
        }
        self.pixels
    }

    /// A tile of one colour.
    #[cfg(test)]
    pub(crate) fn filled(size: u32, color: Color) -> TileImage {
        let pixels = color
            .to_rgba()
            .into_iter()
            .cycle()
            .take(size as usize * size as usize * 4)
            .collect();
        Self::from_rgba(size, size, pixels).unwrap()
    }
}

/// How far a padded tile is from the tile and its neighbours, in the largest
/// difference of a channel: its inside against the tile drawn without padding, and
/// its padding against the edges of the tiles around it (those in the world). Every
/// pixel counts, those on the edge of an image too.
#[cfg(all(test, any(feature = "natural_earth", feature = "openfreemap")))]
pub(crate) fn padding_differences(
    request: TileRequest,
    padding: u32,
    render: impl Fn(&TileRequest) -> TileImage,
) -> (u8, u8) {
    let (size, p) = (request.size, padding);
    let padded = render(&request.with_padding(p));
    assert_eq!(
        (padded.width(), padded.height()),
        (size + 2 * p, size + 2 * p)
    );
    let plain = render(&request);
    let difference = |a: &TileImage,
                      (ax, ay): (u32, u32),
                      b: &TileImage,
                      (bx, by): (u32, u32),
                      (w, h): (u32, u32)| {
        let mut most = 0;
        for y in 0..h {
            for x in 0..w {
                let (Some(one), Some(other)) = (a.pixel(ax + x, ay + y), b.pixel(bx + x, by + y))
                else {
                    panic!("outside an image");
                };
                for (c, d) in one.to_rgba().into_iter().zip(other.to_rgba()) {
                    most = most.max(c.abs_diff(d));
                }
            }
        }
        most
    };
    let inside = difference(&padded, (p, p), &plain, (0, 0), (size, size));
    let id = request.id;
    let mut edges = 0;
    for (dx, dy) in [(-1, 0), (1, 0), (0, -1), (0, 1)] {
        let neighbour = id
            .x()
            .checked_add_signed(dx)
            .zip(id.y().checked_add_signed(dy))
            .and_then(|(x, y)| TileId::new(id.zoom(), x, y));
        let Some(neighbour) = neighbour else {
            continue;
        };
        let beside = render(&TileRequest {
            id: neighbour,
            ..request
        });
        // The padding on that side against the strip of the neighbour it shows.
        let (at, from, area) = match (dx, dy) {
            (-1, _) => ((0, p), (size - p, 0), (p, size)),
            (1, _) => ((p + size, p), (0, 0), (p, size)),
            (_, -1) => ((p, 0), (0, size - p), (size, p)),
            _ => ((p, p + size), (0, 0), (size, p)),
        };
        edges = edges.max(difference(&padded, at, &beside, from, area));
    }
    (inside, edges)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_padding_is_part_of_the_request_and_capped() {
        let id = TileId::new(3, 4, 2).unwrap();
        let request = TileRequest::new(id, 256);
        assert_eq!((request.padding(), request.image_size()), (0, 256));
        let padded = request.with_padding(2);
        assert_eq!((padded.padding(), padded.image_size()), (2, 260));
        // Told apart, so a cache keyed by request keeps both.
        assert_ne!(padded, request);
        let hash = |request: &TileRequest| {
            let mut hasher = std::collections::hash_map::DefaultHasher::new();
            request.hash(&mut hasher);
            hasher.finish()
        };
        assert_ne!(hash(&padded), hash(&request));
        assert_eq!(request.with_padding(1000).padding(), MAX_PADDING);
    }

    #[test]
    fn a_stand_in_never_has_places() {
        use crate::labels::{LabelKind, Place};
        let id = TileId::new(0, 0, 0).unwrap();
        let places = TilePlaces::new(id, vec![Place::new("x", LabelKind::Town, 1., 1.)]);
        let image = TileImage::from_rgba(1, 1, vec![0; 4])
            .unwrap()
            .with_places(places.clone());
        assert_eq!(image.places(), Some(&places));
        // Places given before it becomes a stand-in are dropped, after are ignored.
        let stand_in = image.clone().into_stand_in();
        assert_eq!(stand_in.places(), None);
        assert_eq!(stand_in.with_places(places.clone()).places(), None);
        // Taken out: none left.
        let mut image = image;
        assert_eq!(image.take_places(), Some(places));
        assert_eq!(image.places(), None);
    }

    #[test]
    fn an_image_is_made_from_whole_pixels() {
        let image = TileImage::from_rgba(2, 1, vec![1, 2, 3, 4, 5, 6, 7, 8]).unwrap();
        assert_eq!(image.pixel(1, 0), Some(Color::rgba(5, 6, 7, 8)));
        assert!(TileImage::from_rgba(2, 1, vec![0; 7]).is_none());
        assert!(TileImage::from_rgba(0, 0, Vec::new()).is_none());
    }

    #[test]
    fn styles_compare_by_value() {
        let style = Style::default().with_border_width(1.);
        assert_eq!(style, Style::default().with_border_width(1.));
        assert_ne!(style, Style::default());
        assert_eq!(Style::default().with_border_width(-1.).border_width(), 0.);
        let style = Style::default().with_border_width(2.);
        assert_eq!(style.with_border_width(f32::INFINITY).border_width(), 2.);
        assert_eq!(style.with_border_width(f32::NAN).border_width(), 2.);
        // A stand-in is told apart.
        let image = TileImage::filled(2, Color::rgb(1, 2, 3));
        assert!(!image.is_stand_in());
        assert!(image.into_stand_in().is_stand_in());
    }

    #[test]
    fn colours_derive_from_the_sea_land_and_borders_until_set() {
        let style = Style::default()
            .with_sea(Color::rgb(0, 0, 100))
            .with_land(Color::rgb(0, 0, 0))
            .with_border(Color::rgb(200, 200, 200));
        assert_eq!(style.water(), Color::rgb(0, 0, 100));
        assert_eq!(style.building(), Color::rgb(50, 50, 50));
        assert_eq!(style.region_border(), Color::rgb(120, 120, 120));
        // Larger roads stand out more from the land.
        let [minor, ..] = style.road(RoadClass::Minor).to_rgba();
        let [motorway, ..] = style.road(RoadClass::Motorway).to_rgba();
        assert!(motorway > minor);
        let set = style
            .with_water(Color::rgb(1, 2, 3))
            .with_green(Color::rgb(4, 5, 6))
            .with_building(Color::rgb(7, 8, 9))
            .with_region_border(Color::rgb(10, 11, 12))
            .with_road(RoadClass::Rail, Color::rgb(13, 14, 15));
        assert_eq!(set.water(), Color::rgb(1, 2, 3));
        assert_eq!(set.green(), Color::rgb(4, 5, 6));
        assert_eq!(set.building(), Color::rgb(7, 8, 9));
        assert_eq!(set.region_border(), Color::rgb(10, 11, 12));
        assert_eq!(set.road(RoadClass::Rail), Color::rgb(13, 14, 15));
        assert_ne!(set, style);
        // The sea set later still moves the water, unless it was set.
        assert_eq!(
            style.with_sea(Color::rgb(9, 9, 9)).water(),
            Color::rgb(9, 9, 9)
        );
        assert_eq!(
            set.with_sea(Color::rgb(9, 9, 9)).water(),
            Color::rgb(1, 2, 3)
        );
        assert_eq!(
            Color::rgb(0, 0, 0).mix(Color::rgba(255, 255, 255, 255), f32::NAN),
            Color::rgb(0, 0, 0)
        );
    }
}
