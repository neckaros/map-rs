//! Map tiles: their ids and where they come from.
//!
//! A tile is a square of the world at a whole zoom (`z/x/y`, as web map tiles). A
//! [`TileSource`] draws it to an image for a [`TileRequest`]: the crate makes every
//! tile image, the app only shows them. `NaturalEarth` (in the `natural_earth`
//! module, a default feature) is the source built in, offline; a [`Fallback`] puts a
//! source in front of another, which draws the tiles the first has not or cannot
//! reach.
//!
//! OpenFreeMap (in the `openfreemap` module, the `openfreemap` feature) draws online
//! vector tiles, with Natural Earth behind it in a [`Fallback`].
//!
//! A source tells the credit its tiles need ([`TileSource::attribution`]), and so does
//! each image ([`TileImage::attribution`]): an app shows the credits of the tiles on
//! screen. A drawing can be given up ([`TileSource::render_cancellable`]): a source
//! checks the flag between its steps (fetching, decoding, drawing) and returns
//! [`TileError::Cancelled`].
//!
//! The types here are made to grow without breaking: [`TileError`] is
//! `non_exhaustive`, [`TileRequest`] and [`TileImage`] keep their fields private (the
//! place names of a tile came in 0.3 as data of its image,
//! [`TileImage::places`](crate::render::TileImage::places)), and what sources may do
//! later comes as new methods of [`TileSource`] with a default, which every source
//! keeps: that is how cancelling and credits came in 0.2.

use std::fmt;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};

use crate::render::{TileImage, TileRequest};

/// A tile: its zoom, and its column and row from the world's top left corner.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct TileId {
    zoom: u8,
    x: u32,
    y: u32,
}

impl TileId {
    /// The deepest tile zoom an id holds.
    pub const MAX_ZOOM: u8 = 24;

    /// The tile `zoom/x/y`; `None` past [`TileId::MAX_ZOOM`] or outside the world
    /// (`x` and `y` below `2^zoom`).
    pub fn new(zoom: u8, x: u32, y: u32) -> Option<TileId> {
        if zoom > Self::MAX_ZOOM {
            return None;
        }
        let count = 1u32 << zoom;
        (x < count && y < count).then_some(TileId { zoom, x, y })
    }

    /// Its zoom: the world is `2^zoom` tiles wide.
    pub fn zoom(&self) -> u8 {
        self.zoom
    }

    /// Its column, from the west.
    pub fn x(&self) -> u32 {
        self.x
    }

    /// Its row, from the north.
    pub fn y(&self) -> u32 {
        self.y
    }

    /// The part of the world it covers in Mercator, `[x0, y0, x1, y1]`.
    pub fn mercator_bounds(&self) -> [f64; 4] {
        let count = f64::from(1u32 << self.zoom);
        [
            f64::from(self.x) / count,
            f64::from(self.y) / count,
            f64::from(self.x + 1) / count,
            f64::from(self.y + 1) / count,
        ]
    }

    /// The tile a zoom level up holding this one; `None` at zoom 0.
    pub fn parent(&self) -> Option<TileId> {
        self.ancestor(self.zoom.checked_sub(1)?)
    }

    /// The tile of zoom `zoom` holding this one: itself at its own zoom, `None` for a
    /// deeper zoom.
    pub fn ancestor(&self, zoom: u8) -> Option<TileId> {
        let up = self.zoom.checked_sub(zoom)?;
        Some(TileId {
            zoom,
            x: self.x >> up,
            y: self.y >> up,
        })
    }

    /// The part of `ancestor` this tile covers, `[x0, y0, x1, y1]` from 0 to 1 of its
    /// width and height: where to find this tile in its image, to show it scaled up
    /// while this one is drawn. `None` when `ancestor` does not hold this tile.
    pub fn part_of(&self, ancestor: TileId) -> Option<[f64; 4]> {
        if self.ancestor(ancestor.zoom)? != ancestor {
            return None;
        }
        let up = self.zoom - ancestor.zoom;
        let count = f64::from(1u32 << up);
        let (x, y) = (
            f64::from(self.x - (ancestor.x << up)),
            f64::from(self.y - (ancestor.y << up)),
        );
        Some([x / count, y / count, (x + 1.) / count, (y + 1.) / count])
    }
}

impl fmt::Display for TileId {
    /// `zoom/x/y`.
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}/{}/{}", self.zoom, self.x, self.y)
    }
}

/// Why a source drew no tile.
#[derive(Debug, Clone, PartialEq, Eq)]
#[non_exhaustive]
pub enum TileError {
    /// The source has no such tile: another source may draw it, for good.
    Missing,
    /// The source cannot give the tile now (offline, say), and may later: another
    /// source may stand in for it.
    Unavailable(String),
    /// The tile cannot be drawn: the request is wrong (a size of 0) or the source
    /// broken. Another source would fail too.
    Failed(String),
    /// The drawing was given up: its cancel flag was set
    /// ([`TileSource::render_cancellable`]). No other source draws it.
    Cancelled,
}

impl fmt::Display for TileError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            TileError::Missing => f.write_str("no such tile"),
            TileError::Unavailable(why) => write!(f, "the tile cannot be had now: {why}"),
            TileError::Failed(why) => write!(f, "cannot draw the tile: {why}"),
            TileError::Cancelled => f.write_str("the drawing was cancelled"),
        }
    }
}

impl std::error::Error for TileError {}

/// The credit a source asks an app to show while its tiles are on screen: a text, and
/// the page it links to.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct Attribution {
    text: &'static str,
    url: &'static str,
}

impl Attribution {
    /// The credit `text`, linking to `url`.
    pub const fn new(text: &'static str, url: &'static str) -> Attribution {
        Attribution { text, url }
    }

    /// The text to show, as is.
    pub fn text(&self) -> &'static str {
        self.text
    }

    /// The page the text links to.
    pub fn url(&self) -> &'static str {
        self.url
    }
}

impl fmt::Display for Attribution {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.text)
    }
}

/// Where tile images come from: the source draws a tile for a request.
///
/// Drawing is synchronous, and may take milliseconds (or a download): call it off the
/// UI thread. A source is shared between threads, and draws several tiles at once.
pub trait TileSource: Send + Sync {
    /// Draws `request`'s tile, at its size and in its style, with its padding: an
    /// image [`TileRequest::image_size`] pixels wide and tall.
    fn render(&self, request: &TileRequest) -> Result<TileImage, TileError>;

    /// Draws `request`'s tile unless `cancel` is set first: a source checks it between
    /// the steps of a drawing (after a download, before decoding and drawing) and then
    /// returns [`TileError::Cancelled`]. An app sets it when the tile is no longer
    /// shown. A step under way is not stopped.
    ///
    /// The default checks it once, then draws.
    fn render_cancellable(
        &self,
        request: &TileRequest,
        cancel: &AtomicBool,
    ) -> Result<TileImage, TileError> {
        if cancel.load(Ordering::Relaxed) {
            return Err(TileError::Cancelled);
        }
        self.render(request)
    }

    /// The credit to show while this source's tiles are on screen; `None` when it
    /// needs none (the default). The images say it too ([`TileImage::attribution`]),
    /// which is exact when a [`Fallback`] mixes two sources.
    fn attribution(&self) -> Option<Attribution> {
        None
    }
}

macro_rules! forward_tile_source {
    ($($wrapper:ty),*) => {$(
        impl<T: TileSource + ?Sized> TileSource for $wrapper {
            fn render(&self, request: &TileRequest) -> Result<TileImage, TileError> {
                (**self).render(request)
            }

            fn render_cancellable(
                &self,
                request: &TileRequest,
                cancel: &AtomicBool,
            ) -> Result<TileImage, TileError> {
                (**self).render_cancellable(request, cancel)
            }

            fn attribution(&self) -> Option<Attribution> {
                (**self).attribution()
            }
        }
    )*};
}

forward_tile_source!(&T, Box<T>, Arc<T>);

/// Two sources, the first in front: the second draws the tiles the first has not
/// ([`TileError::Missing`]) or cannot reach now ([`TileError::Unavailable`]), so the
/// map shows no hole while one source can draw it. A request the first finds wrong
/// ([`TileError::Failed`]) fails.
///
/// What the second draws for a tile the first could not reach is marked as a stand-in
/// ([`TileImage::is_stand_in`]): an app keeping tiles asks for it again later, when
/// the first may give it. What it draws for a tile the first has not is the tile. A
/// drawing cancelled ([`TileError::Cancelled`]) is not drawn by the second.
#[derive(Debug, Clone, Default)]
pub struct Fallback<P, S> {
    primary: P,
    secondary: S,
}

impl<P: TileSource, S: TileSource> Fallback<P, S> {
    /// `primary`, and `secondary` for the tiles it has not or cannot reach.
    pub fn new(primary: P, secondary: S) -> Fallback<P, S> {
        Fallback { primary, secondary }
    }

    /// The source in front.
    pub fn primary(&self) -> &P {
        &self.primary
    }

    /// The source behind it.
    pub fn secondary(&self) -> &S {
        &self.secondary
    }
}

impl<P: TileSource, S: TileSource> TileSource for Fallback<P, S> {
    fn render(&self, request: &TileRequest) -> Result<TileImage, TileError> {
        self.render_cancellable(request, &AtomicBool::new(false))
    }

    fn render_cancellable(
        &self,
        request: &TileRequest,
        cancel: &AtomicBool,
    ) -> Result<TileImage, TileError> {
        match self.primary.render_cancellable(request, cancel) {
            Err(TileError::Missing) => self.secondary.render_cancellable(request, cancel),
            Err(TileError::Unavailable(_)) => self
                .secondary
                .render_cancellable(request, cancel)
                .map(TileImage::into_stand_in),
            drawn => drawn,
        }
    }

    /// The first source's credit, or else the second's.
    fn attribution(&self) -> Option<Attribution> {
        self.primary
            .attribution()
            .or_else(|| self.secondary.attribution())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::render::{Color, Style};

    #[test]
    fn a_tile_id_stays_in_the_world() {
        assert!(TileId::new(0, 0, 0).is_some());
        assert!(TileId::new(0, 1, 0).is_none());
        assert!(TileId::new(3, 7, 7).is_some());
        assert!(TileId::new(3, 8, 0).is_none());
        assert!(TileId::new(25, 0, 0).is_none());
        let tile = TileId::new(2, 1, 3).unwrap();
        assert_eq!(tile.to_string(), "2/1/3");
        assert_eq!(tile.mercator_bounds(), [0.25, 0.75, 0.5, 1.]);
    }

    #[test]
    fn a_tile_is_found_in_its_ancestors() {
        let tile = TileId::new(3, 5, 2).unwrap();
        assert_eq!(tile.parent(), TileId::new(2, 2, 1));
        assert_eq!(tile.ancestor(0), TileId::new(0, 0, 0));
        assert_eq!(tile.ancestor(3), Some(tile));
        assert_eq!(tile.ancestor(4), None);
        assert_eq!(TileId::new(0, 0, 0).unwrap().parent(), None);
        // The parent's right half, top half.
        let parent = tile.parent().unwrap();
        assert_eq!(tile.part_of(parent), Some([0.5, 0., 1., 0.5]));
        // Two levels up: a quarter of a quarter.
        let up = tile.ancestor(1).unwrap();
        assert_eq!(tile.part_of(up), Some([0.25, 0.5, 0.5, 0.75]));
        assert_eq!(tile.part_of(TileId::new(2, 0, 0).unwrap()), None);
        assert_eq!(tile.part_of(tile), Some([0., 0., 1., 1.]));
    }

    struct Fixed(Result<TileImage, TileError>);

    impl TileSource for Fixed {
        fn render(&self, _: &TileRequest) -> Result<TileImage, TileError> {
            self.0.clone()
        }
    }

    #[test]
    fn a_fallback_draws_what_the_first_source_cannot() {
        let request = TileRequest::new(TileId::new(0, 0, 0).unwrap(), 4);
        let image = TileImage::filled(4, Color::rgb(1, 2, 3));
        let other = TileImage::filled(4, Color::rgb(9, 9, 9));
        // Missing in front: the second's tile, for good.
        let missing = Fallback::new(Fixed(Err(TileError::Missing)), Fixed(Ok(image.clone())));
        assert_eq!(missing.render(&request), Ok(image.clone()));
        // Out of reach in front: the second's tile, as a stand-in.
        let offline = Fallback::new(
            Fixed(Err(TileError::Unavailable("offline".into()))),
            Fixed(Ok(image.clone())),
        );
        let drawn = offline.render(&request).unwrap();
        assert!(drawn.is_stand_in());
        assert_eq!(drawn.rgba(), image.rgba());
        // A wrong request is not drawn by the second.
        let wrong = Fallback::new(
            Fixed(Err(TileError::Failed("wrong".into()))),
            Fixed(Ok(image.clone())),
        );
        assert_eq!(
            wrong.render(&request),
            Err(TileError::Failed("wrong".into()))
        );
        let found = Fallback::new(Fixed(Ok(other.clone())), Fixed(Ok(image)));
        assert_eq!(found.render(&request), Ok(other.clone()));
        assert_eq!(found.primary().0, Ok(other));
        let neither = Fallback::new(
            Fixed(Err(TileError::Missing)),
            Fixed(Err(TileError::Failed("broken".into()))),
        );
        assert_eq!(
            neither.render(&request.with_style(Style::default())),
            Err(TileError::Failed("broken".into()))
        );
    }

    #[test]
    fn a_cancelled_drawing_is_not_drawn_by_the_second_source() {
        let request = TileRequest::new(TileId::new(0, 0, 0).unwrap(), 4);
        let image = TileImage::filled(4, Color::rgb(1, 2, 3));
        let cancelled = AtomicBool::new(true);
        // The default checks the flag first.
        assert_eq!(
            Fixed(Ok(image.clone())).render_cancellable(&request, &cancelled),
            Err(TileError::Cancelled)
        );
        let both = Fallback::new(Fixed(Err(TileError::Cancelled)), Fixed(Ok(image.clone())));
        assert_eq!(both.render(&request), Err(TileError::Cancelled));
        // Through a box, the flag still reaches the source.
        let boxed: Box<dyn TileSource> = Box::new(Fallback::new(
            Fixed(Err(TileError::Missing)),
            Fixed(Ok(image)),
        ));
        assert_eq!(
            boxed.render_cancellable(&request, &cancelled),
            Err(TileError::Cancelled)
        );
        assert!(
            boxed
                .render_cancellable(&request, &AtomicBool::new(false))
                .is_ok()
        );
    }

    struct Credited;

    const CREDIT: Attribution = Attribution::new("credit", "https://example.org");

    impl TileSource for Credited {
        fn render(&self, request: &TileRequest) -> Result<TileImage, TileError> {
            Ok(TileImage::filled(request.size(), Color::rgb(0, 0, 0)).with_attribution(CREDIT))
        }

        fn attribution(&self) -> Option<Attribution> {
            Some(CREDIT)
        }
    }

    #[test]
    fn credits_come_from_the_source_that_drew() {
        let request = TileRequest::new(TileId::new(0, 0, 0).unwrap(), 4);
        let plain = Fixed(Ok(TileImage::filled(4, Color::rgb(1, 2, 3))));
        assert_eq!(plain.attribution(), None);
        let front = Fallback::new(Credited, Fixed(Err(TileError::Missing)));
        assert_eq!(front.attribution(), Some(CREDIT));
        assert_eq!(front.render(&request).unwrap().attribution(), Some(CREDIT));
        // The second source drew it: no credit on the image, the source still has one.
        let behind = Fallback::new(Fixed(Err(TileError::Missing)), plain);
        assert_eq!(behind.render(&request).unwrap().attribution(), None);
        let reversed = Fallback::new(Fixed(Err(TileError::Missing)), Credited);
        assert_eq!(reversed.attribution(), Some(CREDIT));
        assert_eq!(Arc::new(Credited).attribution(), Some(CREDIT));
        assert_eq!(CREDIT.to_string(), "credit");
        assert_eq!(CREDIT.url(), "https://example.org");
    }
}
