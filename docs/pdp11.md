# NeoKB11: a PDP-11/70

This document is the plan of the second machine, a PDP-11/70, and the state of
its parts. Step 1 is done: the processor in software,
`emu/pdp11/kb11-core-soft`. "Decisions" is decided. The steps that are not done
are a proposal, and "Open points" lists what must be decided before the step
that needs it.

## Decisions

All are of 2026-12-27.

1. The second machine is a PDP-11/70. The layout of its front panel exists
   (`tests/panel/pdp1170/`).
2. RT-11 is the first system. It needs the smallest machine (see
   [What the first systems need](#what-the-first-systems-need)).
3. All machines stay in one repository. A shared interface changes often while
   the second machine grows. In one repository, one commit changes the
   interface and all its users.
4. The repository gets the name NeoPDP. NeoKS10 stays the name of the KS10.
   The new name comes with the move of the directories (step 3).
5. Disk images of RT-11, Unix and XXDP+ stay local. They are not in the
   repository. A test takes the path of an image from a variable, as with
   `KS10_ITS_DISK`. Without the image, the test prints SKIPPED: a skip is not a
   pass.
6. The name of the machine is NeoKB11: KS10 and KB11 are both names of a
   processor. The crates have the names `kb11-*` and are in `emu/pdp11/`.
7. There is no model of the cache. It always misses, and there is no parity
   error: the error registers and the Hit/Miss register read 0, and the control
   and maintenance registers keep their bits. EKBA writes the control register
   before its first test.
8. The behaviour of a KB11 that no program can need is not copied. The
   comment in the code and a test name each such case.
9. The front panel is a display only ([`front-panel.md`](front-panel.md)). The
   console changes the switches and the two rotary switches.

## What the first systems need

The simulator PDP-11 of SIMH (<https://github.com/open-simh/simh>, commit
87eb7d5e) ran each system with three devices only: the DL11 console, the KW11-L
clock at 60 Hz, and one RK05 on the RK11 **[measured]** (2026-12-27).

| System | Processor and memory | Result |
|---|---|---|
| RT-11SJ V04.00C | 11/70, 256 KiB | Prompt, `SHOW CONF`, `DIR`, Dungeon |
| RT-11SJ V04.00C | 11/70, 56 KiB | The same |
| RT-11SJ V04.00C | 11/40, 56 KiB | The same |
| RT-11SJ V04.00C | 11/05, 56 KiB: no EIS, no floating point, no memory management | The same |
| Unix V5 | 11/70, 256 KiB | Login and shell. Memory management is on (`MMR0` 000357, `MMR3` 0) |

- RT-11 does not use memory management: bit 0 of `MMR0` was 0 at the end of each
  run.
- RT-11 looks for the options of the processor and prints them. Thus a register
  that the machine does not have must give a bus timeout, not a value.
- MASSBUS, DZ11 and RP06 are not necessary for the first three steps.

## Sources

The order below follows the idea of `AGENTS.md`: a lower source cannot overrule a
higher source.

1. The DEC hardware documents of the KB11-C and the FP11-C: the engineering
   drawings (`MP0KB11-C0`, `MP00038`) and the technical manuals
   (`EK-KB11C-TM-001`, `EK-FP11C-MM-01`).
2. The expected values of the DEC diagnostics for the 11/70 (XXDP+).
3. The handbooks:
   - *PDP-11/70 Processor Handbook*, 1977-78: chapter 5 (processor control),
     chapter 6 (memory management and the Unibus map), chapter 8 (floating
     point).
   - *PDP-11 Architecture Handbook*, 1983, appendix B: a table of the
     differences between the processors, with a column for the 11/70.
   - *PDP-11 Peripherals Handbook*, 1976: DL11 (page 4-131), KW11-L (page 4-332),
     RK11-D (page 4-433).
4. The systems: RT-11 and Unix show what a system expects. The disk of Unix V5
   has the source of its kernel.
5. Other emulators, first SIMH. They find cases to examine. Their agreement
   does not decide a case.

The first four documents are in
<https://bitsavers.trailing-edge.com/pdf/dec/pdp11/1170/>, the general handbooks in
<https://bitsavers.trailing-edge.com/pdf/dec/pdp11/handbooks/>.

Appendix B is the start of an `impldef` table for the PDP-11, as
`spec/impldef.toml` is for the KS10.

## Tests

The method is that of the KS10 ([`verification.md`](verification.md)): the
diagnostics, a differential run against another implementation, and the boot of
a system by a script.

| Command | Test |
|---|---|
| `make diag-pdp11 KB11_XXDP=<rk05.dsk>` | The diagnostics of the processor on `kb11-core-soft`, from a local XXDP+ RK05 image |
| `make oracle-pdp11` | Gets SIMH from the network at the commit of `oracle/simh-pdp11.pin` and builds it with a trace hook |
| `make check-oracle-pdp11` | Random programs on `kb11-core-soft` and on that SIMH (part of `make check`). It compares the PC, the PS, the registers, the CPU error register and all writes before each instruction |

If the two differ and a DEC document or a diagnostic decides against SIMH, the
difference is in a list in `tests/oracle.rs`, and it ends the comparison of
that program. Such a rule can also hide an error of `kb11-core-soft`. This
occurred one time: EKBB found it. Thus `tests/differences.rs` tests this side
of each difference.

**SIMH does not pass all the 11/70 diagnostics.** Thus a difference from SIMH is a
case to examine, and not always an error. The table is the baseline
**[measured]** (2026-12-27, SIMH 87eb7d5e, 11/70 with 1 MiB, 30 s to 85 s for each
program). The titles come from the XXDP+ diagnostic index
(`AH-FG66P-MC`, June 1992) **[manual]**.

| Program | Title | SIMH | `kb11-core-soft` |
|---|---|---|---|
| `EKBAD0` | 11/70 CPU #1 | 39 passes, no error | Passes |
| `EKBBF0` | 11/70 CPU #2 | Errors in the tests 14, 32, 35, 36 and 40 | Passes, with two known errors in test 14 |
| `EKBCD1` | 11/70 cache #1 | Errors. The first: the cache address registers | Not run |
| `EKBDE0` | 11/70 cache #2 | Errors. The first: the abort of a parity error | Not run |
| `EKBEE1` | 11/70 memory management | Errors. The first: `MMR0` reads 171200 after a write of 171000 | Not run |
| `EKBFD1` | 11/70 Unibus map | Errors. The first: the cache address registers | Not run |
| `EKBGC0` | 11/70 power fail | Waits for a power failure | Not run |
| `EQKCE1` | 11/70 instruction exerciser | Waits for a character. Not run further | Not run |
| `EFPAA0` | FP11-C part 1 | Errors. The first: a trap to 244 in test 1 | Not run |
| `EFPBA1` | FP11-C part 2 | No message in 30 s | Not run |
| `CKBAB0` to `CKBDC0` | SXT, SOB, XOR, MARK | No message in 30 s | Passes |
| `CKBEC0` | RTI, RTT | Stops at a HALT | Passes |
| `CKBIB0` | ASH | Repeats without an error | Passes |
| `ZKWAG0` | KW11-L | Error in test 4: the monitor bit of `LKS` | Not run |
| `ZDLAH0`, `ZKLAE0` | DL11 | Stop at a HALT | Not run |

- A diagnostic without a message is not a pass. Its listing or its switch
  settings must show how it reports the end of a pass.
- `KFPA` to `KFPC` test the FP11-F, which is not the floating point of the 11/70.
- The implementation follows a diagnostic only where a program can need the
  behaviour. The tests of the cache data paths and of the parity errors are not
  a goal.
- `CKBA` to `CKBE` ring the bell at the end of a pass, and stop at a HALT if
  they find an error.
- The two known errors of `EKBB` are effects of the microcode in a DIV that
  overflows. A KB11 leaves the complement of a negative dividend in the
  registers, and it sets N and Z for 100000 000000 / 1. The handbook says only
  that the instruction is aborted (page 4-31).

## Steps

| Step | Contents | Test |
|---|---|---|
| 1. Done | The processor in software, as a crate that uses nothing of the KS10: the instructions, the traps, the two register sets, the three modes | `EKBA`, `EKBB` and the 11/45 tests above; 80000 random programs with 1.8 million instructions agree with SIMH, apart from the listed differences **[measured]** (2026-12-27) |
| 2 | DL11, KW11-L, RK11 and a small program with a console and scripts | RT-11 starts from the RK05, and a script plays Dungeon. The panel window shows the lamps |
| 3 | The move to the new directories and the new name | All tests of the KS10 pass. The generated files do not change |
| 4 | Memory management and the Unibus map | The parts of `EKBE` and `EKBF` that apply; Unix V5 |
| 5 | The FP11-C | `EFPA`, `EFPB`; a differential run |
| 6 | The interface for Unibus devices, then the DZ11 of the KS10 on both machines | The tests of the DZ11 on the KS10; the DZ11 diagnostic on the 11/70 |
| 7 | The interface between the engine of `neoks10` and a machine | One console, one set of commands for both machines |

Later work, without an order: RH70 with RP06, larger systems, a core in the PL.

Steps 6 and 7 come late on purpose. An interface with one user is a guess. The
second layout of the front panel showed this: it found a width that was fixed
for the KS10.

## Shared parts

| Part | State |
|---|---|
| `front-panel`, `front-panel-window`, `rtl/panel/`, `plio` | Know no machine |
| `dz11.rs`, `ch11.rs` | Use no 36-bit word. They use the event type and the register table of `ks10-machine` |
| `rh11.rs`, `tm03.rs` | Use 36-bit words in the transfer and in the data formats |
| `unibus.rs`, `imp.rs` | Parts of the KS10. They stay with it |
| The engine, the console, the scripts, the control socket | The text is mostly neutral. The engine uses the type `Cpu` of the KS10 |

A shared part gets a trait for the bus, with the width of the data and the
transfer to the memory. It does not test which machine it is in.

## Directories after the move

| Path | Contents |
|---|---|
| `emu/common/` | Engine, console, front panel, `plio` |
| `emu/unibus/` | Devices of the Unibus |
| `emu/pdp10/` | The crates of the KS10 and `neoks10` |
| `emu/pdp11/` | The crates of the 11/70 |
| `rtl/`, `spec/`, `docs/`, `tests/` | The same division: common, `pdp10/`, `pdp11/` |

- The commit of the move changes only paths, so that the history of each file
  stays easy to follow.
- `AGENTS.md` keeps the common rules. Each machine gets its own list of
  sources.
- The test rows get a name for each machine. A change of a common part runs the
  rows of all machines.

## Open points

1. The name of the program.
2. Which tests of `EKBE` and `EKBF` the processor must pass.
3. The time model: a time for each instruction, or a fixed rate as the KS10 has
   in software.
4. What the KB11 does in the cases that no document gives, and in which this
   processor does the same as SIMH: a JSR with the SP as the link register, the
   SP after a pop that has an address error, and the T bit in the PS of a trap
   vector.
5. If a DEC document gives the microcode of the KB11-C in a form that a program
   can read.
6. Which system a public demonstration can use. The licence of each image must
   be read first.
7. If a core in the PL is a goal of this machine.
