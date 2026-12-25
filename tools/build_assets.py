#!/usr/bin/env python3
"""Generate the world map assets from Natural Earth (public domain) GeoJSON.

Usage: build_assets.py <directory with ne_*.geojson files> <output directory>

Needs numpy and Pillow. Inputs come from
https://github.com/nvkelso/natural-earth-vector/tree/master/geojson
"""
import json
import struct
import sys
from pathlib import Path

import numpy as np
from PIL import Image, ImageDraw

SRC, OUT = Path(sys.argv[1]), Path(sys.argv[2])
W, H = 8192, 4096  # raster size; the distance field is stored at half of this
RANGE_DEG = 2.0  # distances are clamped to +/- this many degrees


def load(name):
    return json.loads((SRC / f"{name}.geojson").read_text())["features"]


def polygons(features):
    for feature in features:
        geometry = feature["geometry"]
        if geometry is None:
            continue
        coords = geometry["coordinates"]
        yield from [coords] if geometry["type"] == "Polygon" else coords


def lines(features):
    for feature in features:
        geometry = feature["geometry"]
        coords = geometry["coordinates"]
        yield from [coords] if geometry["type"] == "LineString" else coords


def raster(land, lakes):
    image = Image.new("L", (W, H), 0)
    draw = ImageDraw.Draw(image)

    def ring(points, value):
        draw.polygon(
            [((p[0] + 180) / 360 * W, (90 - p[1]) / 180 * H) for p in points], fill=value
        )

    for polygon in land:
        ring(polygon[0], 1)
        for hole in polygon[1:]:
            ring(hole, 0)
    for polygon in lakes:
        ring(polygon[0], 0)
        for island in polygon[1:]:
            ring(island, 1)
    return np.asarray(image, dtype=bool)


def distance(mask, limit):
    """Euclidean distance (pixels, clamped) from each pixel to the nearest True one."""
    index = np.arange(3 * W, dtype=np.int32)
    wide = np.concatenate([mask, mask, mask], axis=1)
    left = np.maximum.accumulate(np.where(wide, index, -(10**6)), axis=1)
    right = np.minimum.accumulate(np.where(wide, index, 10**7)[:, ::-1], axis=1)[:, ::-1]
    row = np.minimum(index - left, right - index)[:, W : 2 * W]
    row = np.minimum(row, limit).astype(np.float32) ** 2
    best = row.copy()
    for dy in range(1, limit + 1):
        np.minimum(best[dy:], row[:-dy] + dy * dy, out=best[dy:])
        np.minimum(best[:-dy], row[dy:] + dy * dy, out=best[:-dy])
    return np.sqrt(np.minimum(best, limit * limit))


def write_lines(path, polylines):
    """u32 polyline count, then for each: u16 point count and i16 lon/lat pairs."""
    chunks, count = [], 0
    for points in polylines:
        run = []
        for lon, lat, *_ in points:
            point = (round(max(-180, min(180, lon)) / 180 * 32767), round(lat / 90 * 32767))
            if run:
                a = run[-1]
                if point == a:
                    continue
                # Drop the artificial edges along the date line and the south pole.
                seam = abs(point[0]) > 32760 and abs(a[0]) > 32760
                pole = point[1] < -32700 and a[1] < -32700
                if seam or pole:
                    if len(run) > 1:
                        chunks.append(run)
                    run = []
            run.append(point)
        if len(run) > 1:
            chunks.append(run)
    data = bytearray()
    for run in chunks:
        for start in range(0, len(run) - 1, 60000):
            part = run[start : start + 60001]
            data += struct.pack("<H", len(part))
            data += struct.pack(f"<{2 * len(part)}h", *(v for p in part for v in p))
            count += 1
    path.write_bytes(struct.pack("<I", count) + data)
    print(path.name, sum(len(r) - 1 for r in chunks), "segments")


OUT.mkdir(parents=True, exist_ok=True)
land = list(polygons(load("ne_50m_land")))
lakes = list(polygons(load("ne_50m_lakes")))
mask = raster(land, lakes)
limit = int(RANGE_DEG / 360 * W) + 1
signed = distance(~mask, limit) - distance(mask, limit)  # positive inside land
signed = signed.reshape(H // 2, 2, W // 2, 2).mean(axis=(1, 3)) * 360 / W
field = np.clip(np.round(127.5 + signed / RANGE_DEG * 127.5), 0, 255).astype(np.uint8)
Image.fromarray(field, "L").save(OUT / "land_sdf.png", optimize=True)

write_lines(OUT / "coast.bin", [r for polygon in land + lakes for r in polygon])
write_lines(OUT / "borders.bin", lines(load("ne_50m_admin_0_boundary_lines_land")))

places = sorted(
    (p["properties"] for p in load("ne_10m_populated_places_simple")),
    key=lambda p: (p["scalerank"], -p["pop_max"]),
)
(OUT / "places.tsv").write_text(
    "".join(
        f"{p['name']}\t{p['longitude']:.3f}\t{p['latitude']:.3f}\t{p['scalerank']}\t{max(p['pop_max'], 0)}\n"
        for p in places
    )
)
countries = sorted(
    (f["properties"] for f in load("ne_50m_admin_0_countries")), key=lambda p: p["LABELRANK"]
)
(OUT / "countries.tsv").write_text(
    "".join(
        f"{p['NAME']}\t{p['LABEL_X']:.3f}\t{p['LABEL_Y']:.3f}\t{p['LABELRANK']}\n"
        for p in countries
    )
)
