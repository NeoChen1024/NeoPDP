# NeoVAX: a MicroVAX 3900 (KA650)

> **Status:** Planned architecture (design baseline recorded 2027-01-02). No VAX
> specifications, emulator crates, or RTL modules exist in the repository yet.

NeoVAX is the planned third machine in this repository: a MicroVAX 3900 (KA650)
targeting the `ADP-XC7K160` Kintex-7 FPGA board (pinned in
[ADP-XC7K160](https://github.com/NeoChen1024/ADP-XC7K160), commit `b1bda89`).
It comprises a pure-Rust software reference core (`vax-core-soft`), an SLJIT
dynamic recompiler (`vax-soft-jit`), and a custom out-of-order SystemVerilog
core coupled to a dual-core RISC-V Linux soft PS and a hardware 802.1Q VLAN
Ethernet switch on the same FPGA.

Target guest operating systems are 4.3BSD-Quasijarus, NetBSD/vax, Ultrix, and
OpenVMS.

## Design decisions

All decisions below were made on 2027-01-02 unless noted otherwise.

- **Single repository (`vax/` alongside `pdp10/` and `pdp11/`).** NeoVAX stays
  in this repository as a fourth slice (`common/`, `pdp10/`, `pdp11/`, `vax/`)
  so it directly shares `emu/common/engine` (run loop, console, socket,
  scripts, record/replay, NAT), `emu/common/unibus-devices` (MSCP, DZ11, and
  DELQA), `emu/common/sljit`, `spec/common/` generators, `tb/mutate.py`,
  `mk/rtl.mk`, and `mk/oracle.mk`. `vax/` must not depend on `pdp10/` or
  `pdp11/`, and `mk/vax.mk` / `verify-vax` stay isolated from `verify-pdp10`
  and `verify-pdp11`.
- **Target model: MicroVAX 3900 / KA650 (CVAX subset).** Compared to the
  VAX-11/780, the DEC Standard 032 MicroVAX subset omits packed decimal,
  `EDITPC`, complex string/CRC/polynomial instructions, `G`/`H`-float, and
  PDP-11 compatibility mode — guest OSes already emulate those instructions via
  emulated-instruction traps. KA650 uses Q-bus (`Q22`), MSCP (`RQDX3`/UDA50),
  DELQA Ethernet, and a serial console, aligning closely with NeoKB11's device
  set while supporting up to 512 MiB of physical RAM.
- **Target board: `ADP-XC7K160` (`XC7K160T`).** The board provides 101,400
  LUTs, 202,800 flip-flops, 325 RAMB36 tiles, 600 DSP48E1 slices, 1 GiB of
  32-bit DDR3, a 10/100 MII Ethernet PHY (`DM9161CEP`), a 4-bit SD card slot,
  and an RS-232 UART **[measured]** (`ADP-XC7K160` `b1bda89`, `README.md` and
  `docs/fpga.md`), with no hard ARM PS.
- **Soft PS: dual-core in-order `RV64GC` running Alpine Linux on F2FS.** A
  dual-core in-order RISC-V Linux SoC in the FPGA acts as the PS, mirroring the
  PYNQ-Z2 split used by `kb11-core-pl`: Core 0 runs Linux, F2FS (LZ4
  compression, wear-leveling, and page cache for guest disk images on SD), and
  management networking, while Core 1 (`isolcpus=1`) polls the VAX PL core and
  handles rare-instruction assist. Alpine Linux (`riscv64`, OpenRC + musl)
  replaces Debian 13/systemd for fast boot while keeping the existing Linux
  6.18.64 kernel and board drivers from `ADP-XC7K160` `b1bda89`. In-order
  `RV64GC` (such as single-issue `VexiiRiscv`) is chosen over `RV32IMAC`
  because `rustc 1.101.0` provides built-in `riscv64gc-unknown-linux-musl`
  targets (no `riscv32imac-unknown-linux-*` target exists) **[measured]**
  (2027-01-02, `rustc --print target-list`) and directly reuses the board's
  64-bit Linux kernel and drivers.
- **Independent hardware VAX Ethernet via a 3-port 802.1Q VLAN switch.** VAX
  networking does not traverse the soft PS. A small 3-port 100 Mbps VLAN switch
  shares the board's single MII PHY between the PS (`adp-ethmac`) and a
  hardware DELQA controller that DMAs directly into VAX DDR3.
- **VAXstation bitmap display via QVSS (`VCB01`) and Soft-PS VNC.** The board
  has no HDMI output, while the soft PS has a 94 Mbps management Ethernet port.
  Emulating the Q-bus QVSS (`VCB01`) 1024×864 monochrome framebuffer turns the
  KA650 into a VAXstation 3200 over standard VNC (shared between PC and FPGA
  board builds). Placing QVSS's 256 KiB VRAM directly in VAX DDR3 avoids
  per-pixel PS traps while Core 0 streams dirty tiles and feeds VNC keyboard and
  mouse events into the emulated LK201/VSXXX interface. Color QDSS (`VCB02`)
  remains an optional future PS-rendered extension.
- **Reference-first verification and SLJIT acceleration.** `vax-core-soft`
  (pure safe Rust) is the golden reference verified against SIMH `vax` and DEC
  diagnostics. `vax-soft-jit` shares `emu/common/sljit` with `kb11-soft-jit`.
  The OoO RTL core co-simulates instruction-by-instruction against
  `vax-core-soft`.
- **No proprietary ROMs or OS images in git.** KA650 boot ROMs and proprietary
  OS media (Ultrix, OpenVMS) remain local; public distributions (4.3BSD,
  NetBSD/vax) are pinned by URL and SHA-256 in `third-party.lock`.

## System map on `ADP-XC7K160`

```mermaid
flowchart LR
    PHY["DM9161CEP 10/100 MII PHY (802.1Q Trunk)"] <--> SW["3-Port 802.1Q VLAN Switch + Shared LiteEth MAC"]
    SW <-->|"Port 1 (PS VLAN: SSH + VNC)"| ETHPS["adp_ethmac DMA"]
    SW <-->|"Port 2 (VAX VLAN, untagged)"| DELQA["Hardware DELQA DMA"]

    ETHPS <--> PS["Dual-Core In-Order RV64GC Soft PS (Alpine Linux + F2FS)"]
    SD["4-bit SD Card (50 MHz)"] <--> PS
    UART["RS-232 COM1"] <--> PS

    PS <-->|"Mailbox / CSRs (Core 1 isolated)"| VAX["2-Wide OoO VAX Core (KA650)"]
    PS <-->|"AXI / L2 (Core 0 reads QVSS VRAM)"| DRAM["LiteDRAM 1 GiB DDR3 (100 MHz / DDR3-800)"]
    VAX <-->|"Native 256-bit Port"| DRAM
    DELQA <-->|"Direct DMA to VAX RAM"| DRAM

    DRAM --- P1["512 MiB Linux + F2FS Page Cache"]
    DRAM --- P2["512 MiB VAX Physical RAM (incl. 256 KiB QVSS VRAM)"]
```

### Clock, memory, and FPGA resource budget

Running the shared system clock at **100 MHz** satisfies three goals at once:
easier timing closure for the out-of-order VAX core, DDR3-800 calibration with
12–15 IDELAY tap margin and 2,568 MiB/s write / 2,555 MiB/s read BIST bandwidth
**[measured]** (`ADP-XC7K160` `b1bda89`, `litex/README.md`), and an exact
50 MHz even-divider SD card clock reaching 15.3 MB/s read and 13.0 MB/s write
with 128 KiB requests **[measured]** (`ADP-XC7K160` `b1bda89`,
`litex/linux/README.md`).

The 1 GiB DDR3 is partitioned cleanly via device tree `reserved-memory`:

- **512 MiB** for Alpine Linux, the `neovax` host process, and the F2FS page
  cache holding active guest disk blocks.
- **512 MiB** for VAX physical RAM (the architectural physical RAM ceiling of
  classic 30-bit VAX systems), accessed uncached by the soft PS and directly
  by the OoO VAX core and hardware DELQA via dedicated LiteDRAM ports.

| Subsystem | LUTs | RAMB36 | Basis |
|---|---|---|---|
| `XC7K160T` available | 101,400 | 325 | **[measured]** (`ADP-XC7K160` `b1bda89`, `docs/fpga.md`) |
| LiteDRAM (100 MHz, DDR3-800) | ~7,000 | ~10 | **[measured]** (`6,970 LUT` with BIST, `litex/README.md`) |
| Dual-core in-order `RV64GC` (`VexiiRiscv`) + LiteSDCard + `adp_ethmac` + UART + XADC | ~15,000–25,000 | ~30–50 | **[estimate]** (smaller than 2× OoO NaxRiscv reference SoC at `73,301 LUT`, `litex/README.md`; verify by synthesis before Stage 3) |
| 3-port 802.1Q VLAN switch + hardware DELQA | ~1,500–3,000 | ~4–8 | **[estimate]** |
| 2-wide OoO VAX core + L1I/L1D + TLB/PTW + F/D FPU + optional L2 | ~40,000–55,000 | ~120–200 | **[estimate]** (leaves ~10–35% routing headroom at 100 MHz) |

> Note: `XC7K160T` on the board is marked speed grade `-1`, while LiteX and
> DDR3 builds in `ADP-XC7K160` target `-2` (`docs/fpga.md`). Timing sign-off
> rules for NeoVAX will follow the same `-1` hold / `-2` setup policy once
> synthesis starts.

## 3-port 802.1Q VLAN switch and hardware DELQA

Sharing the single `DM9161CEP` 10/100 MII PHY through a 3-port static VLAN
switch avoids both soft-PS packet-forwarding overhead and hub broadcast
pollution:

- **Port 0 (external MII trunk):** Connects to a managed switch or router via
  the existing `ADPEthPHYMII` receive path and a single shared LiteEth MAC core
  (`ADP-XC7K160` `b1bda89`, `litex/adp_ethmac.py`).
- **Port 1 (soft PS):** Feeds `adp_ethmac` DMA for Alpine Linux management
  (SSH, NTP/PTP, disk image transfers).
- **Port 2 (VAX DELQA):** Feeds a hardware DELQA DMA engine connected directly
  to VAX DDR3.

Packet flow:

1. **RX (Port 0 → Port 1 / Port 2):** The shared RX MAC verifies wire FCS. A
   streaming parser inspects bytes 12–15 for TPID `0x8100` and the 12-bit VID,
   strips the 4-byte 802.1Q tag on access-configured internal ports, and routes
   the untagged Ethernet II frame to Port 1 or Port 2 by VID.
2. **TX (Port 1 / Port 2 → Port 0):** A 2-to-1 packet-level arbiter pulls
   complete frames from Port 1 or Port 2 TX FIFOs, inserts the configured
   4-byte `0x8100 + VID` tag after the source MAC if trunk tagging is enabled,
   and passes the frame to the shared TX MAC for fresh CRC-32 generation and
   64-byte minimum padding.
3. **Wire frame size:** External trunk frames carry up to 1522 bytes with an
   802.1Q tag (1518 bytes standard Ethernet + 4-byte tag); the RX/TX MAC and
   FIFOs must permit 1522-byte frames.
4. **DECnet Phase IV compatibility:** Because Port 0 demultiplexes by VLAN ID
   rather than a fixed MAC address, VAX OSes (Ultrix, OpenVMS) can overwrite
   the DELQA station address via a setup frame (e.g., `AA-00-04-00-xx-xx`)
   without breaking switch routing. The hardware DELQA implements the 14-entry
   setup-frame address filter locally on Port 2.
5. **Unmanaged-switch fallback:** CSR bits (`ps_vid`, `vax_vid`, `ps_tagged`,
   `vax_tagged`, `hairpin`) allow untagged operation with local MAC filtering
   and Port 1 ↔ Port 2 hairpinning when plugged directly into a host or
   unmanaged switch.

## Bitmap display (QVSS and VNC)

Adding a Q-bus graphics option turns the KA650 into a VAXstation 3200 without
adding FPGA video hardware or consuming extra pins:

- **QVSS (`VCB01`) primary target:** A linear 1024×864 1-bit monochrome
  framebuffer (110.6 KiB active bitmap inside a 256 KiB Q-bus VRAM aperture,
  60 Hz), a 16×16 hardware cursor, and an integrated serial interface for the
  LK201 keyboard and VSXXX 3-button mouse. It is supported by 4.3BSD, Ultrix
  (X11 / DECwindows), NetBSD/vax (`qv` / wscons / X11), and OpenVMS (VWS /
  DECwindows).
- **Zero per-pixel traps to the PS:** The 256 KiB QVSS VRAM sits directly in
  VAX DDR3 at the Q-bus VRAM address, marked write-through or uncached in the
  VAX L1D cache. The OoO VAX core draws pixels at native DDR3 speed; only rare
  cursor, scanmap, and LK201/VSXXX register accesses trap to the soft PS.
- **Core 0 RFB/VNC server:** Core 0 of the Alpine Linux soft PS polls the
  110.6 KiB VRAM bitmap at 30–60 Hz, compares 64×64 tiles against the previous
  frame, and sends dirty rectangles over RFB/VNC via Port 1's 94 Mbps
  `adp-ethmac` interface. Incoming VNC key and pointer events translate to
  LK201 keycodes and VSXXX mouse packets, keeping Core 1's VAX polling loop
  undisturbed. The same VNC server works identically in PC builds of `neovax`.
- **QDSS (`VCB02` / GPX) color extension (future):** QDSS provides 4-plane
  (16-color) or 8-plane (256-color) 1024×864 graphics driven by Adder/Viper 2D
  command FIFOs over Q-bus DMA rather than a raw linear framebuffer. Because
  drawing is command-driven, Core 0 can render Adder/Viper commands in software
  into an 8-bit framebuffer and serve it through the same VNC server without
  using FPGA LUTs.

## Out-of-order VAX core

NeoVAX adapts the NeoKB11 out-of-order pipeline (`docs/pdp11/core.md`) to
VAX's variable-length CISC ISA by separating macro-instruction cracking from
fixed-width execution:

- **Frontend (operand cracker + decoded uOp cache):** VAX instructions consist
  of a 1–2 byte opcode followed by 0–6 variable-length operand specifiers
  (register, literal, deferred, auto-increment/decrement, byte/word/long
  displacement, and `[Rx]` indexed prefixes). A dedicated frontend cracks one
  VAX macro-instruction into 1–8 fixed-width RISC-like internal uOps and caches
  hot sequences in a BRAM-backed decoded uOp cache so loops issue 2-wide uOps
  per clock without repeating byte-stream decoding.
- **Atomic macro-instruction retirement (ROB rollback):** VAX requires that a
  page fault on a late operand (for example, the destination of
  `ADDL3 (R0)+,(R1)+,(R2)+`) leave earlier register side effects rolled back
  (outside First-Part-Done string ops). Marking the final uOp of each VAX
  macro-instruction (`is_last_uop`) and retiring macro-instructions atomically
  at the ROB head handles register rollback and store buffering automatically
  without a separate undo log.
- **Virtual memory (P0, P1, S0; 512-byte pages):** A hardware TLB backed by a
  two-level page-table walker FSM handles S0 single-level lookups and P0/P1
  double lookups (translating the P0/P1 PTE virtual address through S0, then
  fetching the target PTE). Because 512-byte pages cause frequent cross-page
  unaligned 32-bit and 64-bit accesses, the LSU cracks cross-page accesses into
  two micro-accesses and checks both TLB translations before retirement.
- **Soft-PS assist boundary:** Hot integer, branch, call-frame, and memory
  operations (and later `F`/`D`-float FPU) execute in RTL. Rare or
  multi-cycle system instructions (`MOVC3`/`MOVC5`, `LDPCTX`/`SVPCTX`,
  interlocked queues `INSQHI`/`REMQTI`, `PROBER`/`PROBEW`, `CHM*` edge cases,
  and initial FPU bring-up) pause the core and execute on Core 1 via
  `vax-core-soft`, keeping RTL area modest and timing clean.
- **Coherence:** Mirrors NeoKB11 (`docs/pdp11/core.md`): the soft PS maps VAX
  DDR3 uncached, and explicit cache-invalidation commands (`FORGET`) flush PL
  lines after PS/MSCP or hardware DELQA DMA writes into VAX RAM.

## Software stack and planned layout

| Path | Role |
|---|---|
| `spec/vax/` | Single definitions of MicroVAX instructions, IPRs, Q-bus devices, and PS/PL `regmap` (populated from DEC manuals when Stage 0 starts) |
| `emu/common/sljit/` | Thin machine-agnostic Rust wrapper over `3rdparty/sljit` (shared by `kb11-soft-jit` and `vax-soft-jit`) |
| `emu/vax/vax-core-soft/` | Pure safe Rust MicroVAX (KA650) CPU, MMU, and `F`/`D`-float FPU behind a `Bus` trait; golden reference |
| `emu/vax/vax-soft-jit/` | SLJIT basic-block dynamic recompiler wrapping `vax-core-soft` as fallback/oracle |
| `emu/vax/vax-machine/` | Physical RAM, KA650 system registers/ROM, Q-bus map, QVSS (`VCB01`) + VNC display server, console UART, clock; imports MSCP/DZ11/DELQA from `unibus-devices` |
| `emu/vax/vax-core-pl/` | Soft-PS driver for the OoO VAX PL core (runs on Alpine Linux `riscv64`) |
| `emu/vax/vax-cosim/` | Instruction-by-instruction Verilator co-simulation against `vax-core-soft` |
| `emu/vax/neovax/` | Main emulator executable (`--cpu soft`, `--cpu jit`, `--cpu pl`) using `emu/common/engine` |
| `rtl/vax/core/` | SystemVerilog OoO VAX core, TLB/PTW, caches, and FPU |
| `rtl/vax/net/` | 3-port 802.1Q VLAN switch and hardware DELQA controller |
| `fpga/vax/` | LiteX SoC integration (`VexiiRiscv` + LiteDRAM + VLAN switch + OoO VAX), Alpine/F2FS image scripts, and Vivado build flow targeting `3rdparty/ADP-XC7K160` |
| `mk/vax.mk` | Modular Make targets (`verify-vax`, `cosim-vax`, `synth-vax`, `oracle-vax`) |

Bit numbering follows VAX convention (LSB-first: bit 0 is LSB, bit 31 is MSB).
Guest addresses and values use hexadecimal (matching VAX manuals and BSD/VMS
tooling).

## Sources of truth and verification

Sources are ranked in order (a lower source never overrules a higher one):

1. **DEC Standard 032 (*VAX Architecture Reference Manual*)** and **KA650 CPU
   System Technical/Maintenance Manuals** (exact instruction semantics, traps,
   IPR definitions, MicroVAX subset rules, and Q-bus/KA650 CSR layouts).
2. **DEC VAX hardware diagnostics** (HCORE / EVKAA / KA650 ROM self-tests).
3. **Peripheral manuals:** MSCP Basic Disk Functions (`AA-L619A-TK`), Q-bus
   storage port (`RQDX3`), DELQA User's Guide (`EK-DELQA-UG`), and QVSS
   (`VCB01`) / LK201 / VSXXX hardware documentation.
4. **Other implementations:** SIMH `vax` (pinned in `oracle/` as an external
   comparison oracle, never copied) and NetBSD/vax / 4.3BSD kernel sources for
   surfacing real guest assumptions.
5. **Repository specs (`spec/vax/`):** single machine-readable source for
   generated Rust decoders, register maps, and SystemVerilog packages.

Verification progression:

- **Unit & oracle checks (`check-oracle-vax`):** instruction-level and random
  sequence comparisons between `vax-core-soft` and SIMH `vax`.
- **JIT differential fuzzing:** block-by-block comparison of `vax-soft-jit`
  against `vax-core-soft` across diagnostics and full OS boots.
- **RTL verification:** instruction-by-instruction co-simulation (`vax-cosim`),
  SymbiYosys formal proofs on key modules (ROB atomic commit, TLB/PTW, VLAN
  switch, DELQA DMA), and mutation testing (`tb/mutate.py`).
- **OS boot & hardware sign-off:** KA650 ROM self-test, 4.3BSD-Quasijarus,
  NetBSD/vax, Ultrix, and OpenVMS boots, plus 100 MHz timing closure on
  `ADP-XC7K160`.

## Staged roadmap

- **Stage 0 — Specs and oracle:** Add `3rdparty/ADP-XC7K160` submodule, pin
  SIMH `vax` in `oracle/`, create `spec/vax/` tables from DEC manuals, and add
  `mk/vax.mk` (updating `AGENTS.md` in the same commit).
- **Stage 1 — Software reference (`vax-core-soft` + `vax-machine`):** Implement
  MicroVAX subset CPU, 2-level MMU, KA650 system board, QVSS (`VCB01`) with VNC
  output, and DELQA in `unibus-devices`; boot KA650 ROM, 4.3BSD-Quasijarus, and
  NetBSD/vax on PC. Keep per-CPU state (`Cpu`, local TLB, per-CPU IPRs) cleanly
  separated from shared RAM and Q-bus devices, and structure the seven VAX
  interlocked instructions (`BBSSI`, `BBCCI`, `ADAWI`, `INSQHI`, `INSQTI`,
  `REMQHI`, `REMQTI`) cleanly so multi-core SMP does not require a rewrite.
- **Stage 2 — SLJIT acceleration (`vax-soft-jit`):** Reuse `emu/common/sljit`
  to eliminate VAX operand-decoding overhead on host builds and OS tests,
  verifying the check-before-commit rollback model against `vax-core-soft`.
- **Stage 3 — `ADP-XC7K160` platform bring-up:** Synthesize dual-core in-order
  `VexiiRiscv` `RV64GC` + LiteDRAM (100 MHz) + 50 MHz SD + Alpine Linux on
  F2FS + the 3-port 802.1Q VLAN switch; confirm exact LUT/BRAM headroom and
  standalone board boot.
- **Stage 4 — Out-of-order VAX RTL core:** Build and co-simulate `rtl/vax/core`
  plus hardware DELQA against `vax-core-soft` (starting with soft-PS assist for
  FPU and complex instructions), boot 4.3BSD and NetBSD/vax on `ADP-XC7K160`,
  then promote hardware `F`/`D`-float and hot paths into RTL.
- **Stage 5 (Future) — Multi-core SMP (`KA650 + VSMP` on host):** Extend
  `vax-core-soft` and `vax-soft-jit` to multi-threaded SMP (`--cpus N`) with
  per-vCPU SLJIT execution loops, host atomic operations for interlocked VAX
  instructions, and cross-CPU IPI / TLB shootdowns — targeting OpenVMS VAX 7.3
  SMP (using a `VSMP`-style virtual SMP extension on KA650) without blocking
  uniprocessor Stages 0–4.

## Open design questions

These items remain open and will be settled by measurement or prototype work
before committing to an implementation:

- **Soft-PS CPU choice and exact LUT budget:** Verify dual-core in-order
  `VexiiRiscv` `RV64GC` LUT/BRAM usage at 100 MHz in Vivado (small L1, minimal
  or no L2) against a single-core `NaxRiscv` or smaller `RV64` core to ensure
  comfortable routing headroom for the OoO VAX core.
- **DELQA vs. SGEC:** DELQA is standard on KA650 (`Q22`) and supported by all
  target OSes (4.3BSD, Ultrix, NetBSD/vax, OpenVMS); evaluate whether a
  separate higher-throughput NIC model is ever needed beyond 100 Mbps wire
  speed.
- **KA650 ROM vs. clean-room boot ROM:** Determine whether all target OSes boot
  cleanly from a minimal clean-room ROM + VMB replacement or whether certain
  guests (especially OpenVMS and Ultrix) require full KA650 ROM console
  callbacks.
- **OoO VAX backend sizing:** Set uOp cache capacity, ROB depth, issue width,
  TLB entries, and L1/L2 cache sizes using a cycle-accurate performance model
  (like `kb11-perf` / `docs/pdp11/perf-model.md`) before writing RTL.
- **Hardware DELQA DMA coherence:** Decide whether DELQA invalidates VAX L1/L2
  via hardware snoop/invalidation messages directly on the VAX cache port or
  through software-coordinated `FORGET` commands.
- **QDSS (`VCB02`) color graphics and VNC placement:** Decide whether to add
  software-emulated QDSS Adder/Viper 8-bit color on Core 0 after QVSS works,
  and whether the RFB/VNC server should live under `emu/vax/` or as a shared
  `emu/common/` crate.
- **Guest OS priority:** Order bring-up among 4.3BSD-Quasijarus, NetBSD/vax,
  Ultrix, and OpenVMS (especially OpenVMS-specific KA650/SSC/console quirks).
- **SMP interface (`Stage 5`):** Decide whether to adopt `vax_mp`'s `VSMP`
  interface directly for OpenVMS VAX 7.3 SMP compatibility, and whether to add
  matching guest SMP support for NetBSD/vax.
