"""Tests of spec/pdp11/gen_pdp11.py."""

import unittest
from pathlib import Path

import gen_pdp11

ROOT = Path(__file__).resolve().parent.parent.parent
SOURCE = (ROOT / gen_pdp11.SOURCE).read_text()


class Table(unittest.TestCase):
    def test_the_table_has_the_codes_of_the_handbook(self):
        # PDP-11/70 Processor Handbook, chapter 4.
        ops = {name: code for name, code, _, _ in gen_pdp11.load(SOURCE)}
        for name, code in {"MOVB": 0o110000, "SUB": 0o160000, "ASHC": 0o073000, "MTPD": 0o106600, "TRAP": 0o104400,
                           "ASLB": 0o106300, "SPL": 0o000230, "SOB": 0o077000}.items():
            self.assertEqual(ops[name], code, name)

    def test_an_overlap_is_an_error(self):
        text = SOURCE.replace("MARK = 0o006400", "MARK = 0o006500")
        with self.assertRaisesRegex(gen_pdp11.SpecError, "overlaps"):
            gen_pdp11.load(text)

    def test_a_code_inside_a_range_is_an_error(self):
        text = SOURCE.replace("JMP = 0o000100", "JMP = 0o000101")
        with self.assertRaisesRegex(gen_pdp11.SpecError, "not the start"):
            gen_pdp11.load(text)

    def test_an_unknown_format_is_an_error(self):
        text = SOURCE.replace('format = "nn"', 'format = "mm"')
        with self.assertRaisesRegex(gen_pdp11.SpecError, "unknown format"):
            gen_pdp11.load(text)


if __name__ == "__main__":
    unittest.main()
