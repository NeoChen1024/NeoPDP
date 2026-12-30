"""Tests of gen_panel.py (python3 -m unittest)."""

import copy
import tomllib
import unittest
from pathlib import Path

import gen_panel as gp

ROOT = Path(__file__).resolve().parent.parent.parent
DATA = tomllib.loads((ROOT / "spec/pdp10/panel.toml").read_text())
PDP1170 = tomllib.loads((ROOT / "spec/pdp11/panel.toml").read_text())
FONTS = gp.load_fonts(gp.FONT.read_text())


def pixels(b, x, y, w, h):
    """The text pixels of a part of the picture, as the rows of a glyph."""

    def pixel(px, py):
        c = b["cells"][py // 16 * b["grid"][0] + px // 8]
        return b["tiles"][c & 0x1FF][py % 16] >> (7 - px % 8) & 1

    return ["".join(".#"[pixel(x + dx, y + dy)] for dx in range(w)) for dy in range(h)]


class TestPanel(unittest.TestCase):
    def setUp(self):
        self.data = copy.deepcopy(DATA)

    def group(self, signal):
        return next(g for g in self.data["group"] if g["signal"] == signal)

    def fails(self, text):
        with self.assertRaisesRegex(gp.PanelError, text):
            gp.build(self.data, FONTS)

    def test_the_bits_of_a_word_are_in_one_column(self):
        # As on the KI10: PC, ADDRESS and MEMORY DATA have bit n below bit n.
        b = gp.build(self.data, FONTS)
        at = {}
        for g in b["groups"]:
            at[g["signal"]] = [x for x, _ in b["lamps"][g["first"] : g["first"] + g["count"]]]
        self.assertEqual(at["memory_data"], [8 * (8 + 4 * n + 1) for n in range(36)])
        self.assertEqual(at["pc"], at["memory_data"][18:])
        self.assertEqual(at["address"], at["memory_data"][18:])
        word = ["instruction", "accumulator", "indirect", "index"]
        self.assertEqual(sum((at[s] for s in word), []), at["memory_data"][:18])

    def test_each_round_lamp_is_in_two_cells_of_the_map(self):
        b = gp.build(self.data, FONTS)
        cols, mips = b["grid"][0], b["groups"][-1]
        self.assertEqual((mips["signal"], mips["count"]), ("mips", 23))
        for n, (x, y) in enumerate(b["lamps"][: mips["first"]]):
            k = y // 16 * cols + x // 8
            self.assertEqual(b["cells"][k : k + 2], [0x8000 | n, 0xC000 | n])
        # The others are cells of segments. Their tile is one of the first 63, and not the empty one.
        segments = [c for c in b["cells"] if c >> 15 and c & 0xFF >= mips["first"]]
        self.assertTrue(all(c >> 14 == 2 and 0 < c >> 8 & 0x3F for c in segments))
        self.assertEqual(sum(c >> 15 for c in b["cells"]), 2 * mips["first"] + len(segments))

    def test_the_cells_of_a_number(self):
        # The number is at the cell 132, 38. A digit has 5 x 4 cells: `a` and `d` have the 3 in the middle of
        # the first and of the last row, `g` those of the two rows between them, and the others 2 cells at a side.
        b = gp.build(self.data, FONTS)
        first, cols = b["groups"][-1]["first"], b["grid"][0]
        at = {}
        for k, c in enumerate(b["cells"]):
            if c >> 15 and c & 0xFF >= first:
                at.setdefault((c & 0xFF) - first, set()).add((k % cols - 132, k // cols - 38))
        box = lambda x, y: {(c, r) for c in x for r in y}
        middle, all_rows = range(1, 4), range(4)
        digit = [box(middle, [0]), box([4], [0, 1]), box([4], [2, 3]), box(middle, [3])]
        digit += [box([0], [2, 3]), box([0], [0, 1]), box(middle, [1, 2])]
        want = [box([0], all_rows)]
        for x in (2, 8, None, 15):
            want += [box([13, 14], [3])] if x is None else [{(c + x, r) for c, r in s} for s in digit]
        self.assertEqual([at[n] for n in range(23)], want)
        self.data["number"][0]["at"] = [132, 34]
        self.fails("on something else")
        self.setUp()
        self.data["number"][0]["at"] = [141, 38]
        self.fails("outside")

    def test_a_tile_has_the_pixels_of_the_text(self):
        b = gp.build(self.data, FONTS)
        # The label "18" of PC: 5 + 1 + 5 pixels in the middle of the 31
        # pixels after the line, so "1" starts at pixel 11 of the column.
        x, y = 8 * (8 + 4 * 18) + 11, 23 * 16 + 4
        self.assertEqual(pixels(b, x, y, 5, 7), FONTS["label"]["1"])

    def test_the_numbers_of_the_bits_can_go_down(self):
        # Bit 21 of ADDRESS of the PDP-11 is at the left. 5 + 1 + 5 pixels in 31.
        b = gp.build(PDP1170, FONTS)
        y = 21 * 16 + 4
        self.assertEqual(pixels(b, 8 * 8 + 11, y, 5, 7), FONTS["label"]["2"])
        self.assertEqual(pixels(b, 8 * 8 + 17, y, 5, 7), FONTS["label"]["1"])
        # Bit 0: 5 pixels in 31.
        self.assertEqual(pixels(b, 8 * (8 + 4 * 21) + 14, y, 5, 7), FONTS["label"]["0"])

    def test_the_positions_of_a_switch_go_down(self):
        b = gp.build(PDP1170, FONTS)
        g = next(g for g in b["groups"] if g["signal"] == "data_select")
        at = b["lamps"][g["first"] : g["first"] + g["count"]]
        x, y = 8 * (8 + 4 * 24 + 1), 16 * 29
        self.assertEqual(at, [(x, y), (x, y + 32), (x + 192, y), (x + 192, y + 32)])
        # BUS REG starts 3 cells after the start of its lamp: "B" has 6 x 9 pixels.
        self.assertEqual(pixels(b, x + 24, y + 32 + 3, 6, 9), FONTS["title"]["B"])

    def test_errors(self):
        self.group("pc")["row"] = 17
        self.fails("lamp|text")
        self.setUp()
        self.group("run")["labels"] = ["RUNNING"]
        self.fails("RUNNING.*pixels")
        self.setUp()
        self.group("run")["title"] = "R?N"
        self.fails("no glyph")
        self.setUp()
        self.group("run")["signal"] = "pc"
        self.fails("the group pc")
        self.setUp()
        self.data["area"][0]["size"] = [161, 45]
        self.fails("outside")

    def test_the_filter_of_the_pl(self):
        lamps = len(gp.build(self.data, FONTS)["lamps"])
        for tau in (15, 30, 60, 100):
            sweep, shift = gp.pl_filter(tau, lamps)
            self.assertGreaterEqual(sweep, lamps + gp.SWEEP_MORE)
            self.assertFalse(any(sweep % k == 0 for k in range(2, 20)), "no short loop runs in step")
            self.assertAlmostEqual(sweep * 2**shift * 10e-6, tau, delta=0.04 * tau)
        with self.assertRaises(gp.PanelError):
            gp.pl_filter(0.001, lamps)

    def test_the_levels_are_those_of_srgb(self):
        # IEC 61966-2-1: linear 0.5 is 188 of 255, linear 0.2140 is 128.
        v = gp.levels()
        self.assertEqual((v[0], v[55], v[128], v[255]), (0, 128, 188, 255))


if __name__ == "__main__":
    unittest.main()
