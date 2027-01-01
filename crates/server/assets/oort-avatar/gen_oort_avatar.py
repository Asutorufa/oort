#!/usr/bin/env python3
"""Draws the animated avatar of the built-in Oort bot (#328) from the Oort Mascot stickers.

    python3 crates/server/assets/oort-avatar/gen_oort_avatar.py

Needs Pillow and NumPy. Writes `anchor.webp` (still) and a transparent animated WebP for `idle`,
`thinking`, `working` and `done` next to this file, which
`crates/server/src/bots/avatar/builtin.rs` puts into the binary (new files need a new `VERSION`). The expressions of
the sticker sheet line up, so a blink is the eyes of `sleepy`; everything else is the picture bent
a little by `pose` and shapes drawn on top. Every motion is periodic, so the clips loop.
"""

from concurrent.futures import ProcessPoolExecutor
from math import cos, pi, sin
from pathlib import Path

import numpy as np
from PIL import Image, ImageDraw

HERE = Path(__file__).parent
STICKERS = HERE.parents[2] / "stickers/packs/oort-mascot"
SRC, OUT = 512, 224
FPS = 12
INK, SAGE, RUST, CREAM, GOLD = "#3a2a28", "#8fae92", "#d1583a", "#fbf3e4", "#eeb04a"
Y, X = np.mgrid[0:SRC, 0:SRC].astype(np.float64)


def load(name):
    """A sticker as floats, with its colors multiplied by alpha."""
    a = np.asarray(Image.open(STICKERS / f"{name}.webp").convert("RGBA")).astype(np.float64)
    a[..., :3] *= a[..., 3:] / 255
    return a


def step(lo, hi, v):
    t = np.clip((v - lo) / (hi - lo), 0, 1)
    return t * t * (3 - 2 * t)


def spot(cx, cy, rx, ry, soft=0.25):
    """1 inside an ellipse, 0 outside, with a soft edge."""
    return 1 - step(1 - soft, 1 + soft, np.hypot((X - cx) / rx, (Y - cy) / ry))


EYES = np.maximum(spot(173, 316, 50, 44), spot(284, 291, 50, 44))[..., None]


def sample(a, x, y):
    """Bilinear lookup; transparent outside."""
    a = np.pad(a, ((1, 1), (1, 1), (0, 0)))
    x, y = np.clip(x + 1, 0, SRC), np.clip(y + 1, 0, SRC)
    x0, y0 = x.astype(int), y.astype(int)
    fx, fy = (x - x0)[..., None], (y - y0)[..., None]
    top = a[y0, x0] * (1 - fx) + a[y0, x0 + 1] * fx
    low = a[y0 + 1, x0] * (1 - fx) + a[y0 + 1, x0 + 1] * fx
    return top * (1 - fy) + low * fy


def pose(a, tilt=0.0, breath=0.0, hair=0.0, pet=0.0, lift=0.0, squash=0.0):
    """Bends the picture: `tilt` degrees of the head, the rest in pixels (`squash`: a share)."""
    # Where the point shown at (X, Y) comes from: the inverse of each motion, the last one first.
    x, y = (X - 256) / 0.95 + 256, (Y - 500) / 0.95 + 485
    y = y + lift
    x, y = (x - 256) * (1 - squash) + 256, (y - 485) / (1 - squash) + 485
    y = y + breath * step(485, 380, y)
    head = step(430, 360, y)
    r = np.radians(tilt) * head
    dx, dy = x - 255, y - 400
    x, y = 255 + dx * np.cos(r) + dy * np.sin(r), 400 - dx * np.sin(r) + dy * np.cos(r)
    x = x - hair * step(365, 420, x) * step(150, 400, y) - hair * 0.6 * step(190, 110, x) * step(130, 60, y)
    y = y + pet * step(150, 70, y) * step(205, 235, x) * step(370, 345, x)
    return sample(a, x, y)


def over(base, layer):
    """Puts a drawn layer (Pillow, not premultiplied) on a frame."""
    top = np.asarray(layer).astype(np.float64)
    alpha = top[..., 3:] / 255
    return base * (1 - alpha) + np.concatenate([top[..., :3] * alpha, top[..., 3:]], axis=2)


def canvas():
    """Drawn at twice the size, for smooth edges; coordinates are those of the sticker."""
    layer = Image.new("RGBA", (SRC * 2, SRC * 2))
    return layer, ImageDraw.Draw(layer)


def flat(layer):
    return layer.resize((SRC, SRC), Image.LANCZOS)


def disc(d, x, y, r, fill, edge=6):
    if r <= 0:
        return
    for rr, color in ((r + edge, "white"), (r + edge * 0.5, INK), (r, fill)):
        d.ellipse([2 * (x - rr), 2 * (y - rr), 2 * (x + rr), 2 * (y + rr)], fill=color)


def star(d, x, y, r, fill):
    """A four-pointed sparkle."""
    if r <= 1:
        return
    for rr, color in ((r * 1.35 + 3, "white"), (r, fill)):
        d.polygon([(2 * (x + cos(k * pi / 4) * rr * (1 if k % 2 == 0 else 0.36)), 2 * (y + sin(k * pi / 4) * rr * (1 if k % 2 == 0 else 0.36))) for k in range(8)], fill=color)


def blink(a, closed, amount):
    return a * (1 - EYES * amount) + closed * EYES * amount


def idle(t, art):
    w = 2 * pi * t
    shut = 1.0 if 0.60 <= t < 0.66 else 0.5 if 0.57 <= t < 0.69 else 0.0
    return pose(blink(art["idle"], art["sleepy"], shut), tilt=1.4 * sin(w), breath=5 * (0.5 - 0.5 * cos(w)), hair=7 * sin(w - 0.9), pet=6 * (0.5 - 0.5 * cos(w - 0.6)))


def thinking(t, art):
    w = 2 * pi * t
    frame = pose(art["thinking"], tilt=-3 + 2.2 * sin(w), breath=3 * (0.5 - 0.5 * cos(w)), hair=6 * sin(w - 0.9), pet=4 * sin(2 * w))
    layer, d = canvas()
    for k in range(3):
        up = max(0.0, sin(w * 2 - k * 0.9))
        disc(d, 44 + 38 * k, 92 - 16 * k - 13 * up, 11 + 3 * up, SAGE)
    return over(frame, flat(layer))


def working(t, art):
    w = 2 * pi * t
    tap = abs(sin(2 * w))
    frame = pose(art["curious"], tilt=1.8 * sin(w), breath=6 * tap, hair=6 * sin(w - 0.9), pet=11 * abs(sin(2 * w - 0.7)))
    layer, d = canvas()
    # The back of a laptop, with the ring of Oort, and strokes that say how busy its keys are.
    y = 402 + 2.5 * tap
    for grow, color in ((11, "white"), (5, INK), (0, SAGE)):
        d.rounded_rectangle([2 * (142 - grow), 2 * (y - grow), 2 * (370 + grow), 2 * (496 + grow)], 2 * (15 + grow), fill=color)
    d.ellipse([2 * 233, 2 * (y + 24), 2 * 279, 2 * (y + 70)], outline=CREAM, width=12)
    d.ellipse([2 * 248, 2 * (y + 39), 2 * 264, 2 * (y + 55)], fill=CREAM)
    for side in (-1, 1):
        on = 0.5 + 0.5 * sin(2 * w + (0 if side < 0 else pi))
        for k in range(3):
            a = pi / 2 + side * (-0.15 - 0.42 * k)
            cx, cy = 256 + side * 136, 418
            near, far = 16, 16 + 24 * on
            if far - near > 5:
                p = [(2 * (cx + side * abs(cos(a)) * q + side * 4), 2 * (cy - abs(sin(a)) * q)) for q in (near, far)]
                d.line(p, fill="white", width=26)
                d.line(p, fill=GOLD, width=13)
    return over(frame, flat(layer))


def done(t, art):
    w = 2 * pi * t
    hop = abs(sin(2 * w))
    land = max(0.0, 1 - hop * 3)
    frame = pose(art["happy"], tilt=3 * sin(2 * w), hair=10 * sin(2 * w - 1.0), pet=20 * max(0.0, sin(4 * w - 1.2)), lift=34 * hop, squash=0.045 * land)
    layer, d = canvas()
    spots = [(46, 110, 26, GOLD), (470, 92, 28, RUST), (30, 250, 17, SAGE), (492, 236, 18, GOLD), (92, 40, 17, RUST), (410, 34, 19, SAGE)]
    for k, (x, y, r, color) in enumerate(spots):
        star(d, x, y, r * max(0.0, sin(2 * w + k * 1.7)), color)
    return over(frame, flat(layer))


def finish(frame):
    a = np.clip(frame, 0, 255)
    small = Image.merge("RGBA", [Image.fromarray(a[..., c].astype(np.float32)).resize((OUT, OUT), Image.LANCZOS).convert("L") for c in range(4)])
    a = np.asarray(small).astype(np.float64)
    rgb = np.where(a[..., 3:] > 0, a[..., :3] * 255 / np.maximum(a[..., 3:], 1), 0)
    return Image.fromarray(np.concatenate([np.clip(rgb, 0, 255), a[..., 3:]], axis=2).astype(np.uint8))


def clip(draw, seconds):
    art = {n: load(n) for n in ("idle", "sleepy", "thinking", "curious", "happy")}
    n = round(seconds * FPS)
    frames = [finish(draw(i / n, art)) for i in range(n)]
    ends = [round((i + 1) * 1000 / FPS) for i in range(n)]
    frames[0].save(HERE / f"{draw.__name__}.webp", save_all=True, append_images=frames[1:], duration=[b - a for a, b in zip([0, *ends], ends)], loop=0, quality=64, method=6)


def main():
    finish(pose(load("idle"))).save(HERE / "anchor.webp", quality=90, method=6)
    with ProcessPoolExecutor() as pool:
        list(pool.map(clip, (idle, thinking, working, done), (3, 2.5, 1.5, 2)))


if __name__ == "__main__":
    main()
