#!/usr/bin/env python3
"""Slice a dark-background chibi sprite grid into aligned transparent WebP stickers.

Zero external Python dependencies (uses stdlib + ffmpeg/ffprobe).
Designed for `crates/stickers/packs/oort-mascot/` so new expression sheets can be
sliced and added with a single command:

    python3 crates/stickers/packs/slice_mascot_sheet.py \\
      --input sheet2.png --cols 3 --rows 2 \\
      --ids speaking coding searching oops idea shy
"""

from __future__ import annotations

import argparse
from collections import deque
import os
import subprocess
import sys


def probe_size(path: str) -> tuple[int, int]:
    out = subprocess.check_output(
        [
            "ffprobe",
            "-v",
            "error",
            "-select_streams",
            "v:0",
            "-show_entries",
            "stream=width,height",
            "-of",
            "csv=p=0",
            path,
        ],
        text=True,
    ).strip()
    w, h = out.split(",")
    return int(w), int(h)


def decode_rgba(path: str) -> tuple[int, int, bytes]:
    w, h = probe_size(path)
    raw = subprocess.check_output(
        [
            "ffmpeg",
            "-v",
            "error",
            "-i",
            path,
            "-f",
            "rawvideo",
            "-pix_fmt",
            "rgba",
            "-",
        ]
    )
    expected = w * h * 4
    if len(raw) != expected:
        raise RuntimeError(f"decoded {len(raw)} bytes, expected {expected} ({w}x{h})")
    return w, h, raw


def encode_webp(rgba: bytes, w: int, h: int, out_path: str, size: int, quality: int) -> None:
    os.makedirs(os.path.dirname(os.path.abspath(out_path)), exist_ok=True)
    cmd = [
        "ffmpeg",
        "-y",
        "-v",
        "error",
        "-f",
        "rawvideo",
        "-pix_fmt",
        "rgba",
        "-s",
        f"{w}x{h}",
        "-i",
        "-",
        "-vf",
        f"scale={size}:{size}:flags=lanczos",
        "-c:v",
        "libwebp",
        "-lossless",
        "0",
        "-quality",
        str(quality),
        "-compression_level",
        "6",
        out_path,
    ]
    subprocess.run(cmd, input=rgba, check=True)


def extract_cell(raw: bytes, img_w: int, x0: int, y0: int, cw: int, ch: int) -> bytearray:
    buf = bytearray(cw * ch * 4)
    row_bytes = cw * 4
    for y in range(ch):
        src_off = ((y0 + y) * img_w + x0) * 4
        dst_off = y * row_bytes
        buf[dst_off : dst_off + row_bytes] = raw[src_off : src_off + row_bytes]
    return buf


def remove_dark_background(buf: bytearray, w: int, h: int, bg_max: int = 75) -> tuple[int, int, int, int]:
    """Flood-fill neutral dark background from edges and cleanly un-premultiply white sticker border."""
    bg = bytearray(w * h)
    q: deque[tuple[int, int]] = deque()

    def is_bg(idx: int) -> bool:
        o = idx * 4
        r, g, b = buf[o], buf[o + 1], buf[o + 2]
        hi = max(r, g, b)
        lo = min(r, g, b)
        return hi <= bg_max and (hi - lo) <= 28

    # Seed from all 4 borders of the cell.
    for x in range(w):
        for y in (0, h - 1):
            idx = y * w + x
            if not bg[idx] and is_bg(idx):
                bg[idx] = 1
                q.append((x, y))
    for y in range(h):
        for x in (0, w - 1):
            idx = y * w + x
            if not bg[idx] and is_bg(idx):
                bg[idx] = 1
                q.append((x, y))

    # Estimate background luma from corner pixels for anti-aliased edge un-premultiplication.
    corner_lumas = []
    for cx, cy in ((0, 0), (w - 1, 0), (0, h - 1), (w - 1, h - 1)):
        o = (cy * w + cx) * 4
        corner_lumas.append((buf[o] + buf[o + 1] + buf[o + 2]) / 3.0)
    bg_luma = min(corner_lumas) if corner_lumas else 20.0

    # BFS flood-fill.
    while q:
        x, y = q.popleft()
        if x > 0:
            ni = y * w + (x - 1)
            if not bg[ni] and is_bg(ni):
                bg[ni] = 1
                q.append((x - 1, y))
        if x + 1 < w:
            ni = y * w + (x + 1)
            if not bg[ni] and is_bg(ni):
                bg[ni] = 1
                q.append((x + 1, y))
        if y > 0:
            ni = (y - 1) * w + x
            if not bg[ni] and is_bg(ni):
                bg[ni] = 1
                q.append((x, y - 1))
        if y + 1 < h:
            ni = (y + 1) * w + x
            if not bg[ni] and is_bg(ni):
                bg[ni] = 1
                q.append((x, y + 1))

    # Clear background alpha.
    for i in range(w * h):
        if bg[i]:
            o = i * 4
            buf[o] = 0
            buf[o + 1] = 0
            buf[o + 2] = 0
            buf[o + 3] = 0

    # Un-premultiply 2px anti-aliased fringe between dark background and white sticker outline.
    ring = bytearray(w * h)
    for step in range(2):
        prev = bg if step == 0 else ring
        nxt = bytearray(w * h)
        for y in range(h):
            row = y * w
            for x in range(w):
                i = row + x
                if bg[i] or ring[i]:
                    continue
                if (
                    (x > 0 and prev[i - 1])
                    or (x + 1 < w and prev[i + 1])
                    or (y > 0 and prev[i - w])
                    or (y + 1 < h and prev[i + w])
                ):
                    o = i * 4
                    r, g, b = buf[o], buf[o + 1], buf[o + 2]
                    hi = max(r, g, b)
                    lo = min(r, g, b)
                    if hi < 245 and (hi - lo) <= 32:
                        luma = (r + g + b) / 3.0
                        alpha = max(0.0, min(1.0, (luma - bg_luma) / max(1.0, 245.0 - bg_luma)))
                        a_byte = int(round(alpha * 255.0))
                        if a_byte < 12:
                            buf[o] = buf[o + 1] = buf[o + 2] = buf[o + 3] = 0
                            bg[i] = 1
                        else:
                            buf[o] = 255
                            buf[o + 1] = 255
                            buf[o + 2] = 255
                            buf[o + 3] = a_byte
                        nxt[i] = 1
        for i in range(w * h):
            if nxt[i]:
                ring[i] = 1

    # Compute tight bounding box of visible pixels.
    min_x, min_y = w, h
    max_x, max_y = -1, -1
    for y in range(h):
        row = y * w
        for x in range(w):
            if buf[(row + x) * 4 + 3] > 0:
                if x < min_x:
                    min_x = x
                if x > max_x:
                    max_x = x
                if y < min_y:
                    min_y = y
                if y > max_y:
                    max_y = y
    if max_x < min_x:
        return (0, 0, w - 1, h - 1)
    return (min_x, min_y, max_x, max_y)


def center_on_square(
    buf: bytearray, w: int, h: int, bbox: tuple[int, int, int, int], side: int
) -> bytes:
    x0, y0, x1, y1 = bbox
    bw = x1 - x0 + 1
    bh = y1 - y0 + 1
    ox = (side - bw) // 2
    # Bottom-align slightly (55% top margin, 45% bottom margin) so bust-up shoulders sit cleanly.
    oy = int(round((side - bh) * 0.55))
    out = bytearray(side * side * 4)
    for y in range(bh):
        dy = oy + y
        if dy < 0 or dy >= side:
            continue
        for x in range(bw):
            dx = ox + x
            if dx < 0 or dx >= side:
                continue
            so = ((y0 + y) * w + (x0 + x)) * 4
            do = (dy * side + dx) * 4
            out[do : do + 4] = buf[so : so + 4]
    return bytes(out)


def main() -> int:
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--input", required=True, help="Path to sprite grid image")
    parser.add_argument("--cols", type=int, default=3, help="Grid columns (default: 3)")
    parser.add_argument("--rows", type=int, default=2, help="Grid rows (default: 2)")
    parser.add_argument("--ids", nargs="+", required=True, help="Sticker IDs in row-major order")
    parser.add_argument(
        "--out",
        default=os.path.join(os.path.dirname(os.path.abspath(__file__)), "oort-mascot"),
        help="Output directory for .webp files",
    )
    parser.add_argument("--size", type=int, default=512, help="Output square WebP size (default: 512)")
    parser.add_argument("--quality", type=int, default=90, help="WebP quality 0-100 (default: 90)")
    parser.add_argument("--pad", type=float, default=0.06, help="Padding fraction around sprite (default: 0.06)")
    args = parser.parse_args()

    if len(args.ids) != args.cols * args.rows:
        print(f"error: expected {args.cols * args.rows} ids, got {len(args.ids)}", file=sys.stderr)
        return 2

    img_w, img_h, raw = decode_rgba(args.input)
    cw = img_w // args.cols
    ch = img_h // args.rows

    cells: list[tuple[str, bytearray, tuple[int, int, int, int]]] = []
    max_dim = 0
    for idx, sticker_id in enumerate(args.ids):
        r, c = divmod(idx, args.cols)
        cell = extract_cell(raw, img_w, c * cw, r * ch, cw, ch)
        bbox = remove_dark_background(cell, cw, ch)
        bw = bbox[2] - bbox[0] + 1
        bh = bbox[3] - bbox[1] + 1
        max_dim = max(max_dim, bw, bh)
        cells.append((sticker_id, cell, bbox))

    side = int(round(max_dim * (1.0 + 2.0 * args.pad)))
    side = max(side, 1)

    for sticker_id, cell, bbox in cells:
        square = center_on_square(cell, cw, ch, bbox, side)
        out_path = os.path.join(args.out, f"{sticker_id}.webp")
        encode_webp(square, side, side, out_path, args.size, args.quality)
        sz = os.path.getsize(out_path)
        print(f"wrote {out_path} ({sz / 1024:.1f} KiB, bbox={bbox}, canvas={side}->{args.size})")

    return 0


if __name__ == "__main__":
    raise SystemExit(main())
