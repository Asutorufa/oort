#!/usr/bin/env python3
"""Renders the Oort.app icon as an `.icns` file (standard library only, on any OS).

The artwork is the Oort mark from `web/public/favicon.svg` (and `OortMark`): an outer ring,
solid on its upper-left half and faint on its lower-right half, around an inner arc, drawn in
white on a macOS-style rounded #18181B tile, as in the Oort.app launcher of the Stitch
desktop design (#115). The `.icns` holds one PNG per size, so neither `iconutil` nor macOS is
needed to package `Oort.app`.

Usage: make-icns.py <out.icns>
"""

import math
import struct
import sys
import zlib

TILE = (0x18, 0x18, 0x1B)
INK = (0xFF, 0xFF, 0xFF)

# (icns element type, pixel size). Every type here holds PNG data (macOS 10.7+).
SIZES = [
    (b"icp4", 16),
    (b"icp5", 32),
    (b"ic11", 32),  # 16x16@2x
    (b"icp6", 64),
    (b"ic12", 64),  # 32x32@2x
    (b"ic07", 128),
    (b"ic08", 256),
    (b"ic13", 256),  # 128x128@2x
    (b"ic09", 512),
    (b"ic14", 512),  # 256x256@2x
    (b"ic10", 1024),  # 512x512@2x
]

# The mark in favicon.svg units (24x24 viewBox, centre 12,12): (radius, stroke width,
# which half of the circle, opacity). Every arc is a half circle split along the
# top-right/bottom-left diagonal, with round caps.
UPPER_LEFT, LOWER_RIGHT = -1, 1
ARCS = [
    (9.0, 2.4, LOWER_RIGHT, 0.35),  # outer ring, faint half
    (9.0, 2.4, UPPER_LEFT, 1.0),  # outer ring, solid half
    (4.5, 2.2, LOWER_RIGHT, 1.0),  # inner arc
]


def coverage(d, feather):
    """Anti-aliased coverage of a signed distance `d` (negative = inside)."""
    return min(1.0, max(0.0, 0.5 - d / (2 * feather)))


def rounded_rect_sd(x, y, c, half, r):
    qx = abs(x - c) - (half - r)
    qy = abs(y - c) - (half - r)
    outside = math.hypot(max(qx, 0.0), max(qy, 0.0))
    return outside + min(max(qx, qy), 0.0) - r


def arc_sd(dx, dy, radius, width, side):
    """Signed distance to a round-capped half-circle stroke (mark units)."""
    # The half is chosen by the diagonal through the arc's end points (dx + dy = 0).
    if (dx + dy) * side >= 0:
        d = abs(math.hypot(dx, dy) - radius)
    else:
        e = radius / math.sqrt(2)  # end points at (e, -e) and (-e, e)
        d = min(math.hypot(dx - e, dy + e), math.hypot(dx + e, dy - e))
    return d - width / 2


def render(size):
    c = size / 2.0
    # Apple's grid: an 824px tile with ~185px corners inside a 1024px canvas.
    half, radius = 412 / 1024 * size, 185 / 1024 * size
    unit = (2 * half * 0.72) / 24  # the 24-unit mark fills ~72% of the tile
    feather = 0.5

    rows = []
    for y in range(size):
        row = bytearray([0])  # PNG filter: none
        for x in range(size):
            px, py = x + 0.5, y + 0.5
            tile = coverage(rounded_rect_sd(px, py, c, half, radius), feather)
            if tile <= 0.0:
                row += b"\0\0\0\0"
                continue
            dx, dy = (px - c) / unit, (py - c) / unit
            col = list(TILE)
            for r, w, side, opacity in ARCS:
                a = coverage(arc_sd(dx, dy, r, w, side) * unit, feather) * opacity
                if a > 0.0:
                    col = [cc * (1 - a) + ic * a for cc, ic in zip(col, INK)]
            row += bytes(round(v) for v in col) + bytes([round(255 * tile)])
        rows.append(bytes(row))
    return png(size, b"".join(rows))


def png(size, raw):
    def chunk(kind, data):
        body = kind + data
        return struct.pack(">I", len(data)) + body + struct.pack(">I", zlib.crc32(body))

    header = struct.pack(">IIBBBBB", size, size, 8, 6, 0, 0, 0)  # 8-bit RGBA
    return (
        b"\x89PNG\r\n\x1a\n"
        + chunk(b"IHDR", header)
        + chunk(b"IDAT", zlib.compress(raw, 9))
        + chunk(b"IEND", b"")
    )


def icns(elements):
    """An `.icns` container: `icns` + total length, then (type, length, data) elements."""
    body = b"".join(kind + struct.pack(">I", 8 + len(data)) + data for kind, data in elements)
    return b"icns" + struct.pack(">I", 8 + len(body)) + body


def main():
    if len(sys.argv) != 2:
        sys.exit(__doc__.strip().splitlines()[-1])
    cache = {}
    elements = []
    for kind, size in SIZES:
        if size not in cache:
            cache[size] = render(size)
        elements.append((kind, cache[size]))
    with open(sys.argv[1], "wb") as f:
        f.write(icns(elements))


if __name__ == "__main__":
    main()
