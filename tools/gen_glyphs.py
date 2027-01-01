#!/usr/bin/env python3
"""Regenerate src/platform/glyphs.rs from assets/lucide/*.svg.

The overlay draws its icons as polylines (Direct2D strokes one figure per
subpath; no font, no image atlas), so every SVG primitive is flattened here
into points on a 0..1 box. Bezier and arc segments are sampled densely enough
for a 17 px dock icon and no denser.

Usage: python tools/gen_glyphs.py
"""
import math
import re
import sys
from pathlib import Path

ROOT = Path(__file__).resolve().parent.parent
SRC = ROOT / "assets" / "lucide"
OUT = ROOT / "src" / "platform" / "glyphs.rs"

# UI glyph name -> lucide file stem. The left side is what src/ui asks for.
MAP = {
    "home": "house",
    "note": "music",
    "chart": "chart-column",
    "hourglass": "hourglass",
    "clipboard": "clipboard",
    "drop": "droplet",
    "leaf": "leaf",
    "bolt": "zap",
    "plug": "plug",
    "calendar": "calendar",
    "tray": "inbox",
    "terminal": "terminal",
    "settings": "settings",
    "pin": "pin",
    "trash": "trash",
    "star": "star",
    "eye": "eye",
    "image": "image",
    "dropper": "pipette",
    "cloud": "cloud",
    "battery": "battery",
    "wifi": "wifi",
    "lock": "lock",
    "bluetooth": "bluetooth",
    "sun": "sun",
    "chevron-right": "chevron-right",
    "chevron-left": "chevron-left",
    "moon": "moon",
    "video": "video",
    "grid": "layout-grid",
    "bell": "bell",
    "refresh": "refresh-cw",
    "speaker": "volume-2",
    "play": "play",
    "pause": "pause",
    "prev": "skip-back",
    "next": "skip-forward",
    "check": "check",
    "reset": "rotate-ccw",
    "x": "x",
    "camera": "camera",
    "aperture": "aperture",
    "camera-off": "camera-off",
    "search": "search",
    "info": "info",
    "waveform": "audio-lines",
    "sliders": "sliders-horizontal",
    "paw": "paw-print",
    "sparkles": "sparkles",
    "palette": "palette",
    "timer": "timer",
    "monitor": "monitor",
    "chevron-down": "chevron-down",
    "pencil": "pencil",
    "scan-text": "scan-text",
    "scan-search": "scan-search",
    "qr-code": "qr-code",
    "type": "type",
    "folder": "folder",
    "copy": "copy",
    "arrow-up-right": "arrow-up-right",
    "align-left": "align-left",
    "paragraph": "paragraph",
    "list-box": "list-box",
}

# Solid silhouettes: transport marks read better filled than as 1 px strokes.
FILLED = {"play", "pause", "prev", "next"}

# Hand-drawn marks with no Lucide source, in the same 24-unit SVG box as the
# Lucide files. `battery-bolt` is SF Symbols' `bolt.fill` proportions; the path
# is square so a square layout box draws a square mark. Kept here so a regen
# does not drop it.
CUSTOM = {
    "battery-bolt": [
        (
            [
                (14.88, 2.16),
                (1.92, 13.6392),
                (10.08, 13.6392),
                (8.16, 21.84),
                (21.6, 10.3608),
                (13.2, 10.3608),
            ],
            True,
        )
    ],
}

VIEW = 24.0
TOL = 0.25  # max deviation of a flattened curve, in 24-unit space


def flatten(p0, pts):
    return pts


def cubic(p0, p1, p2, p3):
    n = steps([p0, p1, p2, p3])
    return [
        (
            (1 - t) ** 3 * p0[0] + 3 * (1 - t) ** 2 * t * p1[0] + 3 * (1 - t) * t * t * p2[0] + t ** 3 * p3[0],
            (1 - t) ** 3 * p0[1] + 3 * (1 - t) ** 2 * t * p1[1] + 3 * (1 - t) * t * t * p2[1] + t ** 3 * p3[1],
        )
        for t in (i / n for i in range(1, n + 1))
    ]


def quad(p0, p1, p2):
    n = steps([p0, p1, p2])
    return [
        ((1 - t) ** 2 * p0[0] + 2 * (1 - t) * t * p1[0] + t * t * p2[0],
         (1 - t) ** 2 * p0[1] + 2 * (1 - t) * t * p1[1] + t * t * p2[1])
        for t in (i / n for i in range(1, n + 1))
    ]


def steps(pts):
    """Segment count from the control polygon length: ~1 sample per 1.5 units."""
    length = sum(math.dist(a, b) for a, b in zip(pts, pts[1:]))
    return max(3, min(24, int(math.ceil(length / 1.5))))


def arc(p0, rx, ry, phi_deg, large, sweep, p1):
    """SVG endpoint arc -> center parameterization -> sampled points."""
    if p0 == p1:
        return []
    rx, ry = abs(rx), abs(ry)
    if rx == 0 or ry == 0:
        return [p1]
    phi = math.radians(phi_deg)
    dx, dy = (p0[0] - p1[0]) / 2, (p0[1] - p1[1]) / 2
    x1 = math.cos(phi) * dx + math.sin(phi) * dy
    y1 = -math.sin(phi) * dx + math.cos(phi) * dy
    lam = (x1 * x1) / (rx * rx) + (y1 * y1) / (ry * ry)
    if lam > 1:
        rx, ry = rx * math.sqrt(lam), ry * math.sqrt(lam)
    num = rx * rx * ry * ry - rx * rx * y1 * y1 - ry * ry * x1 * x1
    den = rx * rx * y1 * y1 + ry * ry * x1 * x1
    coef = math.sqrt(max(0.0, num / den)) if den else 0.0
    if large == sweep:
        coef = -coef
    cx1, cy1 = coef * rx * y1 / ry, -coef * ry * x1 / rx
    cx = math.cos(phi) * cx1 - math.sin(phi) * cy1 + (p0[0] + p1[0]) / 2
    cy = math.sin(phi) * cx1 + math.cos(phi) * cy1 + (p0[1] + p1[1]) / 2

    def ang(ux, uy, vx, vy):
        a = math.atan2(ux * vy - uy * vx, ux * vx + uy * vy)
        return a

    t1 = ang(1, 0, (x1 - cx1) / rx, (y1 - cy1) / ry)
    dt = ang((x1 - cx1) / rx, (y1 - cy1) / ry, (-x1 - cx1) / rx, (-y1 - cy1) / ry)
    if not sweep and dt > 0:
        dt -= 2 * math.pi
    elif sweep and dt < 0:
        dt += 2 * math.pi
    n = max(3, min(24, int(math.ceil(abs(dt) * max(rx, ry) / 1.5))))
    out = []
    for i in range(1, n + 1):
        t = t1 + dt * i / n
        out.append((
            cx + rx * math.cos(t) * math.cos(phi) - ry * math.sin(t) * math.sin(phi),
            cy + rx * math.cos(t) * math.sin(phi) + ry * math.sin(t) * math.cos(phi),
        ))
    return out


NUM = re.compile(r"[-+]?(?:\d*\.\d+|\d+\.?)(?:[eE][-+]?\d+)?")


def tokenize(d):
    """Split a path `d` into (command, [args]) groups.

    Arc flags may be written flush against their neighbours (`a1.5 1.5 0 00-2.4-1.5`),
    so the scanner reads them one character at a time instead of trusting a
    whitespace/'-' split.
    """
    argc = {"M": 2, "L": 2, "H": 1, "V": 1, "C": 6, "S": 4, "Q": 4, "T": 2, "A": 7, "Z": 0}
    out, i, cmd = [], 0, None
    while i < len(d):
        if d[i].isalpha():
            cmd = d[i]
            i += 1
            if cmd.upper() == "Z":
                out.append((cmd, []))
                continue
        if cmd is None:
            i += 1
            continue
        args = []
        for k in range(argc[cmd.upper()]):
            while i < len(d) and d[i] in " ,\t\n\r":
                i += 1
            if cmd.upper() == "A" and k in (3, 4):
                args.append(float(d[i]))
                i += 1
                continue
            m = NUM.match(d, i)
            if not m:
                return out
            args.append(float(m.group()))
            i = m.end()
        out.append((cmd, args))
        # A moveto run implies lineto for the pairs that follow.
        if cmd == "M":
            cmd = "L"
        elif cmd == "m":
            cmd = "l"
    return out


def path_polylines(d):
    """Flatten one `d` attribute into a list of (points, closed)."""
    subs, pts = [], []
    cur = start_at = (0.0, 0.0)
    prev_c, prev_q = None, None
    for c, vals in tokenize(d):
        cmd, rel = c.upper(), c.islower()
        if cmd == "Z":
            if pts:
                subs.append((pts, True))
                pts = [start_at]
            cur, prev_c, prev_q = start_at, None, None
        elif cmd == "M":
            pt = (cur[0] + vals[0], cur[1] + vals[1]) if rel else (vals[0], vals[1])
            if pts:
                subs.append((pts, False))
            pts, cur, start_at = [pt], pt, pt
            prev_c = prev_q = None
        elif cmd == "L":
            pt = (cur[0] + vals[0], cur[1] + vals[1]) if rel else (vals[0], vals[1])
            pts.append(pt)
            cur, prev_c, prev_q = pt, None, None
        elif cmd == "H":
            pt = (cur[0] + vals[0], cur[1]) if rel else (vals[0], cur[1])
            pts.append(pt)
            cur, prev_c, prev_q = pt, None, None
        elif cmd == "V":
            pt = (cur[0], cur[1] + vals[0]) if rel else (cur[0], vals[0])
            pts.append(pt)
            cur, prev_c, prev_q = pt, None, None
        elif cmd == "C":
            p1 = (cur[0] + vals[0], cur[1] + vals[1]) if rel else (vals[0], vals[1])
            p2 = (cur[0] + vals[2], cur[1] + vals[3]) if rel else (vals[2], vals[3])
            p3 = (cur[0] + vals[4], cur[1] + vals[5]) if rel else (vals[4], vals[5])
            pts.extend(cubic(cur, p1, p2, p3))
            cur, prev_c, prev_q = p3, p2, None
        elif cmd == "S":
            p1 = (2 * cur[0] - prev_c[0], 2 * cur[1] - prev_c[1]) if prev_c else cur
            p2 = (cur[0] + vals[0], cur[1] + vals[1]) if rel else (vals[0], vals[1])
            p3 = (cur[0] + vals[2], cur[1] + vals[3]) if rel else (vals[2], vals[3])
            pts.extend(cubic(cur, p1, p2, p3))
            cur, prev_c, prev_q = p3, p2, None
        elif cmd == "Q":
            p1 = (cur[0] + vals[0], cur[1] + vals[1]) if rel else (vals[0], vals[1])
            p2 = (cur[0] + vals[2], cur[1] + vals[3]) if rel else (vals[2], vals[3])
            pts.extend(quad(cur, p1, p2))
            cur, prev_c, prev_q = p2, None, p1
        elif cmd == "T":
            p1 = (2 * cur[0] - prev_q[0], 2 * cur[1] - prev_q[1]) if prev_q else cur
            p2 = (cur[0] + vals[0], cur[1] + vals[1]) if rel else (vals[0], vals[1])
            pts.extend(quad(cur, p1, p2))
            cur, prev_c, prev_q = p2, None, p1
        elif cmd == "A":
            rx, ry, rot, large, sweep = vals[:5]
            pt = (cur[0] + vals[5], cur[1] + vals[6]) if rel else (vals[5], vals[6])
            pts.extend(arc(cur, rx, ry, rot, int(large), int(sweep), pt))
            cur, prev_c, prev_q = pt, None, None
    if pts:
        subs.append((pts, False))
    # A lone duplicate point adds nothing.
    return [(p, c) for p, c in subs if len(p) >= 2]


def element_polylines(el):
    """One SVG child element -> list of (points, closed)."""
    kind = el.group(1)
    attrs = dict(re.findall(r'([a-z-]+)="([^"]*)"', el.group(0)))
    num = lambda k, d=0.0: float(attrs.get(k, d))
    if kind == "path":
        return path_polylines(attrs.get("d", ""))
    if kind == "circle":
        cx, cy, r = num("cx"), num("cy"), num("r")
        pts = [(cx + r * math.cos(a), cy + r * math.sin(a))
               for a in (i * 2 * math.pi / max(8, int(r * 8)) for i in range(int(max(8, int(r * 8)))))]
        return [(pts, True)]
    if kind == "line":
        return [([(num("x1"), num("y1")), (num("x2"), num("y2"))], False)]
    if kind == "rect":
        return rect_polylines(num("x"), num("y"), num("width"), num("height"), num("rx", -1), num("ry", -1))
    if kind in ("polyline", "polygon"):
        raw = [float(v) for v in NUM.findall(attrs.get("points", ""))]
        pts = list(zip(raw[0::2], raw[1::2]))
        return [(pts, kind == "polygon")]
    return []


def rect_polylines(x, y, w, h, rx, ry):
    if rx < 0:
        rx = ry
    if ry < 0:
        ry = rx
    rx, ry = min(rx, w / 2), min(ry if ry else rx, h / 2)
    if rx <= 0:
        return [([(x, y), (x + w, y), (x + w, y + h), (x, y + h)], True)]
    pts = []
    corners = [
        ((x + w - rx, y + ry), -math.pi / 2, 0.0),
        ((x + w - rx, y + h - ry), 0.0, math.pi / 2),
        ((x + rx, y + h - ry), math.pi / 2, math.pi),
        ((x + rx, y + ry), math.pi, 3 * math.pi / 2),
    ]
    for (cx, cy), a0, a1 in corners:
        n = 4
        for i in range(n + 1):
            a = a0 + (a1 - a0) * i / n
            pts.append((cx + rx * math.cos(a), cy + ry * math.sin(a)))
    return [(pts, True)]


def fmt(v):
    s = f"{v / VIEW:.4f}".rstrip("0").rstrip(".")
    return "0.0" if s in ("", "-0.0", "0") else s


def main():
    entries = []
    for name, stem in MAP.items():
        svg = (SRC / f"{stem}.svg").read_text(encoding="utf-8")
        body = re.search(r"<svg[^>]*>(.*)</svg>", svg, re.S).group(1)
        subs = []
        for el in re.finditer(r"<(path|circle|line|rect|polyline|polygon)\b([^>]*)/?>", body):
            try:
                subs.extend(element_polylines(el))
            except Exception as e:
                sys.exit(f"{stem}: {el.group(0)[:200]} -> {e}")
        if not subs:
            sys.exit(f"{stem}: no drawable shapes")
        filled = name in FILLED
        entries.append((name, filled, subs))
    for name, subs in CUSTOM.items():
        entries.append((name, True, subs))

    lines = [
        "//! Icon outlines, generated by `tools/gen_glyphs.py` from",
        "//! `assets/lucide/*.svg` — do not edit by hand.",
        "//!",
        "//! Source: Lucide (https://lucide.dev), ISC licence, see",
        "//! `assets/lucide/LICENSE`. Points live on a 0..1 box; the renderer",
        "//! scales them into the glyph rect and strokes at `STROKE`.",
        "",
        "/// Stroke width as a fraction of the glyph's shorter side.",
        "/// Lucide draws at 2/24, and a 17 px dock icon wants the same weight.",
        "pub const STROKE: f32 = 2.0 / 24.0;",
        "",
        "/// One subpath: a stroke polyline, or a filled outline.",
        "pub enum Shape {",
        "    Stroke(&'static [[f32; 2]], bool),",
        "    Fill(&'static [[f32; 2]]),",
        "}",
        "",
        "pub struct Glyph {",
        "    pub name: &'static str,",
        "    pub shapes: &'static [Shape],",
        "}",
        "",
        "pub fn find(name: &str) -> Option<&'static [Shape]> {",
        "    GLYPHS.iter().find(|g| g.name == name).map(|g| g.shapes)",
        "}",
        "",
    ]
    consts, rows = [], []
    for name, filled, subs in entries:
        arms = []
        for idx, (pts, closed) in enumerate(subs):
            const = f"{name.replace('-', '_').upper()}_{idx}"
            body_pts = ", ".join(f"[{fmt(p[0])}, {fmt(p[1])}]" for p in pts)
            consts.append(f"const {const}: &[[f32; 2]] = &[{body_pts}];")
            if filled:
                arms.append(f"Shape::Fill({const})")
            else:
                arms.append(f"Shape::Stroke({const}, {'true' if closed else 'false'})")
        rows.append(f"    Glyph {{ name: \"{name}\", shapes: &[{', '.join(arms)}] }},")
    lines.extend(consts)
    lines.extend(["", "pub static GLYPHS: &[Glyph] = &["])
    lines.extend(rows)
    lines.extend(
        [
            "];",
            "",
            "#[cfg(test)]",
            "mod tests {",
            "    use super::*;",
            "",
            "    #[test]",
            "    fn battery_bolt_path_is_square() {",
            "        let xs = BATTERY_BOLT_0",
            "            .iter()",
            "            .map(|p| p[0])",
            "            .fold((1.0f32, 0.0f32), |(lo, hi), x| (lo.min(x), hi.max(x)));",
            "        let ys = BATTERY_BOLT_0",
            "            .iter()",
            "            .map(|p| p[1])",
            "            .fold((1.0f32, 0.0f32), |(lo, hi), y| (lo.min(y), hi.max(y)));",
            "        assert!(",
            "            ((xs.1 - xs.0) - (ys.1 - ys.0)).abs() < 1e-3,",
            "            \"bolt path must be square\"",
            "        );",
            "    }",
            "}",
            "",
        ]
    )
    OUT.write_text("\n".join(lines), encoding="utf-8")
    print(f"{OUT.relative_to(ROOT)}: {len(entries)} glyphs")


if __name__ == "__main__":
    main()
