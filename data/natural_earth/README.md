# Natural Earth data

The land, the country borders and the place names of the `natural_earth` module
(`src/natural_earth.rs`), from [Natural Earth](https://www.naturalearthdata.com/),
public domain: no licence, no attribution required.

| File | Natural Earth layer |
|------|---------------------|
| `land_110m.bin`, `land_50m.bin`, `land_10m.bin` | `ne_<scale>_land` |
| `borders_110m.bin`, `borders_50m.bin`, `borders_10m.bin` | `ne_<scale>_admin_0_boundary_lines_land` |
| `labels.bin` | `ne_10m_admin_0_countries` (label points) and `ne_10m_populated_places_simple` |

Tiles are drawn from 110m below zoom 3, 50m from zoom 3 and 10m from zoom 6
(`Detail::for_zoom` of the tile's zoom: 5.5 and up is 10m). Names show a zoom level
ahead of Natural Earth's own (`min_zoom`, `MIN_LABEL`/`MAX_LABEL`), the most
important first; `labels::place` leaves out a name that would overlap one already
written. The files are built into the crate (`include_bytes!`), so the map works
offline, and each is read the first time it is needed (`natural_earth::preload`
reads them all ahead).

## Regenerate

Download the eight GeoJSON files from
`https://raw.githubusercontent.com/nvkelso/natural-earth-vector/master/geojson/<layer>.geojson`
(for example `ne_50m_land.geojson`) into a folder of their own, then:

```sh
python data/natural_earth/natural_earth.py <geojson folder> data/natural_earth
```

`natural_earth.py` describes the format (`RSMP`): land is cut into squares (30°,
10° and 5°) so a tile draws only the ones it shows, and border lines into pieces
of at most 256 points.
