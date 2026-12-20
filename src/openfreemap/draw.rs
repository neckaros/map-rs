//! Drawing a vector tile's shapes in the style of the app: a light, quiet base, as
//! OpenFreeMap's Positron, in the colours of [`Style`].

use super::decode::{Layers, road_index};
use crate::render::{FillRule, RoadClass, Style, TileImage, TilePainter, TileRequest};
use crate::tiles::TileError;

/// The zoom buildings show from.
const BUILDINGS_FROM: f64 = 14.;

/// Line widths by zoom, in pixels of a tile shown at its own size: `(zoom, width)`
/// stops, straight between two, the last width past the last. Not drawn before the
/// first.
type Stops = &'static [(f64, f32)];

fn road_width(class: RoadClass) -> Stops {
    match class {
        RoadClass::Motorway => &[
            (5., 0.5),
            (8., 1.),
            (10., 1.5),
            (12., 2.5),
            (14., 5.),
            (16., 10.),
            (18., 20.),
        ],
        RoadClass::Primary => &[
            (7., 0.4),
            (10., 1.),
            (12., 2.),
            (14., 4.),
            (16., 8.),
            (18., 16.),
        ],
        RoadClass::Secondary => &[
            (9., 0.4),
            (11., 0.8),
            (12., 1.2),
            (14., 3.),
            (16., 6.),
            (18., 12.),
        ],
        RoadClass::Minor => &[(12., 0.4), (13., 0.8), (14., 1.6), (16., 4.5), (18., 10.)],
        RoadClass::Path => &[(14., 0.5), (16., 1.), (18., 2.)],
        RoadClass::Rail => &[(11., 0.4), (14., 0.8), (16., 1.5), (18., 2.)],
    }
}

const RIVER_WIDTH: Stops = &[(8., 0.4), (12., 1.), (14., 2.), (16., 4.), (18., 8.)];
const STREAM_WIDTH: Stops = &[(13., 0.4), (14., 0.8), (16., 1.5), (18., 3.)];

/// The width at `zoom`; `None` before the first stop.
fn width_at(stops: Stops, zoom: f64) -> Option<f32> {
    let &(first, _) = stops.first()?;
    if zoom < first {
        return None;
    }
    let mut width = 0.;
    for pair in stops.windows(2) {
        let ((z0, w0), (z1, w1)) = (pair[0], pair[1]);
        if zoom <= z1 {
            let t = ((zoom - z0) / (z1 - z0)) as f32;
            return Some(w0 + (w1 - w0) * t.clamp(0., 1.));
        }
        width = w1;
    }
    Some(stops.last().map_or(width, |&(_, w)| w))
}

/// Draws `layers` for `request`, whose tile is theirs or inside theirs (overzoomed).
pub(crate) fn draw(request: &TileRequest, layers: &Layers) -> Result<TileImage, TileError> {
    let zoom = f64::from(request.id().zoom());
    let style: &Style = request.style();
    let roads = RoadClass::ALL.map(|class| width_at(road_width(class), zoom));
    let (river, stream) = (width_at(RIVER_WIDTH, zoom), width_at(STREAM_WIDTH, zoom));
    let widest = roads
        .iter()
        .chain([&river, &stream])
        .flatten()
        .fold(style.border_width(), |widest, &w| widest.max(w));
    let mut painter = TilePainter::with_widest_stroke(request, widest)?;
    painter.fill_background(style.land());
    // Woods and natural grass at half the green: they cover whole regions.
    let wild = style.green().mix(style.land(), 0.5);
    painter.fill(&layers.wild, wild, FillRule::Winding);
    painter.fill(&layers.parks, style.green(), FillRule::Winding);
    painter.fill(&layers.water, style.water(), FillRule::Winding);
    if let Some(width) = stream {
        painter.stroke(&layers.streams, style.water(), width);
    }
    if let Some(width) = river {
        painter.stroke(&layers.rivers, style.water(), width);
    }
    if zoom >= BUILDINGS_FROM {
        painter.fill(&layers.buildings, style.building(), FillRule::Winding);
    }
    // Tunnels faded under everything else, then roads, larger ones on top.
    for (class, width) in RoadClass::ALL.into_iter().zip(roads) {
        if let Some(width) = width {
            let faded = style.road(class).mix(style.land(), 0.6);
            painter.stroke(&layers.tunnels[road_index(class)], faded, width);
        }
    }
    for (class, width) in RoadClass::ALL.into_iter().zip(roads) {
        if let Some(width) = width {
            painter.stroke(&layers.roads[road_index(class)], style.road(class), width);
        }
    }
    painter.stroke(
        &layers.regions,
        style.region_border(),
        style.border_width() * 0.75,
    );
    painter.stroke(&layers.countries, style.border(), style.border_width());
    Ok(painter.finish())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::openfreemap::decode::decode;
    use crate::openfreemap::testing::{Feature as F, TileBuilder};
    use crate::render::Color;
    use crate::tiles::TileId;

    #[test]
    fn widths_grow_with_the_zoom_between_stops() {
        let stops: Stops = &[(10., 1.), (12., 3.)];
        assert_eq!(width_at(stops, 9.), None);
        assert_eq!(width_at(stops, 10.), Some(1.));
        assert_eq!(width_at(stops, 11.), Some(2.));
        assert_eq!(width_at(stops, 17.), Some(3.));
        assert_eq!(width_at(&[], 17.), None);
        for class in RoadClass::ALL {
            assert!(width_at(road_width(class), 18.).is_some());
        }
    }

    const LAND: Color = Color::rgb(250, 250, 250);
    const WATER: Color = Color::rgb(0, 0, 200);
    const ROAD: Color = Color::rgb(200, 0, 0);
    const GREEN: Color = Color::rgb(0, 200, 0);
    const BUILDING: Color = Color::rgb(100, 100, 100);

    fn style() -> Style {
        Style::default()
            .with_land(LAND)
            .with_water(WATER)
            .with_green(GREEN)
            .with_building(BUILDING)
            .with_road(RoadClass::Motorway, ROAD)
    }

    fn sample(id: TileId) -> Layers {
        let bytes = TileBuilder::new()
            .layer(
                "water",
                vec![F::polygon(&[(0, 0), (1024, 0), (1024, 4096), (0, 4096)])],
            )
            .layer(
                "landcover",
                vec![
                    F::polygon(&[(2048, 0), (4096, 0), (4096, 1024), (2048, 1024)])
                        .tag("class", "grass")
                        .tag("subclass", "park"),
                ],
            )
            .layer(
                "building",
                vec![F::polygon(&[
                    (2048, 3072),
                    (4096, 3072),
                    (4096, 4096),
                    (2048, 4096),
                ])],
            )
            .layer(
                "transportation",
                vec![F::line(&[(0, 2048), (4096, 2048)]).tag("class", "motorway")],
            )
            .build();
        decode(&bytes, id, None).unwrap()
    }

    #[test]
    fn layers_are_drawn_in_order_in_their_colours() {
        let id = TileId::new(14, 8299, 5636).unwrap();
        let request = TileRequest::new(id, 256).with_style(style());
        let image = draw(&request, &sample(id)).unwrap();
        // Water on the left quarter, a park top right, a building bottom right, a
        // motorway across the middle, over the water.
        assert_eq!(image.pixel(30, 30), Some(WATER));
        assert_eq!(image.pixel(200, 30), Some(GREEN));
        assert_eq!(image.pixel(200, 230), Some(BUILDING));
        assert_eq!(image.pixel(100, 100), Some(LAND));
        assert_eq!(image.pixel(100, 128), Some(ROAD));
        assert_eq!(image.pixel(30, 128), Some(ROAD));
        // Five pixels wide at zoom 14: none at 6 pixels from its middle.
        assert_eq!(image.pixel(100, 122), Some(LAND));
        // Buildings are not drawn before zoom 14 (the same data, a tile up).
        let parent = TileRequest::new(id.parent().unwrap(), 512).with_style(style());
        let image = draw(&parent, &sample(id)).unwrap();
        assert!(image.pixels_in(0..512, 0..512).all(|c| c != BUILDING));
    }

    #[test]
    fn a_deeper_tile_draws_its_part_of_the_data_scaled_up() {
        // Zoom 16 from the zoom 14 data: its top left tile is all water (the water is
        // the data's left quarter).
        let data = TileId::new(14, 8299, 5636).unwrap();
        let layers = sample(data);
        let top_left = TileId::new(16, 8299 * 4, 5636 * 4).unwrap();
        let image = draw(
            &TileRequest::new(top_left, 256).with_style(style()),
            &layers,
        )
        .unwrap();
        assert_eq!(image.pixel(0, 0), Some(WATER));
        assert_eq!(image.pixel(255, 255), Some(WATER));
        // The second row of the second column: the road's line crosses its bottom.
        let tile = TileId::new(16, 8299 * 4 + 1, 5636 * 4 + 1).unwrap();
        let image = draw(&TileRequest::new(tile, 256).with_style(style()), &layers).unwrap();
        assert_eq!(image.pixel(128, 255), Some(ROAD));
        assert_eq!(image.pixel(128, 100), Some(LAND));
    }

    #[test]
    fn a_padded_tile_is_the_tile_with_the_map_around_it() {
        // Zoom 14 and, overzoomed from its data, zoom 16 tiles inside it (with all
        // their neighbours inside it too): water, a park, a building, a motorway
        // crossing their edges.
        let data = TileId::new(14, 8299, 5636).unwrap();
        let layers = sample(data);
        for (id, size) in [
            (TileId::new(16, 8299 * 4 + 1, 5636 * 4 + 1).unwrap(), 256u32),
            (TileId::new(16, 8299 * 4 + 2, 5636 * 4 + 2).unwrap(), 512),
            (TileId::new(15, 8299 * 2, 5636 * 2 + 1).unwrap(), 256),
        ] {
            let request = TileRequest::new(id, size).with_style(style());
            for padding in [1, 2, 8] {
                let (inside, edges) = crate::render::padding_differences(request, padding, |r| {
                    draw(r, &layers).unwrap()
                });
                assert_eq!((inside, edges), (0, 0), "{id} {size} {padding}");
            }
        }
        // The zoom 14 tile itself: its padding comes from the data's buffer, here a
        // road reaching 64 units (4 pixels) past it on both sides.
        let bytes = TileBuilder::new()
            .layer(
                "transportation",
                vec![F::line(&[(-64, 2048), (4160, 2048)]).tag("class", "motorway")],
            )
            .build();
        let layers = decode(&bytes, data, None).unwrap();
        let request = TileRequest::new(data, 256)
            .with_style(style())
            .with_padding(2);
        let image = draw(&request, &layers).unwrap();
        assert_eq!((image.width(), image.height()), (260, 260));
        assert_eq!(image.pixel(0, 130), Some(ROAD));
        assert_eq!(image.pixel(259, 130), Some(ROAD));
    }

    impl TileImage {
        /// Every pixel of the area.
        fn pixels_in(
            &self,
            xs: std::ops::Range<u32>,
            ys: std::ops::Range<u32>,
        ) -> impl Iterator<Item = Color> + '_ {
            ys.flat_map(move |y| xs.clone().map(move |x| (x, y)))
                .filter_map(|(x, y)| self.pixel(x, y))
        }
    }
}
