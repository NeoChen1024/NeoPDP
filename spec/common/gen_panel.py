#!/usr/bin/env python3
"""Generate the data of a front panel (docs/common/front-panel.md).

Usage: gen_panel.py [--check] [--root DIR] SOURCE TABLE DIR

SOURCE is the definition of the panel, for example spec/pdp10/panel.toml. The fonts are
in panel_font.txt, next to this program. The paths are relative to the root of the
repository, or to that of --root. The outputs are:
  TABLE                 for the crate front-panel: the signals, the colours, the lamp shape
  DIR/panel_pkg.sv      the same for the PL, with the times of its filter
  DIR/panel_map.hex     one word for each cell of the picture
  DIR/panel_tiles.hex   one byte for each line of each tile

A word of the map is {0, colour of the 1 pixels [2:0], colour of the 0 pixels
[2:0], tile [8:0]} for a text cell, or {1, right half, tile [5:0], lamp [7:0]}.
A lamp with the tile 0 is round. With another tile, the lamp is a segment of a
number, and the tile has its part in this cell. The
generator draws the text and the frames, and each different pattern of a cell
is one tile. The most significant bit of a tile byte is the left pixel.

  --check  compare the outputs with the files on disk; write nothing.

Exit status 1 if a check fails. Only the Python standard library is used.
"""

import argparse
import math
import os
import sys
import tomllib
from pathlib import Path

FONT = Path(__file__).with_name("panel_font.txt")
WIDTH, HEIGHT = 1280, 720  # the video mode of rtl/common/panel/panel_video.sv
CELL_W, CELL_H = 8, 16
LAMP_CELLS = 4  # the width of a lamp column
LAMP_SIZE = 16  # a lamp is two cells wide, in the middle of its column
MAX_TILES, MAX_LAMPS, MAX_COLOURS = 512, 256, 8
MAX_SEGMENT_TILES = 63
DIGIT = (5, 4)  # the cells of a digit with seven segments
CLOCK_NS = 10  # of the core in the PL
SWEEP_MORE = 4  # the least clocks of a sweep after those of the lamps


class PanelError(Exception):
    """The definition or the font does not have the expected form."""


def load_fonts(text: str) -> dict:
    """The fonts: {name: {character: [rows of "#" and "."]}}."""
    fonts, glyphs, height, chars, band = {}, None, 0, None, []
    for raw in text.splitlines():
        line = raw.strip()
        if not line or line.startswith("# "):
            continue
        if line.startswith("font "):
            _, name, h = line.split()
            glyphs, height = fonts.setdefault(name, {}), int(h)
        elif line.startswith("chars "):
            chars = line.split()[1:]
            band = []
        else:
            cells = line.split("|")
            if chars is None or len(cells) != len(chars) or set(line) - set("#.|"):
                raise PanelError(f"{FONT.name}: {line!r}")
            band.append(cells)
            if len(band) == height:
                for k, c in enumerate(chars):
                    rows = [b[k] for b in band]
                    if len({len(r) for r in rows}) != 1 or c in glyphs:
                        raise PanelError(f"{FONT.name}: the glyph {c}")
                    glyphs[c] = rows
                chars = None
    return fonts


class Picture:
    """The cells: the two colours of each one, and the pixels of the text."""

    def __init__(self):
        self.cols, self.rows = WIDTH // CELL_W, HEIGHT // CELL_H
        self.back = [[0] * self.cols for _ in range(self.rows)]
        self.fore = [[0] * self.cols for _ in range(self.rows)]
        self.ink = [bytearray(WIDTH) for _ in range(HEIGHT)]
        self.lamp = {}

    def area(self, at, size, colour):
        (c, r), (w, h) = at, size
        if c < 0 or r < 0 or c + w > self.cols or r + h > self.rows:
            raise PanelError(f"the area at {at} is outside")
        for y in range(r, r + h):
            self.back[y][c : c + w] = [colour] * w

    def dot(self, x, y, colour):
        r, c = y // CELL_H, x // CELL_W
        if (r, c) in self.lamp:
            raise PanelError(f"text on the lamp at cell {c}, {r}")
        self.ink[y][x] = 1
        self.fore[r][c] = colour

    def text(self, glyphs, text, box, gap, colour, left=False):
        """Draw `text` in the middle or at the left of the box (x, y, width, height)."""
        x, y, w, h = box
        space = 3
        width = sum(space if c == " " else len(self.glyph(glyphs, c)[0]) for c in text)
        width += gap * (len(text) - 1)
        if width > w:
            raise PanelError(f"{text!r}: {width} pixels in {w}")
        x += 0 if left else (w - width) // 2
        for c in text:
            if c == " ":
                x += space + gap
                continue
            rows = self.glyph(glyphs, c)
            top = y + (h - len(rows)) // 2
            for dy, row in enumerate(rows):
                for dx, p in enumerate(row):
                    if p == "#":
                        self.dot(x + dx, top + dy, colour)
            x += len(rows[0]) + gap

    @staticmethod
    def glyph(glyphs, c):
        if c not in glyphs:
            raise PanelError(f"no glyph for {c!r}")
        return glyphs[c]


def arc(cx, cy, rx, ry, a, b):
    """The points of a part of an ellipse, from angle a to b in degrees."""
    n = max(2, abs(b - a) // 6)
    angles = [math.radians(a + (b - a) * k / n) for k in range(n + 1)]
    return [(cx + rx * math.cos(t), cy + ry * math.sin(t)) for t in angles]


# The letters of the name plate as lines, in a box of height 20 with y down;
# the lower-case letters begin at y 6. (width, [polylines])
PLATE = {
    "N": (13, [[(0, 20), (0, 0), (13, 20), (13, 0)]]),
    "e": (13, [[(0, 13), (13, 13)] + arc(6.5, 13, 6.8, 6.8, 0, -320)]),
    "o": (13, [arc(6.5, 13, 6.8, 6.8, 0, 360)]),
    "K": (12, [[(0, 0), (0, 20)], [(12, 0), (0, 12)], [(4.5, 8.5), (12, 20)]]),
    "S": (14, [arc(7, 5, 7, 5, -25, -270) + arc(7, 15, 7, 5, -90, 155)]),
    "P": (12, [[(0, 20), (0, 0), (7, 0)] + arc(7, 5.5, 5, 5.5, -90, 90) + [(0, 11)]]),
    "D": (13, [[(0, 20), (0, 0), (5, 0)] + arc(5, 10, 8, 10, -90, 90) + [(0, 20)]]),
    "-": (7, [[(0, 11), (7, 11)]]),
    "/": (8, [[(0, 20), (8, 0)]]),
    "B": (13, [[(0, 20), (0, 0), (7, 0)] + arc(7, 5, 5, 5, -90, 90) + [(0, 10)], [(7, 10)] + arc(7, 15, 6, 5, -90, 90) + [(0, 20)]]),
    "1": (5, [[(0, 4), (5, 0), (5, 20)]]),
    "7": (11, [[(0, 0), (11, 0), (3, 20)]]),
    "0": (12, [arc(6, 6, 6, 6, 180, 360) + arc(6, 14, 6, 6, 0, 180) + [(0, 6)]]),
}


def plate(pic, text, box, colour):
    """Draw the name with lines 5 pixels wide."""
    x0, y0, w, h = box
    scale, gap, half = 2.0, 7, 2.5
    width = scale * (sum(PLATE[c][0] for c in text) + gap * (len(text) - 1))
    if width + 2 * half > w or scale * 20 + 2 * half > h:
        raise PanelError(f"{text!r} does not fit on the plate")
    x, y = x0 + (w - width) / 2, y0 + (h - scale * 20) / 2
    for c in text:
        cw, lines = PLATE[c]
        for line in lines:
            pts = [(x + scale * a, y + scale * b) for a, b in line]
            for (ax, ay), (bx, by) in zip(pts, pts[1:]):
                n = (bx - ax) ** 2 + (by - ay) ** 2
                for py in range(int(min(ay, by) - half), int(max(ay, by) + half) + 2):
                    for px in range(int(min(ax, bx) - half), int(max(ax, bx) + half) + 2):
                        dx, dy = px + 0.5 - ax, py + 0.5 - ay
                        t = 0 if n == 0 else min(1, max(0, (dx * (bx - ax) + dy * (by - ay)) / n))
                        if math.hypot(dx - t * (bx - ax), dy - t * (by - ay)) <= half:
                            pic.dot(px, py, colour)
        x += scale * (cw + gap)


def segments() -> list:
    """The segments a to g of a digit: for each one, its tile in each of its cells (column, row).
    A cell has the pixels of one segment, so one lamp gives the brightness of a cell."""
    right, top, middle, bottom = DIGIT[0] * CELL_W - 5, 3, 31, 59
    flat = lambda y0: lambda x, y: abs(y - y0) <= 3 and 8 + abs(y - y0) <= x < DIGIT[0] * CELL_W - 8 - abs(y - y0)
    tall = lambda x0, y0, y1: lambda x, y: abs(x - x0) <= 3 and y0 + 1 + abs(x - x0) <= y < y1 - abs(x - x0)
    parts = [flat(top), tall(right, top, middle), tall(right, middle, bottom), flat(bottom)]
    parts += [tall(4, middle, bottom), tall(4, top, middle), flat(middle)]
    out, seen = [], set()
    for inside in parts:
        cells = {}
        for c in range(DIGIT[0]):
            for r in range(DIGIT[1]):
                pixel = lambda x, y: inside(c * CELL_W + x, r * CELL_H + y)
                tile = bytes(sum(pixel(x, y) << (CELL_W - 1 - x) for x in range(CELL_W)) for y in range(CELL_H))
                if any(tile):
                    if (c, r) in seen:
                        raise PanelError(f"two segments in the cell {c}, {r} of a digit")
                    seen.add((c, r))
                    cells[c, r] = tile
        out.append(cells)
    return out


def number(at) -> list:
    """The lamps of a number to 199.9 from the cell `at`: the 1 of the hundreds, the segments a to g of the
    tens and of the ones, the point, and those of the tenths. For each one, its tile in each of its cells."""
    digit, (c0, r0) = segments(), at
    move = lambda cells, dc: {(r0 + r, c0 + dc + c): tile for (c, r), tile in cells.items()}
    # The point is in the middle of its two cells.
    left, right = (bytes([0] * 9 + rows + [0]) for rows in ([3, 7, 7, 7, 7, 3], [0xC0, 0xE0, 0xE0, 0xE0, 0xE0, 0xC0]))
    one = move(digit[1], 1 - DIGIT[0]) | move(digit[2], 1 - DIGIT[0])
    tens, ones, tenths = ([move(s, dc) for s in digit] for dc in (2, 8, 15))
    return [one, *tens, *ones, move({(0, 3): left, (1, 3): right}, 13), *tenths]


def rgb(text) -> int:
    if len(text) != 6:
        raise PanelError(f"the colour {text!r}")
    return int(text, 16)


def shape() -> list:
    """The part of the lamp at each pixel: 0 outside, 1 rim, 2 body, 3 centre."""
    c = (LAMP_SIZE - 1) / 2
    part = lambda d: 3 if d < 2.6 else 2 if d < 5.4 else 1 if d < 6.9 else 0
    return [part(math.hypot(x - c, y - c)) for y in range(LAMP_SIZE) for x in range(LAMP_SIZE)]


def levels() -> list:
    """The level of the lamp colour for each share of time (0 to 255): the
    transfer function of sRGB, so that half of the light looks like half."""
    out = []
    for k in range(256):
        v = k / 255
        out.append(round(255 * (12.92 * v if v <= 0.0031308 else 1.055 * v ** (1 / 2.4) - 0.055)))
    return out


def pl_filter(tau_ms: float, lamps: int) -> tuple:
    """The filter of the PL: (clocks of a sweep, shift). The PL looks at each
    lamp once in a sweep, and moves its brightness by 1 / 2**shift of the
    distance. The time constant is sweep * 2**shift clocks. The sweep is a prime
    number, so that a loop of the program does not run in step with it."""
    prime = lambda n: all(n % k for k in range(2, math.isqrt(n) + 1))
    least = lamps + SWEEP_MORE
    clocks = tau_ms * 1e6 / CLOCK_NS
    shift = math.floor(math.log2(clocks / least))
    if shift < 1:
        raise PanelError(f"tau_ms {tau_ms} is too short")
    sweep = min((n for n in range(least, 4 * least) if prime(n)), key=lambda n: abs(n * 2**shift - clocks))
    return sweep, shift


def strip(pic, glyphs, labels, at, colours, breaks, white):
    """Draw the strip with the labels over the lamps of a row, from the cell `at`."""
    (r, col), y, w, kind = at, at[0] * CELL_H, LAMP_CELLS * CELL_W, 0
    for k, label in enumerate(labels):
        kind += k in breaks
        c = col + LAMP_CELLS * k
        x = c * CELL_W
        pic.area((c, r), (LAMP_CELLS, 1), colours[kind % len(colours)])
        for dx in range(w):
            pic.dot(x + dx, y, white)
            pic.dot(x + dx, y + CELL_H - 1, white)
        for dy in range(CELL_H):
            pic.dot(x, y + dy, white)
            if k == len(labels) - 1:
                pic.dot(x + w - 1, y + dy, white)
        pic.text(glyphs, label, (x + 1, y, w - 1, CELL_H), 1, white)


def build(data: dict, fonts: dict) -> dict:
    """Draw the panel. Returns the groups with their first lamp, the lamps,
    the map and the tiles."""
    names = list(data["palette"])
    if len(names) > MAX_COLOURS:
        raise PanelError(f"{len(names)} colours")
    colour = {n: k for k, n in enumerate(names)}
    white = colour["white"]
    p = data["picture"]
    pic = Picture()
    for a in data["area"]:
        pic.area(a["at"], a["size"], colour[a["colour"]])

    groups, lamps, seen = [], [], set()
    for g in data["group"]:
        if "labels" in g:
            labels = g["labels"]
        else:
            labels = [str(g["first"] + g.get("step", 1) * k) for k in range(g["count"])]
        if g["signal"] in seen or not g["source"]:
            raise PanelError(f"the group {g['signal']}")
        seen.add(g["signal"])
        groups.append({"signal": g["signal"], "first": len(lamps), "count": len(labels), "source": g["source"]})
        col, row = p["left"] + LAMP_CELLS * g["column"], g["row"]
        if "down" in g:
            places = [(row + 2 + 2 * (k % g["down"]), col + LAMP_CELLS * g["across"] * (k // g["down"])) for k in range(len(labels))]
            wide = LAMP_CELLS * CELL_W * g["across"] * ((len(labels) - 1) // g["down"] + 1)
        else:
            places = [(row + 2, col + LAMP_CELLS * k) for k in range(len(labels))]
            wide = LAMP_CELLS * CELL_W * len(labels)
            strip(pic, fonts["label"], labels, (row + 1, col), [colour[c] for c in g["colours"]], g.get("breaks", []), white)
        for (r, c), label in zip(places, labels):
            if "down" in g:
                box = ((c + LAMP_CELLS) * CELL_W, r * CELL_H, LAMP_CELLS * CELL_W * (g["across"] - 1), CELL_H)
                pic.text(fonts["title"], label, box, 2, white, left=True)
            c += (LAMP_CELLS - 2) // 2
            for half in (0, 1):
                if (r, c + half) in pic.lamp or any(pic.ink[r * CELL_H + d][(c + half) * CELL_W] for d in range(CELL_H)):
                    raise PanelError(f"{g['signal']}: a lamp at {(r, c + half)} is on something else")
                pic.lamp[r, c + half] = half << 14 | len(lamps)
            lamps.append((c * CELL_W, r * CELL_H))
        if g["title"]:
            pic.text(fonts["title"], g["title"], (col * CELL_W, row * CELL_H, wide, CELL_H), 2, white)
    tiles = {bytes(CELL_H): 0}
    for g in data.get("number", []):
        parts = number(g["at"])
        groups.append({"signal": g["signal"], "first": len(lamps), "count": len(parts), "source": g["source"]})
        for part in parts:
            for (r, c), tile in part.items():
                if not (0 <= r < pic.rows and 0 <= c < pic.cols):
                    raise PanelError(f"{g['signal']}: the number is outside")
                if (r, c) in pic.lamp or any(any(row[c * CELL_W : (c + 1) * CELL_W]) for row in pic.ink[r * CELL_H : (r + 1) * CELL_H]):
                    raise PanelError(f"{g['signal']}: a segment at {(r, c)} is on something else")
                pic.lamp[r, c] = tiles.setdefault(tile, len(tiles)) << 8 | len(lamps)
            (r, c), *_ = part
            lamps.append((c * CELL_W, r * CELL_H))
        wide = max(c for part in parts for _, c in part) + 1 - g["at"][0]
        box = (g["at"][0] * CELL_W, (g["at"][1] - 1) * CELL_H, wide * CELL_W, CELL_H)
        pic.text(fonts["title"], g["title"], box, 2, white)
    if len(tiles) > MAX_SEGMENT_TILES + 1:
        raise PanelError(f"{len(tiles)} tiles of segments")
    if len(lamps) > MAX_LAMPS:
        raise PanelError(f"{len(lamps)} lamps")
    for t in data["text"]:
        box = [t["at"][0] * CELL_W, t["at"][1] * CELL_H, t["size"][0] * CELL_W, t["size"][1] * CELL_H]
        if t["font"] == "plate":
            plate(pic, t["text"], box, white)
        else:
            pic.text(fonts[t["font"]], t["text"], box, 2, white)

    cells = []
    for r in range(pic.rows):
        for c in range(pic.cols):
            if (r, c) in pic.lamp:
                cells.append(0x8000 | pic.lamp[r, c])
                continue
            tile = bytes(
                sum(pic.ink[r * CELL_H + y][c * CELL_W + x] << (CELL_W - 1 - x) for x in range(CELL_W))
                for y in range(CELL_H)
            )
            n = tiles.setdefault(tile, len(tiles))
            fore = pic.fore[r][c] if n else 0
            cells.append(fore << 12 | pic.back[r][c] << 9 | n)
    if len(tiles) > MAX_TILES:
        raise PanelError(f"{len(tiles)} tiles")
    return {
        "grid": (pic.cols, pic.rows),
        "palette": [(n, rgb(v)) for n, v in data["palette"].items()],
        "tau_ms": data["lamp"]["tau_ms"],
        "off": [rgb(v) for v in data["lamp"]["off"]],
        "on": [rgb(v) for v in data["lamp"]["on"]],
        "segment": [rgb(v) for v in data["lamp"]["segment"]],
        "groups": groups,
        "lamps": lamps,
        "cells": cells,
        "tiles": list(tiles),
    }


def render_hex(words, digits: int, line: int) -> str:
    """The words in the form of $readmemh, `line` on each line."""
    text = [f"{w:0{digits}x}" for w in words]
    return "".join(" ".join(text[k : k + line]) + "\n" for k in range(0, len(text), line))


def rust_list(values, form, line: int) -> list:
    text = [form(v) for v in values]
    return ["        " + ", ".join(text[k : k + line]) + "," for k in range(0, len(text), line)]


def header(source: str) -> str:
    return f"// Generated by spec/common/gen_panel.py from {source}. Do not edit."


def render_rs(b: dict, source: str, files: str) -> str:
    """The table for the crate front-panel. `files` is the way from it to the directory of the map and the tiles."""
    hexed = lambda values: ", ".join(f"0x{v:06x}" for v in values)
    lamps = len(b["lamps"])
    out = [
        header(source),
        "",
        "//! The lamps, the colours and the picture of a front panel (docs/common/front-panel.md).",
        "",
        "use front_panel::{Layout, Signal};",
        "",
        "/// The number of lamps.",
        f"pub const LAMPS: usize = {lamps};",
    ]
    for g in b["groups"]:
        out += [
            "",
            f"/// {g['source']}.",
            f"pub const {g['signal'].upper()}: Signal = Signal {{ first: {g['first']}, count: {g['count']} }};",
        ]
    out += [
        "",
        "pub static LAYOUT: Layout = Layout {",
        "    lamps: LAMPS,",
        f"    tau_ms: {b['tau_ms']},",
        f"    sweep: {pl_filter(b['tau_ms'], lamps)[0]},",
        "    signals: &[",
    ]
    out += [f'        ("{g["signal"]}", {g["signal"].upper()}),' for g in b["groups"]]
    out += [
        "    ],",
        f"    palette: &[{hexed(v for _, v in b['palette'])}],",
        f"    lamp_off: [{hexed(b['off'])}],",
        f"    lamp_on: [{hexed(b['on'])}],",
        f"    segment: [{hexed(b['segment'])}],",
        "    shape: [",
        *rust_list(shape(), str, LAMP_SIZE),
        "    ],",
        "    level: [",
        *rust_list(levels(), str, 16),
        "    ],",
        f'    map: include_str!("{files}panel_map.hex"),',
        f'    tiles: include_str!("{files}panel_tiles.hex"),',
        "};",
        "",
    ]
    return "\n".join(out)


def render_sv(b: dict, source: str) -> str:
    cols, rows = b["grid"]
    sweep, shift = pl_filter(b["tau_ms"], len(b["lamps"]))
    table = lambda values, form: "{" + ", ".join(map(form, values)) + "}"
    colour = lambda v: f"24'h{v:06x}"

    def rows_of(values, form, line):
        text = [form(v) for v in values]
        parts = ["      " + ", ".join(text[k : k + line]) for k in range(0, len(text), line)]
        return ",\n".join(parts)

    out = [
        header(source),
        "/* verilator lint_off UNUSEDPARAM */",
        "",
        "// The lamps, the colours and the lamp shape of the front panel",
        "// (docs/common/front-panel.md). A lamp has the number of its signal, FIRST_*, plus its",
        "// place in it, with the most significant bit first.",
        "package panel_pkg;",
        f"  localparam int WIDTH = {WIDTH};",
        f"  localparam int HEIGHT = {HEIGHT};",
        f"  localparam int COLS = {cols};",
        f"  localparam int ROWS = {rows};",
        f"  localparam int TILES = {len(b['tiles'])};",
        f"  localparam int LAMPS = {len(b['lamps'])};",
        "  // The filter of the brightness: a look at each lamp every SWEEP clocks, and a",
        f"  // step of 1 / 2**SHIFT. The time constant is {sweep * 2**shift * CLOCK_NS / 1e6:.2f} ms.",
        f"  localparam int SWEEP = {sweep};",
        f"  localparam int SHIFT = {shift};",
    ]
    for g in b["groups"]:
        out += [
            "",
            f"  // {g['source']}.",
            f"  localparam int FIRST_{g['signal'].upper()} = {g['first']};",
            f"  localparam int COUNT_{g['signal'].upper()} = {g['count']};",
        ]
    out += [
        "",
        "  // The colours of the cells and of the parts of a lamp: red, green, blue.",
        f"  localparam logic [23:0] PALETTE[{MAX_COLOURS}] = '"
        + table([v for _, v in b["palette"]] + [0] * (MAX_COLOURS - len(b["palette"])), colour) + ";",
        f"  localparam logic [23:0] LAMP_OFF[4] = '{table(b['off'], colour)};",
        f"  localparam logic [23:0] LAMP_ON[4] = '{table(b['on'], colour)};",
        "  // The colours of a segment of a number, off and on.",
        f"  localparam logic [23:0] SEGMENT[2] = '{table(b['segment'], colour)};",
        "  // The part of the lamp at each of its 16 x 16 pixels.",
        f"  localparam logic [1:0] SHAPE[{LAMP_SIZE * LAMP_SIZE}] = '{{",
        rows_of(shape(), lambda v: f"2'd{v}", LAMP_SIZE),
        "  };",
        "  // The level between the two colours for each brightness.",
        "  localparam logic [7:0] LEVEL[256] = '{",
        rows_of(levels(), lambda v: f"8'd{v}", 16),
        "  };",
        "endpackage",
        "",
    ]
    return "\n".join(out)


def outputs(root: Path, source: str, table: str, directory: str) -> dict:
    b = build(tomllib.loads((root / source).read_text()), load_fonts(FONT.read_text()))
    files = os.path.relpath(directory, os.path.dirname(table))
    return {
        table: render_rs(b, source, "" if files == "." else files + "/"),
        f"{directory}/panel_pkg.sv": render_sv(b, source),
        f"{directory}/panel_map.hex": render_hex(b["cells"], 4, b["grid"][0]),
        f"{directory}/panel_tiles.hex": render_hex([y for t in b["tiles"] for y in t], 2, CELL_H),
    }


def main(argv=None) -> int:
    ap = argparse.ArgumentParser(description="Generate the data of a front panel.")
    ap.add_argument("--check", action="store_true")
    ap.add_argument("--root", type=Path, default=Path(__file__).resolve().parent.parent.parent)
    ap.add_argument("source")
    ap.add_argument("table")
    ap.add_argument("directory")
    args = ap.parse_args(argv)
    try:
        files = outputs(args.root, args.source, args.table, args.directory)
    except (PanelError, KeyError) as e:
        print(f"gen_panel.py: {e}", file=sys.stderr)
        return 1
    bad = 0
    for name, text in files.items():
        path = args.root / name
        if args.check:
            if not path.exists() or path.read_text() != text:
                print(f"gen_panel.py: {name} is not current; run make gen", file=sys.stderr)
                bad = 1
        else:
            path.parent.mkdir(parents=True, exist_ok=True)
            path.write_text(text)
    return bad


if __name__ == "__main__":
    sys.exit(main())
