"""Converts Natural Earth GeoJSON (public domain) into the map files of map-rs.

Usage: python natural_earth.py <geojson dir> <out dir>

Each file is little-endian:
  b"RSMP", u8 kind (0 land: polygons filled even-odd; 1 borders: lines), u8 0, u16 0,
  u32 shape count, then each shape:
    f32 west, south, east, north (its bounding box, degrees)
    u32 ring count, then each ring: u32 point count, then (f32 lon, f32 lat) points.
A border shape holds one ring, an open line. Land is cut into CHUNK degree squares,
each ring clipped to its square (Sutherland-Hodgman), so a view draws only the
squares it shows; a border line is cut into pieces of at most 256 points.

The labels file (kind 2) holds, after the same header, each label:
  f32 lon, lat, f32 min zoom, max zoom (web map zooms, Natural Earth's own),
  u8 kind (0 country, 1 capital, 2 city), u8 name length, then the name (UTF-8),
the most important first: the least min zoom, then countries, capitals, then the
most people. Countries from ne_10m_admin_0_countries (LABEL_X, LABEL_Y, MIN_LABEL,
MAX_LABEL), cities from ne_10m_populated_places_simple (min_zoom).
"""
import json, os, struct, sys, math

def rings_of(geom):
    t, c = geom['type'], geom['coordinates']
    if t == 'Polygon': return [c]
    if t == 'MultiPolygon': return c
    if t == 'LineString': return [[c]]
    if t == 'MultiLineString': return [[l] for l in c]
    raise ValueError(t)

def clip(ring, w, s, e, n):
    pts = [tuple(p[:2]) for p in ring]
    if len(pts) > 1 and pts[0] == pts[-1]: pts = pts[:-1]
    edges = [
        (lambda p: p[0] >= w, lambda a, b: (w, a[1] + (b[1]-a[1]) * (w-a[0]) / (b[0]-a[0]))),
        (lambda p: p[0] <= e, lambda a, b: (e, a[1] + (b[1]-a[1]) * (e-a[0]) / (b[0]-a[0]))),
        (lambda p: p[1] >= s, lambda a, b: (a[0] + (b[0]-a[0]) * (s-a[1]) / (b[1]-a[1]), s)),
        (lambda p: p[1] <= n, lambda a, b: (a[0] + (b[0]-a[0]) * (n-a[1]) / (b[1]-a[1]), n)),
    ]
    for inside, cross in edges:
        if not pts: break
        out = []
        prev = pts[-1]
        for cur in pts:
            if inside(cur):
                if not inside(prev): out.append(cross(prev, cur))
                out.append(cur)
            elif inside(prev):
                out.append(cross(prev, cur))
            prev = cur
        pts = out
    return pts if len(pts) >= 3 else None

def bbox(rings):
    xs = [p[0] for r in rings for p in r]; ys = [p[1] for r in rings for p in r]
    return min(xs), min(ys), max(xs), max(ys)

def land(features, chunk):
    shapes = []
    for f in features:
        for poly in rings_of(f['geometry']):
            w, s, e, n = bbox(poly)
            if (e - w) <= chunk and (n - s) <= chunk:
                rings = [[tuple(p[:2]) for p in r[:-1]] if r[0] == r[-1] else [tuple(p[:2]) for p in r] for r in poly]
                shapes.append(rings); continue
            x0 = math.floor(w / chunk) * chunk
            y0 = math.floor(s / chunk) * chunk
            x = x0
            while x < e:
                y = y0
                while y < n:
                    rings = [c for c in (clip(r, x, y, x + chunk, y + chunk) for r in poly) if c]
                    if rings: shapes.append(rings)
                    y += chunk
                x += chunk
    return shapes

def borders(features):
    shapes = []
    for f in features:
        for (line,) in rings_of(f['geometry']):
            pts = [tuple(p[:2]) for p in line]
            for i in range(0, len(pts) - 1, 255):
                piece = pts[i:i + 256]
                if len(piece) >= 2: shapes.append([piece])
    return shapes

def write(path, kind, shapes):
    with open(path, 'wb') as out:
        out.write(b'RSMP' + struct.pack('<BBHI', kind, 0, 0, len(shapes)))
        for rings in shapes:
            out.write(struct.pack('<4f', *bbox(rings)))
            out.write(struct.pack('<I', len(rings)))
            for r in rings:
                out.write(struct.pack('<I', len(r)))
                out.write(b''.join(struct.pack('<2f', x, y) for x, y in r))

def labels(countries, places):
    out = []
    for f in countries:
        p = f['properties']
        name = p.get('NAME') or p.get('NAME_EN')
        if not name or p.get('LABEL_X') is None: continue
        out.append((float(p['MIN_LABEL']), 0, 0, p['LABEL_X'], p['LABEL_Y'], float(p['MAX_LABEL']), name))
    for f in places:
        p = f['properties']
        if not p.get('name'): continue
        kind = 1 if p.get('adm0cap') else 2
        out.append((float(p['min_zoom']), kind, -(p.get('pop_max') or 0), p['longitude'], p['latitude'], 99.0, p['name']))
    out.sort(key=lambda l: l[:3])
    return out

def write_labels(path, rows):
    with open(path, 'wb') as out:
        out.write(b'RSMP' + struct.pack('<BBHI', 2, 0, 0, len(rows)))
        for min_zoom, kind, _, lon, lat, max_zoom, name in rows:
            raw = name.encode('utf-8')[:255]
            out.write(struct.pack('<4fBB', lon, lat, min_zoom, max_zoom, kind, len(raw)) + raw)

def main(src, dst):
    os.makedirs(dst, exist_ok=True)
    for scale, chunk in (('110m', 30.0), ('50m', 10.0), ('10m', 5.0)):
        g = json.load(open(os.path.join(src, f'ne_{scale}_land.geojson'), encoding='utf-8'))
        shapes = land(g['features'], chunk)
        write(os.path.join(dst, f'land_{scale}.bin'), 0, shapes)
        g = json.load(open(os.path.join(src, f'ne_{scale}_admin_0_boundary_lines_land.geojson'), encoding='utf-8'))
        lines = borders(g['features'])
        write(os.path.join(dst, f'borders_{scale}.bin'), 1, lines)
        print(scale, len(shapes), 'land shapes', sum(len(r) for s in shapes for r in s), 'points;',
              len(lines), 'border lines')
    countries = json.load(open(os.path.join(src, 'ne_10m_admin_0_countries.geojson'), encoding='utf-8'))
    places = json.load(open(os.path.join(src, 'ne_10m_populated_places_simple.geojson'), encoding='utf-8'))
    rows = labels(countries['features'], places['features'])
    write_labels(os.path.join(dst, 'labels.bin'), rows)
    print(len(rows), 'labels')

if __name__ == '__main__':
    main(sys.argv[1], sys.argv[2])
