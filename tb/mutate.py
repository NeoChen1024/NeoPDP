#!/usr/bin/env python3
"""Mutation test of a SystemVerilog module (AGENTS.md: make mutate).

Each mutant changes one operator or one constant in one line of the module.
For each mutant, the script builds and runs the Verilator testbench, and runs
the formal tasks of the module if they exist. A mutant is killed if a test
fails. A mutant that does not compile is not counted.

Usage: mutate.py --module NAME [--count N] [--seed S] [--jobs J] [--match REGEX]
  NAME is a file NAME.sv in rtl/pdp10/core, rtl/pdp11/core or a directory of rtl/common. With --match,
  only the lines whose code matches REGEX get mutants (for the code of a new
  behaviour).
  A module with a proof (PROOFS) has that as its first test.
  For rtl/pdp10/core, the test is ks10-cosim with tb/pdp10/core (seeds 1 to 3); `make
  mutate` builds it. For its parts that only the PS uses, the test is
  emu/pdp10/ks10-core-pl/tests/small.rs. For rtl/common/pl and rtl/common/unibus, it is this one
  and the same for the PDP-11. For rtl/pdp11/core, the test
  is kb11-cosim with tb/pdp11/core (seeds 1 to 3), and the clocks of tests/pdp11/clocks/ if
  `make gcc-pdp11` ran. For the other modules of
  rtl/common/panel, the test is emu/pdp10/ks10-panel/tests/pl.rs.

The module without a change must pass the same tests first.

Exit status: 0 if at least one mutant is killed, 1 if none, 2 on an error.
A surviving mutant needs a look: it is a gap in the tests, or a change that
has no effect.
"""

import argparse
import concurrent.futures
import os
import random
import re
import shutil
import signal
import subprocess
import sys
import tempfile
from pathlib import Path

ROOT = Path(__file__).resolve().parent.parent

# (name, pattern, replacement). Each pattern must not match a non-blocking
# assignment "<=".
OPERATORS = [
    ("== to !=", r"==", "!="),
    ("!= to ==", r"!=", "=="),
    ("&& to ||", r"&&", "||"),
    ("|| to &&", r"\|\|", "&&"),
    (">= to >", r">=", ">"),
    ("> to >=", r"(?<![-=>])>(?![=>])", ">="),
    ("+ 1 to + 2", r"\+ 1'b1", "+ 2'd2"),
    ("- 1 to + 1", r"- 1'b1", "+ 1'b1"),
    ("1'b1 to 1'b0", r"1'b1", "1'b0"),
    ("1'b0 to 1'b1", r"1'b0", "1'b1"),
    ("'0 to '1", r"'0(?![0-9])", "'1"),
    ("! removed", r"!(?!=)", ""),
    ("^ to |", r"\^", "|"),
    ("| to &", r"(?<!\|)\|(?!\|)", "&"),
    ("& to |", r"(?<!&)&(?!&)", "|"),
    ("~ removed", r"~", ""),
    ("<< to >>", r"<<", ">>"),
]

CORE_RTL = ["rtl/pdp10/core/pdp10_pkg.sv", "rtl/pdp10/gen/pdp10_ops_pkg.sv", "rtl/pdp10/core/pdp10_decode.sv",
            "rtl/pdp10/core/pdp10_alu.sv", "rtl/pdp10/core/pdp10_divide.sv", "rtl/pdp10/core/pdp10_long.sv",
            "rtl/pdp10/core/pdp10_float.sv", "rtl/pdp10/core/pdp10_sys.sv", "rtl/pdp10/core/pdp10_page.sv",
            "rtl/pdp10/core/pdp10_core.sv", "rtl/pdp10/gen/ks10_ecc_pkg.sv", "rtl/pdp10/core/pdp10_ram.sv", "rtl/pdp10/core/pdp10_mem.sv",
            "rtl/pdp10/core/pdp10_cpu.sv"]
COMMON_PL_RTL = ["rtl/common/pl/pl_port.sv", "rtl/common/pl/pl_link.sv", "rtl/common/pl/pl_trace.sv",
                 "rtl/common/unibus/unibus_cells.sv", "rtl/common/panel/panel_lamps.sv"]
PL_RTL = CORE_RTL + ["rtl/pdp10/gen/regmap_pkg.sv", "rtl/pdp10/gen/panel_pkg.sv"] + COMMON_PL_RTL + [
    f"rtl/pdp10/core/pdp10_{name}.sv" for name in ("panel", "cells", "regs", "pl")]
PANEL_RTL = ["rtl/pdp10/gen/panel_pkg.sv", "rtl/common/panel/panel_video.sv", "rtl/common/panel/panel_tmds.sv", "rtl/common/panel/panel_dvi.sv",
             "rtl/common/panel/panel_lamps.sv", "tb/common/panel/panel_sim.sv"]
COSIM = ROOT / "emu/target/release/ks10-cosim"
COSIM_SEEDS = (1, 2, 3)
# 101: floating point, 201: the work of a system, 301: writes into their own instructions, 401: stops for a debugger,
# 501: stops from outside
KB11_SEEDS = (1, 101, 201, 301, 401, 501, 2, 102, 202, 351, 502, 3, 103, 203)
KB11_RTL = [f"rtl/pdp11/core/kb11_{name}.sv" for name in ("pkg", "decode", "split", "alu", "queue", "eis", "fpu", "fetch", "dcache", "banks", "core")]
KB11_PL_RTL = KB11_RTL + ["rtl/pdp11/gen/regmap_pkg.sv", "rtl/pdp11/gen/panel_pkg.sv"] + COMMON_PL_RTL + [
    f"rtl/pdp11/core/kb11_{name}.sv" for name in ("panel", "mem", "forget", "regs", "pl")]
KB11_COSIM = ROOT / "emu/target/release/kb11-cosim"
KB11_MCA = ROOT / "emu/target/release/kb11-mca"
KB11_TOOLS = ROOT / "build/pdp11-gcc/bin"
KB11_PROBE = "tb/pdp11/core/kb11_probe.sv"


def code_part(line):
    """The part of a line before a comment."""
    i = line.find("//")
    return line if i < 0 else line[:i]


def candidates(text, match=None):
    """All (line number, operator index, column) where an operator applies."""
    out = []
    for ln, line in enumerate(text.splitlines()):
        code = code_part(line)
        if not code.strip() or code.lstrip().startswith(("module", "parameter", "localparam",
                                                         "input", "output", "import", "/*")):
            continue
        if match and not re.search(match, code):
            continue
        for oi, (_, pat, _) in enumerate(OPERATORS):
            for m in re.finditer(pat, code):
                out.append((ln, oi, m.start()))
    return out


def apply(text, cand):
    ln, oi, col = cand
    lines = text.splitlines(keepends=True)
    _, pat, rep = OPERATORS[oi]
    line = lines[ln]
    m = re.compile(pat).match(line, col)
    lines[ln] = line[:col] + m.expand(rep) + line[m.end():]
    return "".join(lines), lines[ln].rstrip()


def run(cmd, cwd, timeout):
    """The exit status and the output of `cmd`. The status is None after `timeout` seconds."""
    # A mutant can loop without an end in a child of a child, so the whole session stops.
    p = subprocess.Popen(cmd, cwd=cwd, stdout=subprocess.PIPE, stderr=subprocess.STDOUT, text=True, start_new_session=True)
    try:
        out, _ = p.communicate(timeout=timeout)
        return p.returncode, out
    except subprocess.TimeoutExpired:
        return None, "timeout"
    finally:
        try:
            os.killpg(p.pid, signal.SIGKILL)
        except ProcessLookupError:
            pass
        p.wait()


def test_panel_mutant(module, text, workdir):
    """Return 'killed: reason', 'survived' or 'invalid: reason'. The test of a module of rtl/common/panel is the picture, against
    that of emu/pdp10/ks10-panel."""
    tree = Path(workdir)
    for rel in PANEL_RTL + ["tb/common/panel/tb_panel.cpp", "rtl/pdp10/gen/panel_map.hex", "rtl/pdp10/gen/panel_tiles.hex"]:
        (tree / rel).parent.mkdir(parents=True, exist_ok=True)
        shutil.copy(ROOT / rel, tree / rel)
    (tree / f"rtl/common/panel/{module}.sv").write_text(text)
    rc, out = run(["nice", "-n", "19", "verilator", "--cc", "--exe", "--build", "-j", "2", "-O3", "-Wno-fatal", "--top-module",
                   "panel_sim", f'-GMAP_FILE="{tree}/rtl/pdp10/gen/panel_map.hex"', f'-GTILES_FILE="{tree}/rtl/pdp10/gen/panel_tiles.hex"',
                   "-Mdir", "obj", "-o", "../tb_panel", "-CFLAGS", "-O2", "-CFLAGS", "-std=c++17"] + PANEL_RTL
                  + ["tb/common/panel/tb_panel.cpp"], tree, 600)
    if rc != 0:
        return "invalid: does not compile"
    return driver_test("ks10-panel", "pl", {"PANEL_MODEL": f"{tree}/tb_panel"})


def driver_test(package, name, env):
    """Run an integration test of emu/ with a model."""
    rc, out = run(["env"] + [f"{k}={v}" for k, v in env.items()] + ["nice", "-n", "19", "cargo", "test", "-q", "--locked",
                   "--release", "-p", package, "--test", name], ROOT / "emu", 400)
    if rc != 0:
        lines = out.splitlines()
        first = next((" ".join(lines[k:k + 2]) for k, l in enumerate(lines) if "panicked" in l), out[-160:])
        return f"killed: {name}.rs: {first.strip()}" if rc is not None else f"killed: {name}.rs timeout"
    return "survived"


def test_pdp10_pl_mutant(source, text, workdir):
    """As test_panel_mutant, for the parts of the PDP-10 core that the PS uses: the driver of the PS with short programs."""
    tree = Path(workdir)
    for rel in PL_RTL + ["tb/common/pl/tb_pl.cpp", "tb/common/pl/axi_memory.h", "tb/pdp10/gen/regmap.h"]:
        (tree / rel).parent.mkdir(parents=True, exist_ok=True)
        shutil.copy(ROOT / rel, tree / rel)
    (tree / source).write_text(text)
    rc, out = run(["nice", "-n", "19", "verilator", "--cc", "--exe", "--build", "-j", "2", "-Wno-fatal", "--assert",
                   "--top-module", "pdp10_pl", "--prefix", "Vpl", "-Mdir", "obj_pl10", "-o", "../tb_pl10", "-CFLAGS", "-O1", "-CFLAGS", "-std=c++17",
                   "-CFLAGS", "-DBEATS=8", "-CFLAGS", f"-I{tree}/tb/pdp10/gen", "-CFLAGS", f"-I{tree}/tb/common/pl"] + PL_RTL
                  + ["tb/common/pl/tb_pl.cpp"], tree, 600)
    if rc != 0:
        return "invalid: does not compile"
    return driver_test("ks10-core-pl", "small", {"KS10_PL_MODEL": f"{tree}/tb_pl10"})


def test_core_mutant(module, text, workdir):
    """As test_panel_mutant, for a module of rtl/pdp10/core."""
    tree = Path(workdir)
    for rel in CORE_RTL + ["tb/pdp10/core/tb_core.cpp", "tb/common/pl/axi_memory.h"]:
        (tree / rel).parent.mkdir(parents=True, exist_ok=True)
        shutil.copy(ROOT / rel, tree / rel)
    (tree / f"rtl/pdp10/core/{module}.sv").write_text(text)
    # Lines come and go often in the small cache. The test of the clocks needs the complete one.
    small = module == "pdp10_mem"
    rc, out = run(["nice", "-n", "19", "verilator", "--cc", "--exe", "--build", "-j", "2", "-Wno-fatal", "--assert"]
                  + ["-GSET_BITS=2"] * small + ["--top-module", "pdp10_cpu", "-Mdir", "obj", "-o", "../tb_core", "-CFLAGS", "-O1",
                   "-CFLAGS", "-std=c++17", "-CFLAGS", f"-I{tree}/tb/common/pl"] + CORE_RTL + ["tb/pdp10/core/tb_core.cpp"], tree, 600)
    if rc != 0:
        return "invalid: does not compile"
    for s in COSIM_SEEDS:
        rc, out = run([str(COSIM), "./tb_core", "--seed", str(s)] + ["--no-clocks"] * small, tree, 120)
        if rc != 0:
            return f"killed: cosim seed {s}: {out.strip()[-160:]}" if rc is not None else "killed: cosim timeout"
    return "survived"


def build_kb11(tree, name, sources, options):
    return run(["nice", "-n", "19", "verilator", "--cc", "--exe", "--build", "-j", "2", "-Wno-fatal", "--assert", "--x-initial", "unique",
                "--x-assign", "unique", *options, "--top-module", "kb11_core", "-Mdir", f"{name}.obj", "-o", f"../{name}", "-CFLAGS", "-O1",
                "-CFLAGS", "-std=c++17", *KB11_RTL, *sources, "tb/pdp11/core/tb_core.cpp"], tree, 600)[0]


def test_clocks(tree):
    """The clocks of the small programs (make clocks-pdp11), for a mutant that only makes the core slower."""
    if build_kb11(tree, "tb_mca", [KB11_PROBE], []) != 0:
        return "invalid: does not compile with kb11_probe.sv"
    programs = sorted(str(p) for p in (ROOT / "tests/pdp11/clocks").glob("*.s"))
    rc, out = run([str(KB11_MCA), "--testbench", "./tb_mca", "--tools", str(KB11_TOOLS), "--short", *programs], tree, 240)
    if rc is None:
        return "killed: clocks timeout"
    expected = (ROOT / "tests/pdp11/clocks.txt").read_text().splitlines()
    wrong = [f"{' '.join(new.split())} (was {old.split()[1]})" for new, old in zip(out.splitlines(), expected) if new != old]
    return f"killed: clocks: {'; '.join(wrong)[:160]}" if wrong or rc != 0 else "survived"


def test_kb11_mutant(module, text, workdir):
    """As test_panel_mutant, for a module of rtl/pdp11/core. Lines come and go often in the small caches."""
    tree = Path(workdir)
    for rel in KB11_RTL + [KB11_PROBE, "tb/pdp11/core/tb_core.cpp"]:
        (tree / rel).parent.mkdir(parents=True, exist_ok=True)
        shutil.copy(ROOT / rel, tree / rel)
    (tree / f"rtl/pdp11/core/{module}.sv").write_text(text)
    if build_kb11(tree, "tb_core", [], ["-GSET_BITS=2"]) != 0:
        return "invalid: does not compile"
    for s in KB11_SEEDS:
        rc, out = run([str(KB11_COSIM), "./tb_core", str(s)], tree, 120)
        if rc != 0:
            return f"killed: cosim seed {s}: {out.strip()[:120]!r}" if rc is not None else "killed: cosim timeout"
    # The programs that found an error before. All of them run with the small caches here.
    rc, out = run([str(ROOT / "tests/pdp11/core-seeds.sh"), str(KB11_COSIM), "./tb_core", "./tb_core"], tree, 240)
    if rc != 0:
        return f"killed: core-seeds: {out.strip()[-160:]!r}" if rc is not None else "killed: core-seeds timeout"
    return test_clocks(tree) if KB11_TOOLS.is_dir() else "survived"


def test_kb11_pl_mutant(source, text, workdir):
    """As test_panel_mutant, for the parts of the PDP-11 core that the PS uses: the driver of the PS with random programs."""
    tree = Path(workdir)
    for rel in KB11_PL_RTL + ["tb/common/pl/tb_pl.cpp", "tb/common/pl/axi_memory.h", "tb/pdp11/gen/regmap.h"]:
        (tree / rel).parent.mkdir(parents=True, exist_ok=True)
        shutil.copy(ROOT / rel, tree / rel)
    (tree / source).write_text(text)
    rc, out = run(["nice", "-n", "19", "verilator", "--cc", "--exe", "--build", "-j", "2", "-Wno-fatal", "--assert",
                   "--top-module", "kb11_pl", "--prefix", "Vpl", "-Mdir", "obj_pl", "-o", "../tb_pl", "-CFLAGS", "-O1", "-CFLAGS", "-std=c++17",
                   "-CFLAGS", "-DBEATS=4", "-CFLAGS", f"-I{tree}/tb/pdp11/gen", "-CFLAGS", f"-I{tree}/tb/common/pl"] + KB11_PL_RTL
                  + ["tb/common/pl/tb_pl.cpp"], tree, 600)
    if rc != 0:
        return "invalid: does not compile"
    model = {"KB11_PL_MODEL": f"{tree}/tb_pl"}
    result = driver_test("kb11-core-pl", "small", model)
    return result if result != "survived" else driver_test("kb11-core-pl", "small", model | {"PL_RANDOM": "1"})


def test_proof(source, sby, text, workdir):
    """The proof of a module that has one, with the files that it names. Only the unbounded part: it also fails if it cannot
    decide."""
    home = (ROOT / sby).parent
    # The sections of the file: the lines after their names.
    parts = re.split(r"^\[(\w+)\]\n", (ROOT / sby).read_text(), flags=re.M)
    section = {name: [line.split() for line in lines.splitlines() if line] for name, lines in zip(parts[1::2], parts[2::2])}
    tasks = [line[0] for line in section["tasks"] if line[0].startswith("prove")]
    files = [(home / line[-1]).resolve().relative_to(ROOT) for line in section["files"]]
    tree = Path(workdir)
    for rel in [*map(str, files), sby]:
        (tree / rel).parent.mkdir(parents=True, exist_ok=True)
        shutil.copy(ROOT / rel, tree / rel)
    (tree / source).write_text(text)
    for task in tasks:
        rc, _ = run(["nice", "-n", "19", "sby", "-f", "-d", f"formal_{task}", Path(sby).name, task], (tree / sby).parent, 600)
        if rc != 0:
            return "killed: proof" if rc is not None else "killed: proof timeout"
    return "survived"


# The parts that only the PS uses.
PDP10_PL_ONLY = ("pdp10_regs", "pdp10_cells", "pdp10_panel")
KB11_PL_ONLY = ("kb11_mem", "kb11_forget", "kb11_regs", "kb11_panel")
REGS_PROOF = "tb/pdp10/core/pdp10_regs.sby"
PROOFS = {"unibus_cells": "tb/common/unibus/unibus_cells.sby", "pl_link": "tb/common/pl/pl_link.sby", "pl_port": REGS_PROOF,
          "kb11_forget": "tb/pdp11/core/kb11_forget.sby", "pdp10_regs": REGS_PROOF, "pdp10_cells": REGS_PROOF}


def main(argv=None):
    ap = argparse.ArgumentParser(description="Mutation test of a module of rtl/.")
    ap.add_argument("--module", required=True)
    ap.add_argument("--count", type=int, default=20)
    ap.add_argument("--seed", type=int, default=1)
    ap.add_argument("--jobs", type=int, default=max(1, (os.cpu_count() or 2) // 4))
    ap.add_argument("--match", help="mutate only the lines whose code matches this regular expression")
    args = ap.parse_args(argv)

    parts = {"core": "rtl/pdp10/core", "kb11": "rtl/pdp11/core", "unibus": "rtl/common/unibus", "pl": "rtl/common/pl", "panel": "rtl/common/panel"}
    part = next((p for p, d in parts.items() if (ROOT / d / f"{args.module}.sv").exists()), "panel")
    src = ROOT / parts[part] / f"{args.module}.sv"
    if not src.exists():
        print(f"no file {src}", file=sys.stderr)
        return 2
    text = src.read_text()
    cands = candidates(text, args.match)
    rng = random.Random(args.seed)
    chosen = rng.sample(cands, min(args.count, len(cands)))
    where = f" in lines that match {args.match!r}" if args.match else ""
    small10, small11 = "emu/pdp10/ks10-core-pl/tests/small.rs", "emu/pdp11/kb11-core-pl/tests/small.rs"
    shared = part in ("unibus", "pl")
    if args.module in PDP10_PL_ONLY:
        tests = small10
    elif part == "panel":
        tests = "emu/pdp10/ks10-panel/tests/pl.rs"
    elif shared:
        tests = f"{small10}, {small11}"
    elif args.module in KB11_PL_ONLY:
        tests = small11
    elif part == "kb11":
        clocks = "the clocks" if KB11_TOOLS.is_dir() else "the clocks SKIPPED (make gcc-pdp11)"
        tests = f"cosim seeds {KB11_SEEDS}, {clocks}, {small11}"
    else:
        tests = f"cosim seeds {COSIM_SEEDS}"
    tests += f"; formal {'yes' if args.module in PROOFS else 'no'}"
    print(f"{args.module}: {len(cands)} possible mutants{where}, testing {len(chosen)} "
          f"(seed {args.seed}; {tests})")

    def test(mtext):
        with tempfile.TemporaryDirectory(prefix="mutant-") as d:
            source = f"{parts[part]}/{args.module}.sv"
            if args.module in PROOFS:
                result = test_proof(source, PROOFS[args.module], mtext, d)
                if result != "survived":
                    return result
            if shared or args.module in PDP10_PL_ONLY:
                result = test_pdp10_pl_mutant(source, mtext, d)
                if result != "survived" or not shared:
                    return result
            if shared or args.module in KB11_PL_ONLY:
                return test_kb11_pl_mutant(source, mtext, d)
            if part == "kb11":
                result = test_kb11_mutant(args.module, mtext, d)
                return result if result != "survived" else test_kb11_pl_mutant(source, mtext, d)
            if part == "panel":
                return test_panel_mutant(args.module, mtext, d)
            return test_core_mutant(args.module, mtext, d)

    def one(c):
        mtext, line = apply(text, c)
        return c, line, test(mtext)

    # If the module itself fails, each mutant looks killed.
    result = test(text)
    if not result.startswith("survived"):
        print(f"{args.module}: the tests fail without a change: {result}", file=sys.stderr)
        return 2

    killed = survived = invalid = 0
    with concurrent.futures.ThreadPoolExecutor(args.jobs) as ex:
        for c, line, result in ex.map(one, chosen):
            ln, oi, _ = c
            print(f"  line {ln + 1:4d} {OPERATORS[oi][0]:14s} {result}")
            print(f"            {line.strip()}")
            if result.startswith("killed"):
                killed += 1
            elif result.startswith("invalid"):
                invalid += 1
            else:
                survived += 1
    print(f"{args.module}: killed {killed}, survived {survived}, invalid {invalid}")
    return 0 if killed > 0 else 1


if __name__ == "__main__":
    sys.exit(main())
