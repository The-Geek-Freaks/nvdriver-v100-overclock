"""Build the README graphics of the fork from the measured numbers.

  make_graphics.py <data.json> <repo>/docs/img

Writes hero.svg, llm-benchmark.svg and vf-curve.svg. Colours are the validated
two-slot categorical pair (blue = this fork, orange = the proprietary driver),
each with its dark-mode step; text uses the text inks, never a series colour.
"""
import json
import pathlib
import sys
from xml.sax.saxutils import escape

FONT = 'system-ui, -apple-system, "Segoe UI", Helvetica, Arial, sans-serif'

STYLE = """
  .surface { fill: #ffffff; }
  .ink { fill: #191919; }
  .ink2 { fill: #666666; }
  .grid { stroke: #e7e7e7; }
  .axis { stroke: #c2c2c2; }
  .fork { fill: #257de0; }
  .stock { fill: #f47230; }
  .forkline { stroke: #257de0; }
  .band { fill: #257de0; fill-opacity: 0.08; }
  .ring { stroke: #ffffff; }
  .limit { stroke: #666666; }
  @media (prefers-color-scheme: dark) {
    .surface { fill: #191919; }
    .ink { fill: #efefef; }
    .ink2 { fill: #9c9c9c; }
    .grid { stroke: #303030; }
    .axis { stroke: #474747; }
    .fork { fill: #338ced; }
    .stock { fill: #e76624; }
    .forkline { stroke: #338ced; }
    .band { fill: #338ced; fill-opacity: 0.12; }
    .ring { stroke: #191919; }
    .limit { stroke: #9c9c9c; }
  }
"""


def text(x, y, s, cls="ink", size=14, weight=400, anchor="start"):
    return '<text x="%s" y="%s" class="%s" font-size="%s" font-weight="%s" text-anchor="%s">%s</text>' % (
        x, y, cls, size, weight, anchor, escape(s))


def svg(width, height, body, label):
    return ('<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 %d %d" width="%d" height="%d" role="img" '
            'aria-label="%s" font-family=\'%s\'>\n<style>%s</style>\n'
            '<rect class="surface" width="%d" height="%d" rx="12"/>\n%s\n</svg>\n') % (
                width, height, width, height, escape(label), FONT, STYLE, width, height, "\n".join(body))


def bar_right(x, y, w, h, cls, r=4):
    """Bar from a left baseline: square at the baseline, rounded at the data end."""
    r = min(r, w)
    return ('<path class="%s" d="M%.1f %.1f h%.1f a%d %d 0 0 1 %d %d v%.1f a%d %d 0 0 1 -%d %d h-%.1f z"/>'
            % (cls, x, y, w - r, r, r, r, r, h - 2 * r, r, r, r, r, w - r))


def benchmark(data):
    rows = data["benchmark"]
    width, left, right = 880, 268, 150
    row_h, top = 46, 112
    plot_w = width - left - right
    xmax = 70.0
    height = top + row_h * len(rows) + 62
    base = rows[0]["mean"]
    b = [text(28, 40, "LLM decode speed on 8x Tesla V100", size=20, weight=600),
         text(28, 64, "Completion tokens per second, mean of full benchmark runs. Higher is better.", "ink2", 13),
         '<rect class="stock" x="28" y="79" width="12" height="12" rx="2"/>',
         text(46, 90, "NVIDIA proprietary driver", "ink2", 13),
         '<rect class="fork" x="222" y="79" width="12" height="12" rx="2"/>',
         text(240, 90, "nvidia_rs (this fork)", "ink2", 13)]
    for tick in (0, 20, 40, 60):
        x = left + plot_w * tick / xmax
        b.append('<line class="%s" x1="%.1f" y1="%d" x2="%.1f" y2="%d" stroke-width="1"/>' % (
            "axis" if tick == 0 else "grid", x, top - 6, x, top + row_h * len(rows)))
        b.append(text(x, top + row_h * len(rows) + 20, str(tick), "ink2", 12, anchor="middle"))
    b.append(text(left + plot_w / 2, top + row_h * len(rows) + 44, "tokens per second", "ink2", 12, anchor="middle"))
    for i, row in enumerate(rows):
        y = top + i * row_h
        b.append(text(left - 14, y + 15, row["clocks"], "ink", 14, 600, "end"))
        b.append(text(left - 14, y + 31, row["note"], "ink2", 12, anchor="end"))
        w = plot_w * row["mean"] / xmax
        b.append(bar_right(left, y + 6, w, 22, "stock" if row["driver"] == "stock" else "fork"))
        label = "%.1f" % row["mean"]
        b.append(text(left + w + 10, y + 22, label, "ink", 15, 600))
        if i:
            gain = (row["mean"] / base - 1) * 100
            b.append(text(left + w + 10 + 9.2 * len(label) + 6, y + 22, "%+.0f %%" % gain, "ink2", 13))
    return svg(width, height, b, "Bar chart: " + "; ".join("%s %s: %.1f tokens per second" % (
        "NVIDIA driver" if r["driver"] == "stock" else "nvidia_rs", r["clocks"], r["mean"]) for r in rows))


def vf_curve(data):
    pts = data["vf_curve"]["points"]            # [MHz, mV]
    ceiling = data["vf_curve"]["ceiling_mv"]
    width, height = 880, 430
    left, right, top, bottom = 76, 40, 92, 62
    pw, ph = width - left - right, height - top - bottom
    x0, x1, y0, y1 = 1250.0, 1780.0, 700.0, 1150.0
    mv = lambda v: ("%.2f" % v).rstrip("0").rstrip(".")
    px = lambda v: left + pw * (v - x0) / (x1 - x0)
    py = lambda v: top + ph * (1 - (v - y0) / (y1 - y0))
    b = [text(28, 40, "Voltage follows the card's own curve", size=20, weight=600),
         text(28, 64, data["vf_curve"]["caption"], "ink2", 13)]
    band = data["vf_curve"].get("band") or []    # [MHz, lowest card mV, highest card mV]
    if band:
        upper = " ".join("%.1f,%.1f" % (px(m), py(hi)) for m, _, hi in band)
        lower = " ".join("%.1f,%.1f" % (px(m), py(lo)) for m, lo, _ in reversed(band))
        b.append('<polygon class="band" points="%s %s"/>' % (upper, lower))
    for v in (700, 800, 900, 1000, 1100):
        b.append('<line class="grid" x1="%d" y1="%.1f" x2="%d" y2="%.1f" stroke-width="1"/>' % (left, py(v), left + pw, py(v)))
        b.append(text(left - 10, py(v) + 4, "%d" % v, "ink2", 12, anchor="end"))
    for v in (1300, 1400, 1500, 1600, 1700):
        b.append(text(px(v), top + ph + 20, str(v), "ink2", 12, anchor="middle"))
    b.append('<line class="axis" x1="%d" y1="%d" x2="%d" y2="%d" stroke-width="1"/>' % (left, top + ph, left + pw, top + ph))
    b.append(text(left + pw / 2, top + ph + 46, "core clock (MHz)", "ink2", 12, anchor="middle"))
    b.append(text(left - 10, top - 12, "mV", "ink2", 12, anchor="end"))
    # the two limits
    b.append('<line class="limit" x1="%.1f" y1="%d" x2="%.1f" y2="%d" stroke-width="1"/>' % (px(1530), top, px(1530), top + ph))
    b.append(text(px(1530) - 10, py(985), "The NVIDIA driver stops here", "ink2", 12, anchor="end"))
    b.append(text(px(1530) - 10, py(985) + 18, "1530 MHz", "ink", 13, 600, "end"))
    b.append(text(px(1530) + 10, top + ph - 12, "opened by this fork", "ink2", 12))
    b.append('<line class="limit" x1="%d" y1="%.1f" x2="%d" y2="%.1f" stroke-width="1"/>' % (left, py(ceiling), left + pw, py(ceiling)))
    b.append(text(left + 8, py(ceiling) - 8, "NVIDIA's own voltage ceiling in the PMU, %s mV. The fork never goes above it." % mv(ceiling), "ink2", 12))
    path = " ".join("%s%.1f %.1f" % ("M" if i == 0 else "L", px(m), py(v)) for i, (m, v) in enumerate(pts))
    b.append('<path class="forkline" d="%s" fill="none" stroke-width="2" stroke-linejoin="round" stroke-linecap="round"/>' % path)
    for m, v in pts:
        b.append('<circle class="fork ring" cx="%.1f" cy="%.1f" r="5" stroke-width="2"/>' % (px(m), py(v)))
    m, v = pts[0]
    b.append(text(px(m) + 10, py(v) + 20, "%d MHz at %d mV" % (m, int(v + 0.5)), "ink", 13, 600))
    m, v = pts[-1]
    b.append(text(px(m) - 44, py(v) + 14, "%d MHz at %d mV" % (m, int(v + 0.5)), "ink", 13, 600, "end"))
    return svg(width, height, b, "Line chart of rail voltage against core clock: " + ", ".join(
        "%d MHz %.2f mV" % (m, v) for m, v in pts))


def scaling(data):
    """Two panels on one tokens/s scale: against the core clock, against the HBM2 clock."""
    s = data["scaling"]
    width, height = 880, 400
    top, bottom, gap = 104, 62, 64
    left, right = 62, 28
    pw = (width - left - right - gap) / 2.0
    ph = height - top - bottom
    y0, y1 = s["y_range"]
    py = lambda v: top + ph * (1 - (v - y0) / (y1 - y0))
    b = [text(28, 40, "Where the extra clock still pays off", size=20, weight=600),
         text(28, 64, s["caption"], "ink2", 13)]
    panels = (("core", "core clock (MHz), HBM2 at %s MHz" % s["core_at_hbm"], s["core"], s["core_range"], 1530.0),
              ("hbm", "HBM2 clock (MHz), core at top of curve", s["hbm"], s["hbm_range"], 877.5))
    for index, (key, label, pts, (x0, x1), limit) in enumerate(panels):
        ox = left + index * (pw + gap)
        px = lambda v, ox=ox, x0=x0, x1=x1: ox + pw * (v - x0) / (x1 - x0)
        for v in s["y_ticks"]:
            b.append('<line class="grid" x1="%.1f" y1="%.1f" x2="%.1f" y2="%.1f" stroke-width="1"/>' % (ox, py(v), ox + pw, py(v)))
            if index == 0:
                b.append(text(ox - 10, py(v) + 4, "%d" % v, "ink2", 12, anchor="end"))
        b.append('<line class="axis" x1="%.1f" y1="%d" x2="%.1f" y2="%d" stroke-width="1"/>' % (ox, top + ph, ox + pw, top + ph))
        for v in s[key + "_ticks"]:
            b.append(text(px(v), top + ph + 20, ("%g" % v), "ink2", 12, anchor="middle"))
        b.append(text(ox + pw / 2, top + ph + 46, label, "ink2", 12, anchor="middle"))
        b.append('<line class="limit" x1="%.1f" y1="%d" x2="%.1f" y2="%d" stroke-width="1"/>' % (px(limit), top, px(limit), top + ph))
        b.append(text(px(limit) + 8, top + ph - 10, "NVIDIA driver's limit", "ink2", 12))
        path = " ".join("%s%.1f %.1f" % ("M" if i == 0 else "L", px(m), py(v)) for i, (m, v) in enumerate(pts))
        b.append('<path class="forkline" d="%s" fill="none" stroke-width="2" stroke-linejoin="round" stroke-linecap="round"/>' % path)
        for m, v in pts:
            b.append('<circle class="fork ring" cx="%.1f" cy="%.1f" r="5" stroke-width="2"/>' % (px(m), py(v)))
        m, v = pts[0]
        b.append(text(px(m) + 10, py(v) + 20, "%.1f" % v, "ink", 13, 600))
        m, v = pts[-1]
        b.append(text(px(m) - 2, py(v) - 12, "%.1f" % v, "ink", 13, 600, "end"))
    b.append(text(left - 10, top - 14, "tokens/s", "ink2", 12, anchor="end"))
    return svg(width, height, b, "Two line charts of tokens per second: against core clock " + ", ".join(
        "%d MHz %.1f" % (m, v) for m, v in s["core"]) + "; against HBM2 clock " + ", ".join(
        "%g MHz %.1f" % (m, v) for m, v in s["hbm"]))


def power(data):
    """Tokens per second against power at the wall, one point per core clock."""
    p = data["power"]
    pts = p["points"]                           # [watts, tokens/s, label]
    width, height = 880, 400
    left, right, top, bottom = 62, 40, 106, 62
    pw, ph = width - left - right, height - top - bottom
    x0, x1 = p["x_range"]
    y0, y1 = p["y_range"]
    px = lambda v: left + pw * (v - x0) / (x1 - x0)
    py = lambda v: top + ph * (1 - (v - y0) / (y1 - y0))
    b = [text(28, 40, "What the extra clock costs at the wall", size=20, weight=600),
         text(28, 64, p["caption"], "ink2", 13)]
    for v in p["y_ticks"]:
        b.append('<line class="grid" x1="%d" y1="%.1f" x2="%d" y2="%.1f" stroke-width="1"/>' % (left, py(v), left + pw, py(v)))
        b.append(text(left - 10, py(v) + 4, "%d" % v, "ink2", 12, anchor="end"))
    for v in p["x_ticks"]:
        b.append(text(px(v), top + ph + 20, "%d" % v, "ink2", 12, anchor="middle"))
    b.append('<line class="axis" x1="%d" y1="%d" x2="%d" y2="%d" stroke-width="1"/>' % (left, top + ph, left + pw, top + ph))
    b.append(text(left + pw / 2, top + ph + 46, "whole server under load (W)", "ink2", 12, anchor="middle"))
    b.append(text(left - 10, top - 14, "tokens/s", "ink2", 12, anchor="end"))
    path = " ".join("%s%.1f %.1f" % ("M" if i == 0 else "L", px(w), py(t)) for i, (w, t, _) in enumerate(pts))
    b.append('<path class="forkline" d="%s" fill="none" stroke-width="2" stroke-linejoin="round" stroke-linecap="round"/>' % path)
    for w, t, label in pts:
        b.append('<circle class="fork ring" cx="%.1f" cy="%.1f" r="5" stroke-width="2"/>' % (px(w), py(t)))
        if label:
            b.append(text(px(w) + 4, py(t) + 24, label, "ink", 13, 600, "middle"))
    return svg(width, height, b, "Line chart of tokens per second against server power: " + ", ".join(
        "%d W %.1f tokens per second" % (w, t) for w, t, _ in pts))


def hero(data, corner=24):
    h = data["hero"]
    width, height = 1280, 640
    tiles = h["tiles"]
    b = ['<defs><linearGradient id="g" x1="0" y1="0" x2="1" y2="1">'
         '<stop offset="0" stop-color="#0b1626"/><stop offset="1" stop-color="#0b0b0b"/></linearGradient></defs>',
         '<rect width="%d" height="%d" rx="%d" fill="url(#g)"/>' % (width, height, corner),
         '<rect x="72" y="76" width="56" height="6" rx="3" fill="#338ced"/>',
         '<text x="72" y="128" fill="#9c9c9c" font-size="24" font-weight="600" letter-spacing="2">%s</text>' % escape(h["kicker"]),
         '<text x="72" y="222" fill="#ffffff" font-size="84" font-weight="700">%s</text>' % escape(h["title"]),
         '<text x="72" y="282" fill="#cfd6df" font-size="32">%s</text>' % escape(h["subtitle"])]
    tw, gap, ty = 356, 34, 344
    for i, (value, label, sub) in enumerate(tiles):
        x = 72 + i * (tw + gap)
        b.append('<rect x="%d" y="%d" width="%d" height="176" rx="18" fill="#ffffff" fill-opacity="0.06" '
                 'stroke="#ffffff" stroke-opacity="0.10"/>' % (x, ty, tw))
        b.append('<text x="%d" y="%d" fill="#ffffff" font-size="64" font-weight="700">%s</text>' % (x + 28, ty + 78, escape(value)))
        b.append('<text x="%d" y="%d" fill="#efefef" font-size="23" font-weight="600">%s</text>' % (x + 28, ty + 118, escape(label)))
        b.append('<text x="%d" y="%d" fill="#9c9c9c" font-size="20">%s</text>' % (x + 28, ty + 148, escape(sub)))
    b.append('<text x="72" y="584" fill="#9c9c9c" font-size="22">%s</text>' % escape(h["footer"]))
    return ('<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 %d %d" width="%d" height="%d" role="img" '
            'aria-label="%s" font-family=\'%s\'>\n%s\n</svg>\n') % (
                width, height, width, height, escape(h["title"] + ". " + h["subtitle"]), FONT, "\n".join(b))


def main():
    data = json.loads(pathlib.Path(sys.argv[1]).read_text(encoding="utf-8"))
    out = pathlib.Path(sys.argv[2])
    out.mkdir(parents=True, exist_ok=True)
    for name, build in (("llm-benchmark.svg", benchmark), ("vf-curve.svg", vf_curve), ("clock-scaling.svg", scaling),
                        ("power-cost.svg", power), ("hero.svg", hero)):
        (out / name).write_bytes(build(data).encode("utf-8"))
        print("wrote", name)
    # Square corners for the repository's social preview, rasterised separately.
    if len(sys.argv) > 3:
        pathlib.Path(sys.argv[3]).write_bytes(hero(data, corner=0).encode("utf-8"))


if __name__ == "__main__":
    main()
