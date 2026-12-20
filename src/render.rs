//! Drawing tiles to RGBA pixels, with [`tiny_skia`].
//!
//! A [`TileRequest`] says which tile, how many pixels wide (256 times the screen's
//! scale, so the map stays sharp on a HiDPI screen) and in which [`Style`]: the
//! colours the app gives from its theme. A [`TileImage`] is what comes back.
//!
//! Only the shapes a tile shows are drawn: a shape outside the tile is skipped, as is
//! one smaller than a pixel, a point closer than a pixel to the last one kept, and the
//! points of a line that wander outside the tile.

use std::hash::{Hash, Hasher};

use crate::tiles::TileId;

mod painter;

/// The widest tile drawn, in pixels: 16 times 256. A larger request fails.
pub const MAX_TILE_SIZE: u32 = 4096;

#[cfg(feature = "natural_earth")]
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
}

/// The colours of the map, from the app's theme: the crate never picks them.
///
/// ```
/// use map_rs::render::{Color, Style};
///
/// let dark = Style::default()
///     .with_sea(Color::rgb(24, 28, 36))
///     .with_land(Color::rgb(44, 48, 56))
///     .with_border(Color::rgb(90, 94, 104));
/// assert_eq!(dark.land(), Color::rgb(44, 48, 56));
/// ```
#[derive(Debug, Clone, Copy)]
pub struct Style {
    sea: Color,
    land: Color,
    border: Color,
    border_width: f32,
}

impl Default for Style {
    /// Light greys, with borders of 0.75 pixel.
    fn default() -> Self {
        Style {
            sea: Color::rgb(226, 230, 236),
            land: Color::rgb(250, 250, 250),
            border: Color::rgb(200, 204, 210),
            border_width: 0.75,
        }
    }
}

impl Style {
    /// The style with this sea colour: the background of every tile.
    pub fn with_sea(mut self, color: Color) -> Style {
        self.sea = color;
        self
    }

    /// The style with this land colour.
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
}

impl PartialEq for Style {
    fn eq(&self, other: &Self) -> bool {
        self.sea == other.sea
            && self.land == other.land
            && self.border == other.border
            && self.border_width.to_bits() == other.border_width.to_bits()
    }
}

impl Eq for Style {}

impl Hash for Style {
    fn hash<H: Hasher>(&self, state: &mut H) {
        self.sea.hash(state);
        self.land.hash(state);
        self.border.hash(state);
        self.border_width.to_bits().hash(state);
    }
}

/// A tile to draw: which one, its width and height in pixels, and its style. It is a
/// good key for a cache of tile images.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct TileRequest {
    id: TileId,
    size: u32,
    style: Style,
}

impl TileRequest {
    /// The tile `id`, `size` pixels wide and tall (`256 × the screen's scale`, at
    /// most [`MAX_TILE_SIZE`]), in the default style.
    pub fn new(id: TileId, size: u32) -> TileRequest {
        TileRequest {
            id,
            size,
            style: Style::default(),
        }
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

    /// Its width and height in pixels.
    pub fn size(&self) -> u32 {
        self.size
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
}

impl std::fmt::Debug for TileImage {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("TileImage")
            .field("width", &self.width)
            .field("height", &self.height)
            .field("stand_in", &self.stand_in)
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
        })
    }

    /// The image marked as a stand-in: drawn by another source than the one asked,
    /// which could not give the tile for now (offline, say). Show it, but ask for the
    /// tile again later rather than keeping it for good. A [`Fallback`] marks the
    /// images its second source draws for that reason.
    ///
    /// [`Fallback`]: crate::tiles::Fallback
    pub fn into_stand_in(mut self) -> TileImage {
        self.stand_in = true;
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

#[cfg(test)]
mod tests {
    use super::*;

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
}
