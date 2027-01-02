# NeoPDP

My own implementations of two DEC PDP computers, built from scratch in SystemVerilog and Rust to run real operating
systems on a [PYNQ-Z2](https://github.com/NeoChen1024/PYNQ-Z2) FPGA board or on a Linux PC.

| Machine | Architecture | Runs | FPGA core (100 MHz) |
|---|---|---|---|
| **NeoKS10** | PDP-10 (KS10) | [ITS](https://github.com/PDP-10/its) | 6-stage pipelined |
| **NeoKB11** | PDP-11/70 | RT-11, Unix V5, 2.11BSD | 2-wide out-of-order |

On the PYNQ-Z2, each CPU runs in the programmable logic while a Rust program on the ARM cores handles devices (disks,
tapes, terminals, networking, console) and rare instructions. On a PC without a board, the same Rust program runs with
a software CPU backend instead.

These are not cycle-accurate museum replicas. Nothing here copies the original speeds or timings, and hardware quirks
that no software depends on are left out. The goal is to run the real operating systems cleanly and as fast as the
Zynq-7020 allows.

![The front panel of NeoKS10 while MacLisp runs a loop under ITS](docs/pdp10/images/front-panel.png)

![The front panel of NeoKB11 while 2.11BSD compiles](docs/pdp11/images/front-panel.png)

## What's in here

* **NeoKS10** (`neoks10`, [emulator](docs/pdp10/emulator.md), [core](docs/pdp10/core.md)): a KS10-compatible PDP-10
  that boots ITS, talks TELNET, FTP, SMTP, and FINGER over [Chaosnet](docs/pdp10/emulator.md#chaosnet) (UDP) or
  user-mode NAT [TCP/IP](docs/pdp10/emulator.md#tcpip) (no root or TUN device), compiles MUDDLE, and rebuilds ITS from
  source. Three interchangeable CPU backends:
  * `--cpu soft`: Rust interpreter, also used as the verification reference.
  * `--cpu pl`: 6-stage pipelined 100 MHz FPGA core with paging, a 16 Ki-word cache, a branch target table, and
    hardware floating point.
  * `--cpu uop`: KS10 data-path model that executes the real microcode, one microinstruction at a time.
* **NeoKB11** (`neokb11`, [architecture](docs/pdp11/architecture.md), [core](docs/pdp11/core.md)): a PDP-11/70 with
  3840 KiB of memory, full MMU, hardware EIS and FP11-C floating point, RK11, RH70 and UDA50 disks, TM11 tapes, a DZ11
  terminal multiplexer, and TCP/IP over DEUNA Ethernet or SLIP through the same user-mode NAT. Runs `--cpu soft` (Rust
  interpreter) or `--cpu pl` (2-wide out-of-order 100 MHz FPGA core with a 32-entry window). Boots RT-11, Unix V5
  (including self-hosted kernel builds), and 2.11BSD installed from its original distribution tape.
* **Front panel** ([docs](docs/common/front-panel.md)): desktop windows (`neoks10-panel`, `neokb11-panel`) or direct
  1280x720 HDMI output from the FPGA. NeoKS10 uses a KI10-style layout (the real KS10 only had three lamps); NeoKB11
  places an 11/70 console in the center surrounded by pipeline and window status lamps. Both include a red LED MIPS
  counter.
* **Shared engine and tools** ([engine](docs/common/engine.md), [PDP-10 console](docs/pdp10/console.md),
  [PDP-11 console](docs/pdp11/console.md)): deterministic record and replay of full sessions, checkpoints, breakpoints,
  automation scripts, and a Unix control socket.
* [`archive/`](archive): earlier experiments that are no longer maintained, including my
  [first FPGA KS10 core](archive/ucode-core/README.md) that ran the original microcode on the original data path
  (faithful, but too slow).

## Quickstart

You need Rust and Python 3. Building ITS also requires the build tools of [PDP-10/its](https://github.com/PDP-10/its).

```shell
git clone --recursive https://github.com/NeoChen1024/NeoPDP
cd NeoPDP
```

### PDP-10 (ITS) on a PC

ITS has to be built once from the submodule, which takes a while:

```shell
make -C 3rdparty/its EMULATOR=pdp10-ks
(cd emu && cargo build --release -p neoks10 -p neoks10-panel)
```

Work on a copy of the disk and write a small config file:

```shell
mkdir ~/its && cp 3rdparty/its/out/pdp10-ks/rp0.dsk ~/its/
cat > ~/its/its.toml <<'END'
[disk.0]
image = "rp0.dsk"

[chaosnet]          # gives ITS the date

[imp.forward]
10023 = 23          # telnet localhost 10023, then Ctrl-Z
END
emu/target/release/neoks10 run ~/its/its.toml
```

Your terminal is now the KS10 console:

1. Press `Ctrl-]` to open the operator console, type `boot disk`, then press Enter on an empty line to return.
2. At `DSKDMP`, type `its` and Enter, then `ESC` and `g`.
3. Wait until ITS prints the time (`IT IS NOW ...`), press `Ctrl-Z`, and log in with `:login yourname`.

`Ctrl-]` followed by `quit` exits ([docs/pdp10/console.md](docs/pdp10/console.md) lists all commands). To open the
front panel in another terminal:

```shell
emu/target/release/neoks10-panel --control ~/its/neoks10.sock
```

### PDP-11 (2.11BSD, RT-11, Unix V5) on a PC

```shell
(cd emu && cargo build --release -p neokb11 -p neokb11-panel)
```

[2.11BSD for NeoKB11](https://github.com/NeoChen1024/2.11BSD) has an installation tape with faster libraries and a kernel for
this machine, including networking. Its compiler is [`kb11cc`](https://github.com/NeoChen1024/kb11cc), which also built the
whole system. `make bsd-install` installs it onto an RA92 image in less than a minute:

```shell
make references                         # the tape, and also the DEC manuals
make bsd-install
cp build/211bsd-install/net.dsk bsd.dsk
cat > bsd.toml <<'END'
[disk.0]
image = "bsd.dsk"

[boot]
device = "disk"
unit = 0

[deuna.forward]
10023 = 23                              # telnet localhost 10023
END
emu/target/release/neokb11 run bsd.toml
```

Press Enter at `:`, `Ctrl-D` at `#`, and log in as `root`. To expose eight serial login lines (ports 10100 to 10107),
add a `[dz11]` section with `listen = "127.0.0.1:10100"`.

For RT-11 or Unix V5, bring your own RK05 disk image (I cannot distribute those):

```shell
emu/target/release/neokb11 rt11.dsk     # writes to the image, so use a copy
emu/target/release/neokb11-panel        # front panel in another terminal
```

Unix V5 starts at an `@` prompt: type `unix`, then log in as `root`. `Ctrl-]` opens the operator console (`help` lists
commands).

### Running on a PYNQ-Z2 board

The board runs the Linux image from [PYNQ-Z2](https://github.com/NeoChen1024/PYNQ-Z2) (pinned in `3rdparty/PYNQ-Z2`).
You need Vivado for synthesis, a USB cable for JTAG, and the Rust target `armv7-unknown-linux-musleabihf`:

```shell
# NeoKS10
make synth                                                      # build/fpga/core-10/core.bit
sh 3rdparty/PYNQ-Z2/jtag/load.sh build/fpga/core-10/core.bit    # volatile load, flash is not touched
(cd emu && cargo build --release -p neoks10 --target armv7-unknown-linux-musleabihf)

# NeoKB11
make synth-pdp11                                                # build/fpga/kb11-10/core.bit
sh 3rdparty/PYNQ-Z2/jtag/load.sh build/fpga/kb11-10/core.bit
(cd emu && cargo build --release -p neokb11 --target armv7-unknown-linux-musleabihf)
```

Copy the ARM binary, disk image, and config file to the board, then start it with `--cpu pl`:

```shell
sudo ./neoks10 run its.toml --cpu pl    # or: sudo ./neokb11 run bsd.toml --cpu pl
```

The HDMI front panel (1280x720) comes up automatically.

## Verification

Booting an operating system hides a lot of CPU bugs, so both machines are tested against diagnostics, reference
emulators, and each other:

* **Reference emulators**: random programs are compared against SIMH `pdp10-ks` and KLH10 for NeoKS10 (every difference
  is fixed or recorded in [docs/pdp10/discrepancies.md](docs/pdp10/discrepancies.md)), and against SIMH PDP-11 for
  NeoKB11 (including output disk and compiled kernel checksums for RT-11, Unix V5, and 2.11BSD).
* **Co-simulation**: both SystemVerilog cores emit a retirement record per instruction and are checked
  instruction-by-instruction against the Rust interpreters in Verilator across random programs, DEC diagnostics, and
  full OS sessions (ITS, RT-11, Unix V5, and 2.11BSD).
* **DEC diagnostics**: processor, memory management, and floating-point diagnostics run on both the software processors
  and the FPGA cores. Some device diagnostics still expose faults in the device models;
  [docs/pdp10/verification.md](docs/pdp10/verification.md) has the full list, including failures.
* **Record and replay**: board runs can be recorded and replayed on a PC; the final processor state, console output,
  and disk image must match bit for bit.
* **Microcode model**: `neoks10 --cpu uop` boots ITS on the ITS microcode and brings the TOPS-10 7.04 tape up to the
  monitor on DEC's microcode.

## Rough numbers

Board numbers are at 100 MHz on a PYNQ-Z2; PC reference numbers are `--cpu soft` on a Ryzen 7 5700X3D.

### NeoKS10

* ~35 MIPS in a MacLisp floating-point loop on the board (2 to 3 clocks per instruction), vs. ~25 MIPS in `make mips`
  on the PC. For scale, Foonly, Inc. quoted 0.4 MIPS for a real KS10, 1.5 MIPS for a KL10, and
  [3.5](https://bitsavers.trailing-edge.com/pdf/dec/pdp10/KC10_Jupiter/memos/foonly_19840410.pdf) to
  [4.5 MIPS](https://bitsavers.trailing-edge.com/pdf/foonly/Foonly_Product_Overview.pdf) for their ECL F1.
* Boots ITS to login in ~5 seconds on the board (`--pace fast`), and rebuilds ITS from source in 33 minutes on the
  board (22 minutes on the PC).
* Resource usage (core + HDMI front panel): ~12,000 LUTs, 48 block RAMs, and 18 DSP blocks on the Zynq-7020.

### NeoKB11

* Real workloads on the board: 77 MIPS in a Unix V5 session (72 MIPS compiling its own kernel in 2 seconds), 61 MIPS on
  RT-11 file work, and 86 MIPS compiling the 2.11BSD kernel (3.13 billion instructions in 36 seconds, vs. 70 seconds on
  the PC interpreter).
* 2.11BSD benchmarks on the board, from the original `cc -O` / [`kb11cc`](https://github.com/NeoChen1024/kb11cc) `-O -lto` / patched
  GCC 16 `-O2` (full tables and reproduction via `make bench-pdp11` in
  [docs/pdp11/benchmarks.md](docs/pdp11/benchmarks.md)):
  * CoreMark: 57.8 / 273.3 / 238.1 iterations/s (2.73 CoreMark/MHz with `kb11cc`).
  * Dhrystone 2.2 without inlining, so `kb11cc` has no `-lto` here: 151,899 / 187,500 / 295,567 passes/s (a
    [real 11/44](https://github.com/davepl/pdpsrc/blob/403fa682942882b6c35775e90aeb99845af52c02/bsd/BENCHMARK-RESULTS-20261019.txt)
    scores 738 with `cc -O`).
  * Whetstone (double precision, with the faster `libfm`): 44.2 / 92.3 / 102.1 MWIPS (vs. 36.9 / 83.0 / 90.9 MWIPS on the
    PC interpreter).
  * `mnist test` (10,000 images, 9855 correct): 12.2 s / 8.2 s / 6.8 s (vs. 22.7 s / 18.2 s / 14.2 s on the PC interpreter).
* The Rust interpreter on the board's ARM core runs at 2.2 to 2.9 MIPS.
* Resource usage (core + HDMI front panel): ~34,000 LUTs on the Zynq-7020.

## Docs and roadmap

* Architecture, design decisions, and document indexes: [docs/pdp10/architecture.md](docs/pdp10/architecture.md) and
  [docs/pdp11/architecture.md](docs/pdp11/architecture.md). `emu/`, `rtl/`, `tb/`, `fpga/`, `spec/`, `tests/`, and
  `docs/` all share the same `common/`, `pdp10/`, and `pdp11/` layout.
* NeoKS10 conformance levels: [docs/pdp10/conformance.md](docs/pdp10/conformance.md). Parked ideas include
  [dual-issue for the KS10](docs/pdp10/dual-issue.md) (a prototype gained only ~1%) and running TOPS-10 or TOPS-20 on
  the FPGA core.
* Run `make` to list all targets, and `make check` for formatting, lint, unit tests, and short random runs.
  [AGENTS.md](AGENTS.md) documents the repository workflow and verification rules.

The ITS microcode defines KS10 behavior, and DEC manuals and schematics on
[bitsavers](https://bitsavers.org/pdf/dec/pdp10/KS10) fill the gaps. Manuals, diagnostics, and system images are kept
outside the repo; `make references` downloads them from [third-party.lock](third-party.lock).

## License

MIT; see [LICENSE](LICENSE). Third-party material keeps its own license: the submodules in `3rdparty/`, the emulator
patches in `oracle/`, and the files listed in `third-party.lock`.

## Credits

* [PDP-10/its](https://github.com/PDP-10/its), for keeping ITS and its build alive.
* [bitsavers](https://bitsavers.org/pdf/dec/pdp10/KS10), for keeping the DEC documents available.
* [KLH10](https://github.com/PDP-10/klh10), [SIMH `pdp10-ks`](https://github.com/larsbrinkhoff/ka10-simh), and
  [Open SIMH](https://github.com/open-simh/simh), the reference emulators.
* [KS10FPGA](https://github.com/KS10FPGA/KS10FPGA), a KS10 that runs the DEC microcode in an FPGA and a reference for
  the data path.
* [fpdpga](https://github.com/aap/fpdpga), the PDP-6 and KA10 in an FPGA.
