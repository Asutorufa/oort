#!/usr/bin/env python3
"""Generates the built-in "Oort Basic" sticker pack (#45): original vector stickers written as
Telegram-compatible TGS files (gzip-compressed Lottie JSON, 512x512, 60 fps, 2 s loops) plus
its pack.toml. Run it from anywhere; it writes next to itself into oort-basic/.

    python3 crates/server/stickers/gen_oort_basic.py
"""

import gzip
import json
import math
import os
import re

W = H = 512
FR = 60
OP = 120  # 2 s loop

OUT = os.path.join(os.path.dirname(os.path.abspath(__file__)), "oort-basic")


def rgb(hex_color, a=1.0):
    h = hex_color.lstrip("#")
    return [round(int(h[i : i + 2], 16) / 255, 4) for i in (0, 2, 4)] + [a]


FACE = "#FFD54A"
FACE_SHADE = "#F5B82E"
INK = "#3D2C1E"
CHEEK = "#FF8A80"
WHITE = "#FFFFFF"
TEAR = "#5BC0F8"
HEART = "#FF4D6D"
RED_FACE = "#FF7A59"

# ----- property helpers ---------------------------------------------------------------------


def static(v):
    return {"a": 0, "k": v}


def anim(kfs, ease=(0.42, 0.58)):
    """Keyframes [(t, value), ...]; the last one only sets the end value."""
    out = []
    for i, (t, v) in enumerate(kfs):
        v = v if isinstance(v, list) else [v]
        kf = {"t": t, "s": v}
        if i < len(kfs) - 1:
            kf["o"] = {"x": [ease[0]], "y": [0]}
            kf["i"] = {"x": [ease[1]], "y": [1]}
        out.append(kf)
    return {"a": 1, "k": out}


def prop(v):
    if isinstance(v, dict):
        return v
    return static(v)


def tr(p=(0, 0), a=(0, 0), s=(100, 100), r=0, o=100):
    return {
        "ty": "tr",
        "p": prop(list(p) if isinstance(p, tuple) else p),
        "a": prop(list(a) if isinstance(a, tuple) else a),
        "s": prop(list(s) if isinstance(s, tuple) else s),
        "r": prop(r),
        "o": prop(o),
        "sk": static(0),
        "sa": static(0),
    }


def group(items, name="g", **t):
    return {"ty": "gr", "nm": name, "it": items + [tr(**t)]}


def ellipse(cx, cy, w, h):
    return {"ty": "el", "d": 1, "p": static([cx, cy]), "s": static([w, h])}


def rect(cx, cy, w, h, r=0):
    return {"ty": "rc", "d": 1, "p": static([cx, cy]), "s": static([w, h]), "r": static(r)}


def fill(color, a=1.0, o=100):
    return {"ty": "fl", "c": static(rgb(color, a)), "o": prop(o), "r": 1}


def stroke(color, w=14, o=100):
    return {"ty": "st", "c": static(rgb(color)), "o": prop(o), "w": static(w), "lc": 2, "lj": 2, "ml": 4}


def trim(end):
    return {"ty": "tm", "s": static(0), "e": prop(end), "o": static(0), "m": 1}


def path(d):
    """An SVG path of absolute M / L / C / Z commands as a Lottie shape (one subpath)."""
    toks = re.findall(r"[MLCZ]|-?\d+(?:\.\d+)?", d)
    pts, ins, outs = [], [], []
    closed = False
    i = 0
    cmd = None
    while i < len(toks):
        t = toks[i]
        if t in "MLCZ":
            cmd = t
            i += 1
            if cmd == "Z":
                closed = True
            continue
        if cmd in ("M", "L"):
            x, y = float(toks[i]), float(toks[i + 1])
            i += 2
            pts.append([x, y])
            ins.append([0, 0])
            outs.append([0, 0])
        elif cmd == "C":
            c1 = [float(toks[i]), float(toks[i + 1])]
            c2 = [float(toks[i + 2]), float(toks[i + 3])]
            p = [float(toks[i + 4]), float(toks[i + 5])]
            i += 6
            prev = pts[-1]
            outs[-1] = [c1[0] - prev[0], c1[1] - prev[1]]
            if closed is False and abs(p[0] - pts[0][0]) < 1e-6 and abs(p[1] - pts[0][1]) < 1e-6 and len(pts) > 1 and i >= len(toks) - 1:
                ins[0] = [c2[0] - p[0], c2[1] - p[1]]
                continue
            pts.append(p)
            ins.append([c2[0] - p[0], c2[1] - p[1]])
            outs.append([0, 0])
    # A closing curve that ends on the first point.
    if closed and len(pts) > 1 and pts[-1] == pts[0]:
        ins[0] = ins[-1]
        pts.pop()
        ins.pop()
        outs.pop()
    return {"ty": "sh", "ks": static({"c": closed, "v": pts, "i": ins, "o": outs})}


def layer(shapes, name="sticker", ks=None, ind=1):
    ks = ks or {}
    return {
        "ddd": 0,
        "ind": ind,
        "ty": 4,
        "nm": name,
        "sr": 1,
        "ks": {
            "o": prop(ks.get("o", 100)),
            "r": prop(ks.get("r", 0)),
            "p": prop(ks.get("p", [256, 256, 0])),
            "a": prop(ks.get("a", [256, 256, 0])),
            "s": prop(ks.get("s", [100, 100, 100])),
        },
        "ao": 0,
        "shapes": shapes,
        "ip": 0,
        "op": OP,
        "st": 0,
        "bm": 0,
    }


def lottie(name, layers):
    for i, l in enumerate(layers):
        l["ind"] = i + 1
    return {
        "tgs": 1,
        "v": "5.7.4",
        "fr": FR,
        "ip": 0,
        "op": OP,
        "w": W,
        "h": H,
        "nm": name,
        "ddd": 0,
        "assets": [],
        "layers": layers,
    }


# ----- face parts (face centered at 256, 280) -------------------------------------------------

CX, CY = 256, 284
EYE_Y = 250
EYE_DX = 62


def face(color=FACE, shade=FACE_SHADE):
    return [
        group([ellipse(CX, CY, 360, 350), stroke(INK, 14), fill(color)], "face"),
        group([ellipse(CX + 18, CY + 22, 330, 310), fill(shade)], "shade"),
    ]


def face_stack(color=FACE, shade=FACE_SHADE):
    # Face fill first (below), shade on top of it clipped visually by drawing face outline last.
    return [
        group([ellipse(CX, CY, 360, 350), stroke(INK, 14)], "outline"),
        group([ellipse(CX - 14, CY - 16, 318, 300), fill(color)], "light"),
        group([ellipse(CX, CY, 360, 350), fill(shade)], "base"),
    ]


def cheeks(o=55):
    return [
        group([ellipse(CX - 112, CY + 30, 64, 38), fill(CHEEK, o=o)], "cheekL"),
        group([ellipse(CX + 112, CY + 30, 64, 38), fill(CHEEK, o=o)], "cheekR"),
    ]


BLINK = anim([(0, [100, 100]), (68, [100, 100]), (73, [100, 8]), (78, [100, 100]), (OP, [100, 100])])


def dot_eyes(blink=True, dy=0, w=38, h=52, look=(0, 0)):
    out = []
    for sx in (-1, 1):
        x = CX + sx * EYE_DX
        out.append(
            group(
                [ellipse(0, 0, w, h), fill(INK), ellipse(-7, -10, 12, 14), fill(WHITE)][:2]
                + [group([ellipse(-8, -12, 12, 14), fill(WHITE)], "shine")],
                "eye",
                p=(x + look[0], EYE_Y + dy + look[1]),
                s=BLINK if blink else (100, 100),
            )
        )
    return out


def arc_eyes(up=True, dy=0, width=56):
    # ^ ^ (happy) or ‿ ‿ (closed / sad).
    h = -26 if up else 22
    out = []
    for sx in (-1, 1):
        x = CX + sx * EYE_DX
        d = f"M {-width/2},{8 if up else -6} C {-width/4},{h} {width/4},{h} {width/2},{8 if up else -6}"
        out.append(group([path(d), stroke(INK, 14)], "eye", p=(x, EYE_Y + dy)))
    return out


def squint_eyes():
    # > <
    out = []
    for sx in (-1, 1):
        x = CX + sx * EYE_DX
        d = f"M {-sx*22},-20 L {sx*18},0 L {-sx*22},20"
        out.append(group([path(d), stroke(INK, 14)], "eye", p=(x, EYE_Y)))
    return out


def smile(width=120, depth=46, dy=0, w=14):
    d = f"M {-width/2},0 C {-width/4},{depth} {width/4},{depth} {width/2},0"
    return group([path(d), stroke(INK, w)], "mouth", p=(CX, CY + 54 + dy))


def frown(width=100, depth=30, dy=0):
    d = f"M {-width/2},{depth/2} C {-width/4},{-depth/2} {width/4},{-depth/2} {width/2},{depth/2}"
    return group([path(d), stroke(INK, 14)], "mouth", p=(CX, CY + 70 + dy))


def flat_mouth(width=70, dx=0, dy=0, tilt=0):
    return group([path(f"M {-width/2},0 L {width/2},0"), stroke(INK, 14)], "mouth", p=(CX + dx, CY + 66 + dy), r=tilt)


def open_mouth(w=150, h=96, dy=0, scale=None):
    d = f"M {-w/2},0 L {w/2},0 C {w/2},{h} {-w/2},{h} {-w/2},0 Z"
    tongue = group([ellipse(0, h * 0.62, w * 0.5, h * 0.42), fill("#E85D5D")], "tongue")
    return group(
        [tongue, path(d), stroke(INK, 12), fill("#5A2A1A")],
        "mouth",
        p=(CX, CY + 36 + dy),
        s=scale if scale else (100, 100),
    )


def brows(angle_in=0, dy=0, w=50):
    out = []
    for sx in (-1, 1):
        x = CX + sx * EYE_DX
        out.append(group([path(f"M {-w/2},0 L {w/2},0"), stroke(INK, 12)], "brow", p=(x, EYE_Y - 52 + dy), r=sx * angle_in))
    return out


def teardrop(color=TEAR, size=1.0):
    s = size
    d = f"M 0,{-30*s} C {14*s},{-8*s} {22*s},{4*s} {22*s},{16*s} C {22*s},{30*s} {12*s},{38*s} 0,{38*s} C {-12*s},{38*s} {-22*s},{30*s} {-22*s},{16*s} C {-22*s},{4*s} {-14*s},{-8*s} 0,{-30*s} Z"
    return [path(d), stroke(INK, 8), fill(color)]


HEART_D = "M 0,-15 C -10,-35 -45,-30 -45,-5 C -45,15 -20,28 0,45 C 20,28 45,15 45,-5 C 45,-30 10,-35 0,-15 Z"

# ----- whole-sticker motions ------------------------------------------------------------------


def bounce(amount=6):
    return anim(
        [
            (0, [100, 100, 100]),
            (15, [100 + amount, 100 - amount, 100]),
            (30, [100 - amount / 2, 100 + amount, 100]),
            (45, [100, 100, 100]),
            (OP, [100, 100, 100]),
        ]
    )


def wobble(deg=5, period=60):
    kfs = []
    t = 0
    sign = 1
    kfs.append((0, 0))
    while t + period / 4 < OP:
        t += period / 4
        kfs.append((round(t), sign * deg))
        t += period / 4
        kfs.append((round(t), 0))
        sign = -sign
    kfs[-1] = (OP, 0)
    return anim(kfs)


def shake(deg=7, step=6, until=60):
    kfs = [(0, 0)]
    t, sign = 0, 1
    while t + step < until:
        t += step
        kfs.append((t, sign * deg))
        sign = -sign
    kfs.append((until, 0))
    kfs.append((OP, 0))
    return anim(kfs, ease=(0.3, 0.7))


FACE_ANCHOR = [CX, CY + 160, 0]  # bottom of the face: squash and stretch from the ground


def face_layer(shapes, s=None, r=None, p=None, a=None):
    ks = {"a": a or FACE_ANCHOR, "p": p or FACE_ANCHOR}
    if s is not None:
        ks["s"] = s
    if r is not None:
        ks["r"] = r
    return layer(shapes, "face", ks)


# ----- stickers -------------------------------------------------------------------------------


def wave():
    hand = group(
        [
            group([ellipse(-34, 14, 30, 52), stroke(INK, 10), fill(FACE)], "thumb", r=-35),
            group([rect(0, 0, 76, 96, 34), stroke(INK, 10), fill(FACE)], "palm"),
            group([path("M -18,-20 L -18,6"), path("M 2,-26 L 2,6"), path("M 22,-20 L 22,6"), stroke(FACE_SHADE, 8)], "fingers"),
        ],
        "hand",
        p=(420, 176),
        a=(0, 46),
        r=anim([(0, -14), (12, 22), (24, -14), (36, 22), (48, -14), (60, 18), (72, -8), (OP, -14)]),
    )
    body = dot_eyes() + [smile()] + cheeks() + face_stack()
    return [layer([hand]), face_layer(body, r=wobble(3))]


def happy():
    body = arc_eyes(up=True) + [smile(140, 62)] + cheeks(70) + face_stack()
    return [face_layer(body, s=bounce(8))]


def laugh():
    tears = []
    for sx, delay in ((-1, 0), (1, 10)):
        x0 = CX + sx * 150
        tears.append(
            group(
                teardrop(size=0.7),
                "tear",
                p=anim([(delay, [x0, EYE_Y]), (delay + 40, [x0 + sx * 60, EYE_Y - 40]), (delay + 41, [x0, EYE_Y]), (OP, [x0, EYE_Y])]),
                o=anim([(delay, 100), (delay + 34, 100), (delay + 40, 0), (delay + 41, 0), (OP, 0)]),
                r=sx * 50,
            )
        )
    body = squint_eyes() + [open_mouth(160, 100, scale=anim([(0, [100, 100]), (8, [100, 80]), (16, [100, 100]), (24, [100, 80]), (32, [100, 100]), (40, [100, 82]), (48, [100, 100]), (OP, [100, 100])]))] + cheeks(70) + face_stack()
    return [layer(tears), face_layer(body, r=shake(6, 6, 60), s=bounce(4))]


def side_eye():
    look = anim([(0, [14, 4]), (40, [14, 4]), (55, [-14, 4]), (95, [-14, 4]), (110, [14, 4]), (OP, [14, 4])])
    eyes = []
    for sx in (-1, 1):
        x = CX + sx * EYE_DX
        eyes.append(
            group(
                [
                    group([rect(0, -16, 86, 34, 0), fill(FACE_SHADE)], "lid"),
                    group([path("M -40,0 L 40,0"), stroke(INK, 10)], "lidline"),
                    group([ellipse(0, 0, 26, 26), fill(INK)], "pupil", p=look),
                    group([ellipse(0, 6, 80, 44), stroke(INK, 8), fill(WHITE)], "white"),
                ],
                "eye",
                p=(x, EYE_Y + 6),
            )
        )
    body = eyes + [flat_mouth(64, dx=10, tilt=-6)] + brows(-8, 6) + face_stack()
    return [face_layer(body, r=anim([(0, -3), (60, 3), (OP, -3)], ease=(0.5, 0.5)))]


def thinking():
    dots = []
    for i, (x, y, size) in enumerate(((386, 120, 22), (420, 86, 30), (462, 50, 40))):
        start = 10 + i * 14
        dots.append(
            group(
                [ellipse(0, 0, size, size), stroke(INK, 6), fill(WHITE)],
                "dot",
                p=(x, y),
                o=anim([(0, 0), (start, 0), (start + 8, 100), (96, 100), (106, 0), (OP, 0)]),
                s=anim([(0, [60, 60]), (start, [60, 60]), (start + 10, [100, 100]), (OP, [100, 100])]),
            )
        )
    body = dot_eyes(look=(10, -12)) + brows(0, 0) + [flat_mouth(48, dx=26, dy=6, tilt=-12)] + face_stack()
    return [layer(dots), face_layer(body, r=anim([(0, 0), (30, -6), (90, -6), (OP, 0)]))]


def done():
    check = group(
        [path("M -78,4 L -24,56 L 82,-58"), trim(anim([(0, 0), (8, 0), (34, 100), (OP, 100)])), stroke(WHITE, 40)],
        "check",
        p=(256, 262),
    )
    badge = group([ellipse(256, 262, 360, 360), stroke(INK, 14), fill("#34C77B")], "badge")
    shine = group([ellipse(196, 170, 90, 50), fill(WHITE, o=35)], "shine", r=-30)
    sparkles = []
    for i, (x, y) in enumerate(((96, 110), (430, 96), (448, 400))):
        start = 30 + i * 6
        sparkles.append(
            group(
                [path("M 0,-24 C 4,-6 6,-4 24,0 C 6,4 4,6 0,24 C -4,6 -6,4 -24,0 C -6,-4 -4,-6 0,-24 Z"), fill("#FFD54A")],
                "spark",
                p=(x, y),
                s=anim([(0, [0, 0]), (start, [0, 0]), (start + 10, [120, 120]), (start + 22, [80, 80]), (90, [80, 80]), (100, [0, 0]), (OP, [0, 0])]),
            )
        )
    pop = anim([(0, [70, 70, 100]), (10, [108, 108, 100]), (18, [96, 96, 100]), (26, [100, 100, 100]), (OP, [100, 100, 100])])
    return [layer(sparkles), layer([check, shine, badge], "badge", {"s": pop})]


def sorry():
    drop = group(
        teardrop(size=0.8),
        "sweat",
        p=anim([(0, [CX + 150, 150]), (60, [CX + 150, 200]), (61, [CX + 150, 150]), (OP, [CX + 150, 150])]),
        o=anim([(0, 0), (8, 100), (52, 100), (60, 0), (OP, 0)]),
    )
    body = arc_eyes(up=False, dy=6) + brows(14, 4) + [frown(70, 20, dy=-6)] + cheeks(40) + face_stack()
    bow = anim([(0, 0), (20, 14), (70, 14), (90, 0), (OP, 0)])
    return [layer([drop]), face_layer(body, r=bow)]


def celebrate():
    colors = ["#FF4D6D", "#4DA3FF", "#34C77B", "#FFB020", "#B06CFF", "#FF7A59"]
    pieces = []
    n = 14
    for i in range(n):
        ang = -math.pi / 2 + (i - (n - 1) / 2) * (math.pi * 1.2 / n)
        dist = 200 + (i % 3) * 30
        x1, y1 = 256 + math.cos(ang) * dist, 230 + math.sin(ang) * dist
        start = (i % 4) * 3
        pieces.append(
            group(
                [rect(0, 0, 18, 30, 4) if i % 2 else ellipse(0, 0, 20, 20), fill(colors[i % len(colors)])],
                "confetti",
                p=anim([(0, [256, 230]), (start, [256, 230]), (start + 50, [x1, y1]), (start + 80, [x1, y1 + 60]), (OP, [x1, y1 + 60])], ease=(0.2, 0.6)),
                r=anim([(0, 0), (start + 80, 360 * (1 if i % 2 else -1)), (OP, 360 * (1 if i % 2 else -1))]),
                o=anim([(0, 0), (start, 0), (start + 4, 100), (start + 60, 100), (start + 80, 0), (OP, 0)]),
            )
        )
    hat = group(
        [
            group([ellipse(0, -96, 26, 26), fill("#FFB020")], "pom"),
            group([path("M 0,-90 L 48,20 L -48,20 Z"), stroke(INK, 10), fill("#4DA3FF")], "cone"),
        ],
        "hat",
        p=(CX + 40, CY - 172),
        r=18,
    )
    body = [hat] + arc_eyes(up=True) + [open_mouth(130, 80)] + cheeks(70) + face_stack()
    return [layer(pieces), face_layer(body, s=bounce(7))]


def love():
    eyes = []
    beat = anim([(0, [100, 100]), (10, [125, 125]), (20, [100, 100]), (30, [120, 120]), (40, [100, 100]), (OP, [100, 100])])
    for sx in (-1, 1):
        eyes.append(group([path(HEART_D), stroke(INK, 7), fill(HEART)], "eye", p=(CX + sx * EYE_DX, EYE_Y), s=beat))
    floating = group(
        [path(HEART_D), fill(HEART, o=80)],
        "float",
        p=anim([(0, [420, 200]), (OP, [450, 60])]),
        s=(60, 60),
        o=anim([(0, 0), (20, 100), (90, 100), (OP, 0)]),
    )
    body = eyes + [smile(130, 54)] + cheeks(70) + face_stack()
    return [layer([floating]), face_layer(body, s=bounce(4))]


def cry():
    tears = []
    for sx in (-1, 1):
        for k, delay in enumerate((0, 60)):
            x = CX + sx * EYE_DX
            tears.append(
                group(
                    teardrop(size=0.6),
                    "tear",
                    p=anim([(0, [x, EYE_Y + 40]), (delay, [x, EYE_Y + 40]), (delay + 58, [x + sx * 8, EYE_Y + 190]), (OP, [x + sx * 8, EYE_Y + 190])] if delay else [(0, [x, EYE_Y + 40]), (58, [x + sx * 8, EYE_Y + 190]), (OP, [x + sx * 8, EYE_Y + 190])]),
                    o=anim([(0, 0), (delay, 0), (delay + 4, 100), (delay + 48, 100), (delay + 58, 0), (OP, 0)]),
                )
            )
    body = tears + dot_eyes(blink=False, dy=6) + brows(14, 8) + [frown(80, 30)] + face_stack()
    return [face_layer(body, s=anim([(0, [100, 100, 100]), (30, [102, 97, 100]), (60, [100, 100, 100]), (90, [102, 97, 100]), (OP, [100, 100, 100])]))]


def surprised():
    eyes = []
    for sx in (-1, 1):
        eyes.append(
            group(
                [group([ellipse(0, 4, 22, 26), fill(INK)], "pupil"), ellipse(0, 0, 70, 84), stroke(INK, 9), fill(WHITE)],
                "eye",
                p=(CX + sx * EYE_DX, EYE_Y - 4),
                s=anim([(0, [80, 80]), (8, [112, 112]), (16, [100, 100]), (OP, [100, 100])]),
            )
        )
    mouth = group(
        [ellipse(0, 0, 56, 70), stroke(INK, 12), fill("#5A2A1A")],
        "mouth",
        p=(CX, CY + 78),
        s=anim([(0, [60, 60]), (10, [110, 110]), (20, [100, 100]), (OP, [100, 100])]),
    )
    body = eyes + brows(-10, -16) + [mouth] + face_stack()
    pop = anim([(0, [100, 100, 100]), (6, [92, 108, 100]), (14, [104, 96, 100]), (22, [100, 100, 100]), (OP, [100, 100, 100])])
    return [face_layer(body, s=pop, r=shake(4, 4, 30))]


def angry():
    puffs = []
    for sx in (-1, 1):
        for k in range(2):
            start = k * 30 + (0 if sx < 0 else 14)
            x0 = CX + sx * 150
            puffs.append(
                group(
                    [ellipse(0, 0, 44, 36), ellipse(18 * sx, -14, 30, 26), fill("#E0E0E0"), ],
                    "steam",
                    p=anim([(0, [x0, 140]), (start, [x0, 140]), (start + 40, [x0 + sx * 40, 70]), (OP, [x0 + sx * 40, 70])]),
                    s=anim([(0, [40, 40]), (start, [40, 40]), (start + 40, [120, 120]), (OP, [120, 120])]),
                    o=anim([(0, 0), (start, 0), (start + 6, 100), (start + 32, 100), (start + 40, 0), (OP, 0)]),
                )
            )
    body = dot_eyes(blink=False, dy=6, h=40) + brows(-22, 18, 60) + [frown(90, 34)] + face_stack(RED_FACE, "#F0603F")
    return [layer(puffs), face_layer(body, r=shake(4, 4, 50), s=anim([(0, [100, 100, 100]), (25, [104, 98, 100]), (50, [100, 100, 100]), (OP, [100, 100, 100])]))]


def sleepy():
    zs = []
    for i in range(3):
        start = i * 30
        zs.append(
            group(
                [path("M -18,-18 L 18,-18 L -18,18 L 18,18"), stroke(INK, 10)],
                "z",
                p=anim([(0, [380, 190]), (start, [380, 190]), (start + 60, [450, 50]), (OP, [450, 50])]),
                s=anim([(0, [50, 50]), (start, [50, 50]), (start + 60, [110, 110]), (OP, [110, 110])]),
                o=anim([(0, 0), (start, 0), (start + 8, 100), (start + 50, 100), (start + 60, 0), (OP, 0)]),
                r=-12,
            )
        )
    mouth = group([ellipse(0, 0, 30, 36), stroke(INK, 10), fill("#5A2A1A")], "mouth", p=(CX + 10, CY + 80),
                  s=anim([(0, [100, 100]), (60, [120, 130]), (OP, [100, 100])], ease=(0.5, 0.5)))
    body = arc_eyes(up=False, dy=8) + [mouth] + cheeks(40) + face_stack()
    breathe = anim([(0, [100, 100, 100]), (60, [103, 97, 100]), (OP, [100, 100, 100])], ease=(0.5, 0.5))
    return [layer(zs), face_layer(body, s=breathe, r=anim([(0, -4), (60, -8), (OP, -4)], ease=(0.5, 0.5)))]


def coffee():
    steam = []
    for i, x in enumerate((206, 256, 306)):
        start = i * 20
        steam.append(
            group(
                [path("M 0,0 C -18,-16 18,-34 0,-50 C -18,-66 18,-84 0,-100"), stroke("#C9B8A8", 12)],
                "steam",
                p=anim([(0, [x, 180]), (start, [x, 180]), (start + 70, [x, 120]), (OP, [x, 120])]),
                o=anim([(0, 0), (start, 0), (start + 15, 90), (start + 55, 90), (start + 70, 0), (OP, 0)]),
            )
        )
    mug = [
        group([path("M -40,-40 C -40,-90 30,-90 30,-40 L 30,20 C 30,50 -40,50 -40,20"), stroke(INK, 14)], "handle", p=(370, 320)),
    ]
    face_on_mug = [
        group([path("M -22,8 C -12,-14 12,-14 22,8"), stroke(INK, 12)], "eye", p=(212, 320)),
        group([path("M -22,8 C -12,-14 12,-14 22,8"), stroke(INK, 12)], "eye", p=(300, 320)),
        group([path("M -26,0 C -12,22 12,22 26,0"), stroke(INK, 12)], "mouth", p=(256, 362)),
        group([ellipse(180, 352, 40, 24), fill(CHEEK, o=60)], "cheek"),
        group([ellipse(332, 352, 40, 24), fill(CHEEK, o=60)], "cheek"),
    ]
    body = [
        group([ellipse(256, 222, 196, 46), fill("#7A4A2A")], "coffee"),
        group([ellipse(256, 222, 220, 60), stroke(INK, 12), fill("#F3E3D3")], "rim"),
    ] + face_on_mug + [
        group([path("M -110,0 L -110,150 C -110,200 110,200 110,150 L 110,0 Z"), stroke(INK, 14), fill(WHITE)], "body", p=(256, 222)),
        group([ellipse(256, 410, 300, 40), fill("#000000", o=12)], "shadow"),
    ]
    return [layer(steam), layer(mug + body, "mug", {"a": [256, 410, 0], "p": [256, 410, 0], "r": wobble(3)})]


def oops():
    drop = group(
        teardrop(size=1.0),
        "sweat",
        p=anim([(0, [CX + 140, 140]), (70, [CX + 150, 220]), (71, [CX + 140, 140]), (OP, [CX + 140, 140])]),
        o=anim([(0, 0), (10, 100), (60, 100), (70, 0), (OP, 0)]),
    )
    body = arc_eyes(up=True) + brows(10, 0) + [smile(120, 40)] + cheeks(60) + face_stack()
    return [layer([drop]), face_layer(body, r=anim([(0, 0), (20, 6), (40, -4), (60, 0), (OP, 0)]))]


FLAME = "M 0,-150 C 40,-90 110,-50 104,36 C 98,110 52,146 0,146 C -52,146 -98,110 -104,36 C -110,-30 -64,-60 -44,-112 C -24,-70 -6,-66 0,-150 Z"


def fire():
    flicker = anim([(0, [100, 100]), (10, [96, 106]), (20, [104, 96]), (30, [98, 104]), (40, [102, 98]), (50, [96, 106]), (60, [100, 100]), (70, [104, 96]), (80, [97, 105]), (90, [103, 97]), (100, [98, 104]), (110, [102, 99]), (OP, [100, 100])], ease=(0.5, 0.5))
    inner = group([path(FLAME), fill("#FFE066")], "inner", p=(256, 330), s=(55, 55), a=(0, 0))
    eyes = [group([ellipse(0, 0, 22, 30), fill(INK)], "eye", p=(226, 330), s=BLINK), group([ellipse(0, 0, 22, 30), fill(INK)], "eye", p=(286, 330), s=BLINK)]
    mouth = group([path("M -16,0 C -8,12 8,12 16,0"), stroke(INK, 8)], "mouth", p=(256, 360))
    outer = group([path(FLAME), stroke(INK, 14), fill("#FF7A2F")], "outer", p=(256, 290))
    return [layer(eyes + [mouth, inner, outer], "flame", {"a": [256, 436, 0], "p": [256, 436, 0], "s": anim([(0, [100, 100, 100]), (15, [97, 104, 100]), (30, [102, 97, 100]), (45, [98, 103, 100]), (60, [100, 100, 100]), (75, [97, 104, 100]), (90, [102, 98, 100]), (105, [99, 102, 100]), (OP, [100, 100, 100])], ease=(0.5, 0.5))}),]


def heart():
    beat = anim([(0, [100, 100, 100]), (10, [116, 116, 100]), (20, [100, 100, 100]), (30, [112, 112, 100]), (44, [100, 100, 100]), (OP, [100, 100, 100])])
    big = group(
        [
            group([ellipse(-18, -8, 22, 14), fill(WHITE, o=70)], "shine", r=-35),
            path(HEART_D),
            stroke(INK, 3),
            fill(HEART),
        ],
        "heart",
        p=(256, 256),
        s=(400, 400),
    )
    return [layer([big], "heart", {"s": beat})]


def eyes():
    look = anim([(0, [0, 0]), (20, [0, 0]), (28, [22, 0]), (52, [22, 0]), (60, [-22, 0]), (84, [-22, 0]), (92, [0, 6]), (OP, [0, 0])], ease=(0.3, 0.7))
    out = []
    for x in (176, 336):
        out.append(
            group(
                [
                    group([ellipse(-8, -10, 14, 14), fill(WHITE)], "shine", p=look),
                    group([ellipse(0, 0, 62, 62), fill(INK)], "pupil", p=look),
                    ellipse(0, 0, 140, 190),
                    stroke(INK, 14),
                    fill(WHITE),
                ],
                "eye",
                p=(x, 256),
                s=anim([(0, [100, 100]), (100, [100, 100]), (105, [100, 10]), (110, [100, 100]), (OP, [100, 100])]),
            )
        )
    return [layer(out, "eyes", {"r": anim([(0, 0), (28, 3), (60, -3), (92, 0), (OP, 0)])})]


def huh():
    q = group(
        [
            group([ellipse(0, 46, 22, 22), fill(INK)], "dot"),
            path("M -30,-40 C -30,-78 30,-78 30,-40 C 30,-14 0,-14 0,16"),
            stroke(INK, 16),
        ],
        "question",
        p=anim([(0, [410, 120]), (30, [410, 100]), (60, [410, 120]), (90, [410, 100]), (OP, [410, 120])], ease=(0.5, 0.5)),
        r=anim([(0, 10), (60, -6), (OP, 10)], ease=(0.5, 0.5)),
    )
    mouth = group([path("M -30,0 C -18,-12 -6,-12 0,0 C 6,12 18,12 30,0"), stroke(INK, 12)], "mouth", p=(CX + 6, CY + 70))
    body = dot_eyes(look=(-6, 0)) + [group([path("M -26,0 L 26,0"), stroke(INK, 12)], "brow", p=(CX - EYE_DX, EYE_Y - 54), r=-14),
                                      group([path("M -26,0 L 26,0"), stroke(INK, 12)], "brow", p=(CX + EYE_DX, EYE_Y - 62), r=8)] + [mouth] + face_stack()
    return [layer([q]), face_layer(body, r=anim([(0, 0), (20, -10), (90, -10), (OP, 0)]))]


def rocket():
    flame = group(
        [path("M -26,0 C -26,46 0,80 0,104 C 0,80 26,46 26,0 Z"), stroke(INK, 8), fill("#FF9A2F")],
        "flame",
        p=(0, 64),
        a=(0, 0),
        s=anim([(0, [100, 100]), (5, [90, 130]), (10, [105, 90]), (15, [92, 125]), (20, [100, 100]), (25, [90, 130]), (30, [104, 92]), (35, [95, 120]), (40, [100, 100]), (OP, [100, 100])], ease=(0.5, 0.5)),
    )
    ship = group(
        [
            group([ellipse(0, -40, 46, 46), stroke(INK, 10), fill("#7FD1FF")], "window"),
            group([path("M 0,-150 C 50,-110 60,-40 55,60 L -55,60 C -60,-40 -50,-110 0,-150 Z"), stroke(INK, 12), fill(WHITE)], "body"),
            group([path("M -52,0 L -100,80 L -55,64 Z"), path("M 52,0 L 100,80 L 55,64 Z"), stroke(INK, 10), fill("#FF4D6D")], "fins"),
            flame,
        ],
        "rocket",
        p=anim([(0, [246, 276]), (30, [266, 256]), (60, [246, 276]), (90, [266, 256]), (OP, [246, 276])], ease=(0.5, 0.5)),
        r=45,
        s=(115, 115),
    )
    stars = []
    for i, (x, y) in enumerate(((90, 130), (130, 400), (420, 420), (440, 150), (300, 60))):
        start = i * 12
        stars.append(
            group(
                [path("M 0,-14 C 2,-4 4,-2 14,0 C 4,2 2,4 0,14 C -2,4 -4,2 -14,0 C -4,-2 -2,-4 0,-14 Z"), fill("#FFD54A")],
                "star",
                p=anim([(0, [x + 40, y - 40]), (OP, [x - 40, y + 40])], ease=(0.5, 0.5)),
                o=anim([(0, 0), (start, 0), (start + 15, 100), (start + 50, 100), (start + 65, 0), (OP, 0)]),
            )
        )
    return [layer([ship], "ship"), layer(stars, "stars")]


STICKERS = [
    ("wave", wave, "👋", "Hi", ["greeting", "hello", "挨拶", "やあ"], "to say hello or start a chat"),
    ("happy", happy, "😊", "Happy", ["happy", "glad", "嬉しい", "にこにこ"], "when something goes well or you are pleased"),
    ("laugh", laugh, "😂", "LOL", ["laugh", "funny", "爆笑", "ウケる"], "when the user says something genuinely funny"),
    ("side_eye", side_eye, "😒", "Side-eye", ["unimpressed", "呆れ", "ツッコミ", "微妙"], "a playful tease when the user says something outrageous or plays dumb"),
    ("thinking", thinking, "🤔", "Hmm", ["thinking", "pondering", "考え中", "うーん"], "while weighing a tricky question"),
    ("done", done, "✅", "Done", ["done", "success", "完了", "できた"], "to mark a finished task"),
    ("sorry", sorry, "🙏", "Sorry", ["sorry", "apology", "謝罪", "ごめん"], "to own up to a mistake"),
    ("celebrate", celebrate, "🎉", "Yay", ["celebrate", "congrats", "お祝い", "やった"], "to celebrate a win, launch or milestone"),
    ("love", love, "😍", "Love it", ["love", "adore", "大好き", "最高"], "when the user shares something lovely"),
    ("cry", cry, "😢", "Sad", ["sad", "crying", "悲しい", "ぴえん"], "to sympathize with a small disappointment"),
    ("surprised", surprised, "😮", "Whoa", ["surprised", "shocked", "びっくり", "えっ"], "at unexpected news"),
    ("angry", angry, "😠", "Grr", ["angry", "annoyed", "怒り", "むかっ"], "mock anger at a stubborn bug or a cheeky remark"),
    ("sleepy", sleepy, "😴", "Sleepy", ["sleepy", "tired", "眠い", "おやすみ"], "to say good night or that it is late"),
    ("coffee", coffee, "☕", "Coffee break", ["break", "relax", "休憩", "コーヒー"], "to suggest a break"),
    ("oops", oops, "😅", "Oops", ["oops", "awkward", "やっちゃった", "汗"], "after a small slip or an awkward moment"),
    ("fire", fire, "🔥", "On fire", ["fire", "hype", "熱い", "やる気"], "for hype, momentum or a great streak"),
    ("heart", heart, "❤️", "Heart", ["thanks", "love", "感謝", "ハート"], "to thank the user warmly"),
    ("eyes", eyes, "👀", "Looking", ["looking", "curious", "じー", "気になる"], "when curious or watching something closely"),
    ("huh", huh, "❓", "Huh?", ["confused", "question", "はてな", "困惑"], "when something does not make sense"),
    ("rocket", rocket, "🚀", "Ship it", ["launch", "ship", "リリース", "出発"], "to cheer a deploy, launch or fresh start"),
]


def toml_str(s):
    return json.dumps(s, ensure_ascii=False)


def main():
    os.makedirs(OUT, exist_ok=True)
    lines = ['[pack]', 'id = "oort-basic"', 'name = "Oort Basic"', 'version = "1"', ""]
    for sid, fn, emoji, label, mood, when in STICKERS:
        data = lottie(sid, fn())
        raw = json.dumps(data, separators=(",", ":"), ensure_ascii=False).encode()
        with open(os.path.join(OUT, f"{sid}.tgs"), "wb") as f:
            # mtime=0: reproducible bytes.
            f.write(gzip.compress(raw, compresslevel=9, mtime=0))
        lines += [
            "[[stickers]]",
            f"id = {toml_str(sid)}",
            f"file = {toml_str(sid + '.tgs')}",
            f"label = {toml_str(label)}",
            f"emoji = {toml_str(emoji)}",
            f"mood = [{', '.join(toml_str(m) for m in mood)}]",
            f"when = {toml_str(when)}",
            "",
        ]
    with open(os.path.join(OUT, "pack.toml"), "w", encoding="utf-8") as f:
        f.write("# Generated by gen_oort_basic.py — edit the script, not this file.\n")
        f.write("\n".join(lines))


if __name__ == "__main__":
    main()
