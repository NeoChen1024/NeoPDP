"""Tests of spec/common/gen_unibus.py. Run: python3 -m unittest discover -s spec/common"""

import unittest

import gen_unibus as gu


class Validation(unittest.TestCase):
    def base(self):
        return {"device": [{"name": "d", "title": "t", "source": "s",
                            "registers": [{"name": "A", "offset": 0, "title": "a"}],
                            "fields": [{"register": "A", "fields": [
                                {"name": "F", "lsb": 15, "title": "f"}]}]}]}

    def test_accepts(self):
        gu.validate(self.base())

    def test_rejects_wide_field(self):
        d = self.base()
        d["device"][0]["fields"][0]["fields"][0]["width"] = 2
        with self.assertRaises(gu.DeviceError):
            gu.validate(d)

    def test_rejects_odd_offset_and_overlap(self):
        d = self.base()
        d["device"][0]["registers"].append({"name": "B", "offset": 1, "title": "b"})
        with self.assertRaises(gu.DeviceError):
            gu.validate(d)
        d["device"][0]["registers"][1]["offset"] = 0
        with self.assertRaises(gu.DeviceError):
            gu.validate(d)


class Rust(unittest.TestCase):
    def test_device(self):
        dev = {"name": "d", "title": "Title", "source": "Src",
               "registers": [{"name": "A", "offset": 2, "title": "Reg"}],
               "constants": [{"name": "K", "value": 5, "title": "Const"}],
               "fields": [{"register": "A", "fields": [{"name": "F", "lsb": 3, "width": 2, "title": "Field"}]}],
               "values": [{"register": "A", "field": "F", "values": [{"name": "V", "value": 1}]}]}
        text = "\n".join(gu.render_device(dev, 0o100))
        for line in ("pub mod d {", "    pub const A: u32 = 0o102;", "    pub const K: u16 = 0o5;", "    pub mod a {",
                     "        pub const F: u16 = 0o30;", "        pub const F_LSB: u32 = 3;", "    pub mod a_f {",
                     "        pub const V: u16 = 0o1;"):
            self.assertIn(line + "\n", text + "\n")


if __name__ == "__main__":
    unittest.main()
