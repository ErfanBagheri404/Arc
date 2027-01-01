#!/usr/bin/env python3
"""Append tool glyphs from assets/lucide to src/platform/glyphs.rs without touching existing glyphs."""
import re, sys
from pathlib import Path
ROOT = Path(__file__).resolve().parent.parent
sys.path.insert(0, str(ROOT / "tools"))
import gen_glyphs as g

NEW = {
    "rocket": "rocket",
    "type": "type",
    "qr-code": "qr-code",
    "signature": "signature",
    "text-select": "text-select",
    "scan-eye": "scan-eye",
    "wrench": "wrench",
    "volume-x": "volume-x",
}
OUT = ROOT / "src" / "platform" / "glyphs.rs"
text = OUT.read_text(encoding="utf-8")
consts, rows = [], []
for name, stem in NEW.items():
    if f'name: "{name}"' in text:
        continue
    svg = (ROOT / "assets" / "lucide" / f"{stem}.svg").read_text(encoding="utf-8")
    body = re.search(r"<svg[^>]*>(.*)</svg>", svg, re.S).group(1)
    subs = []
    for el in re.finditer(r"<(path|circle|line|rect|polyline|polygon)\b([^>]*)/?>", body):
        subs.extend(g.element_polylines(el))
    arms = []
    for idx, (pts, closed) in enumerate(subs):
        const = f"{name.replace('-', '_').upper()}_{idx}"
        body_pts = ", ".join(f"[{g.fmt(p[0])}, {g.fmt(p[1])}]" for p in pts)
        consts.append(f"const {const}: &[[f32; 2]] = &[{body_pts}];")
        arms.append(f"Shape::Stroke({const}, {'true' if closed else 'false'})")
    rows.append(f"    Glyph {{ name: \"{name}\", shapes: &[{', '.join(arms)}] }},")

marker = "\npub static GLYPHS: &[Glyph] = &[\n"
if marker not in text:
    sys.exit("marker not found")
text = text.replace(marker, "\n" + "\n".join(consts) + "\n" + marker, 1)
end = "\n];\n\n#[cfg(test)]"
if end not in text:
    sys.exit("end marker not found")
text = text.replace(end, "\n" + "\n".join(rows) + end, 1)
OUT.write_text(text, encoding="utf-8")
print(f"appended {len(rows)} glyphs")
