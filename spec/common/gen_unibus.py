#!/usr/bin/env python3
"""Generate the registers of the common Unibus devices from spec/common/unibus.toml.

Output (relative to the repository root): emu/common/unibus-devices/src/devregs.rs

Usage: gen_unibus.py [--check] [--root DIR]
  --check    compare the output with the file on disk; write nothing.

The generators of the machines use the functions of this file for their own tables.
Exit status 1 if a check fails. Only the Python standard library is used.
"""

import argparse
import re
import sys
import tomllib
from pathlib import Path

SOURCE = "spec/common/unibus.toml"
OUT_RS = "emu/common/unibus-devices/src/devregs.rs"
NAME_RE = re.compile(r"^[A-Z][A-Z0-9_]*$")
DEV_RE = re.compile(r"^[a-z][a-z0-9_]*$")


class DeviceError(Exception):
    """The device table is not valid."""


def load(path: Path) -> dict:
    data = tomllib.loads(path.read_text())
    validate(data)
    return data


def common_devices(root: Path) -> dict:
    """The common devices, by their names."""
    return {dev["name"]: dev for dev in load(root / SOURCE)["device"]}


def _int(t, k, where, default=None):
    v = t.get(k, default)
    if not isinstance(v, int) or isinstance(v, bool):
        raise DeviceError(f"{where}: '{k}' must be an integer")
    return v


def register_bits(reg: dict) -> int:
    """Unibus registers have 16 bits; I/O bus registers (with `addr`) 36."""
    return 36 if "addr" in reg else 16


def validate(data: dict) -> None:
    names = set()
    for dev in data.get("device", []):
        dn = dev.get("name", "")
        if not DEV_RE.match(dn) or dn in names:
            raise DeviceError(f"device name {dn!r} is not valid or not unique")
        names.add(dn)
        regs = {}
        places = set()
        for r in dev.get("registers", []):
            rn = r.get("name", "")
            where = f"{dn}.{rn}"
            if not NAME_RE.match(rn) or rn in regs:
                raise DeviceError(f"{where}: register name not valid or not unique")
            if ("offset" in r) == ("addr" in r):
                raise DeviceError(f"{where}: give one of 'offset' and 'addr'")
            place = _int(r, "offset" if "offset" in r else "addr", where)
            if "offset" in r and place % 2:
                raise DeviceError(f"{where}: a Unibus offset must be even")
            count = _int(r, "count", where, 1)
            for k in range(count):
                if (place + k) in places:
                    raise DeviceError(f"{where}: overlaps another register")
                places.add(place + k)
            if r.get("quiet", "r") not in ("r", "w", "rw"):
                raise DeviceError(f"{where}: 'quiet' is r, w or rw")
            if r.get("early", "r") not in ("r", "w", "rw"):
                raise DeviceError(f"{where}: 'early' is r, w or rw")
            if set(r.get("early", "")) & set(r.get("quiet", "")):
                raise DeviceError(f"{where}: an access is either 'quiet' or 'early'")
            if "plain" in r and r.get("quiet") != "rw":
                raise DeviceError(f"{where}: 'plain' needs quiet = rw")
            regs[rn] = r
        for group in dev.get("fields", []):
            rn = group.get("register")
            if rn not in regs:
                raise DeviceError(f"{dn}: fields for unknown register {rn!r}")
            bits = register_bits(regs[rn])
            seen = set()
            for f in group.get("fields", []):
                fn = f.get("name", "")
                where = f"{dn}.{rn}.{fn}"
                if not NAME_RE.match(fn) or fn in seen:
                    raise DeviceError(f"{where}: field name not valid or not unique")
                seen.add(fn)
                lsb = _int(f, "lsb", where)
                width = _int(f, "width", where, 1)
                if lsb < 0 or width < 1 or lsb + width > bits:
                    raise DeviceError(f"{where}: field outside the {bits}-bit register")
        for group in dev.get("values", []):
            rn, fname = group.get("register"), group.get("field")
            fields = [f for g in dev.get("fields", []) if g["register"] == rn for f in g["fields"]]
            match = [f for f in fields if f["name"] == fname]
            if not match:
                raise DeviceError(f"{dn}: values for unknown field {rn}.{fname}")
            width = match[0].get("width", 1)
            seen = set()
            for v in group.get("values", []):
                vn = v.get("name", "")
                where = f"{dn}.{rn}.{fname}.{vn}"
                if not NAME_RE.match(vn) or vn in seen:
                    raise DeviceError(f"{where}: value name not valid or not unique")
                seen.add(vn)
                if not 0 <= _int(v, "value", where) < (1 << width):
                    raise DeviceError(f"{where}: value does not fit in the field")
        for c in dev.get("constants", []):
            if not NAME_RE.match(c.get("name", "")):
                raise DeviceError(f"{dn}: constant name not valid")
            _int(c, "value", f"{dn}.{c.get('name')}")
    inst = set()
    for i in data.get("instance", []):
        n = i.get("name", "")
        if not DEV_RE.match(n) or n in inst:
            raise DeviceError(f"instance name {n!r} is not valid or not unique")
        inst.add(n)
        if i.get("device") not in names:
            raise DeviceError(f"instance {n}: unknown device")
        for k in ("adapter", "base", "vector", "br"):
            _int(i, k, f"instance {n}")
        if i["vector"] % 4:
            raise DeviceError(f"instance {n}: a vector is a multiple of 4")


def field_mask(f: dict) -> int:
    return ((1 << f.get("width", 1)) - 1) << f["lsb"]


def render_device(dev: dict, base: int = 0) -> list:
    """The Rust module of a device with registers of 16 bits: the place of each register
    from `base`, the constants, and the masks of the fields."""
    out = [f"/// {dev['title']} ({dev['source']}).", f"pub mod {dev['name']} {{"]
    for reg in dev["registers"]:
        out += [f"    /// {reg['title']}.", f"    pub const {reg['name']}: u32 = 0o{base + reg['offset']:o};"]
    for c in dev.get("constants", []):
        out += [f"    /// {c['title']}.", f"    pub const {c['name']}: u16 = 0o{c['value']:o};"]
    for group in dev.get("fields", []):
        out += [f"    /// Fields of {group['register']}.", f"    pub mod {group['register'].lower()} {{"]
        for f in group["fields"]:
            out += [f"        /// {f['title']}.", f"        pub const {f['name']}: u16 = 0o{field_mask(f):o};"]
            if f.get("width", 1) > 1:
                out += [f"        pub const {f['name']}_LSB: u32 = {f['lsb']};"]
        out += ["    }"]
    for group in dev.get("values", []):
        name = f"{group['register']}.{group['field']}"
        out += [f"    /// Values of {name}.", f"    pub mod {name.lower().replace('.', '_')} {{"]
        out += [f"        pub const {v['name']}: u16 = 0o{v['value']:o};" for v in group["values"]]
        out += ["    }"]
    return out + ["}", ""]


def render_marks(rows: list) -> list:
    """The table of the registers that a processor in the PL can use without their devices.
    A row is the Rust expression of an address and the register."""
    letters = {"quiet_read": ("quiet", "r"), "quiet_write": ("quiet", "w"), "early_read": ("early", "r"), "early_write": ("early", "w")}
    bit = {True: "true", False: "false"}
    rows = [(address, r) for address, r in rows if "quiet" in r or "early" in r]
    out = ["/// What an access to each register needs from its device. The machine has the conditions.",
           f"pub const MARKS: [Marks; {len(rows)}] = ["]
    for address, r in rows:
        marks = {name: letter in r.get(key, "") for name, (key, letter) in letters.items()} | {"plain": r.get("plain", False)}
        out += ["    Marks {", f"        address: {address},", *(f"        {name}: {bit[on]}," for name, on in marks.items()), "    },"]
    return out + ["];", ""]


def render(data: dict) -> str:
    out = [f"// Generated by spec/common/gen_unibus.py from {SOURCE}. Do not edit.", "",
           "//! The device registers: offsets in bytes from the base address, and the masks of", "//! the fields.", ""]
    for dev in data["device"]:
        out += render_device(dev)
    return "\n".join(out)


def main(argv=None) -> int:
    ap = argparse.ArgumentParser(description=__doc__.splitlines()[0])
    ap.add_argument("--check", action="store_true")
    ap.add_argument("--root", type=Path, default=Path(__file__).resolve().parent.parent.parent)
    args = ap.parse_args(argv)
    try:
        text = render(load(args.root / SOURCE))
    except (DeviceError, tomllib.TOMLDecodeError) as e:
        print(f"{SOURCE}: {e}", file=sys.stderr)
        return 1
    path = args.root / OUT_RS
    if not args.check:
        path.write_text(text)
        print(f"wrote {OUT_RS}")
    elif not path.exists() or path.read_text() != text:
        print(f"{OUT_RS} is not current; run make gen", file=sys.stderr)
        return 1
    return 0


if __name__ == "__main__":
    sys.exit(main())
