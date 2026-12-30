# The front panel

Both NeoKS10 and NeoKB11 provide a simulated front panel with incandescent-style lamps in two forms:

- A native window on a host computer, connected to a running `neoks10` or `neokb11`.
- An HDMI video output generated directly in the PL on the PYNQ-Z2.

All host and PL panel components are built for both machines ("The parts").

## Decisions

- **Display-only.** The panel has no interactive controls on HDMI or in the host window (`AGENTS.md`, "Rules for the logic"). Lamps can indicate virtual switch positions, which only operator console commands change.
- **Native 720p at 60 fps.** Both HDMI and the host window (`winit` + `softbuffer`) render a 1280 × 720 cell grid at 60 fps using the same generated map and tile ROMs.
- **Shared engine, machine-specific layouts.** Machine-independent renderer and HDMI RTL are separate from machine definitions ("The parts"). NeoKS10 follows the KI10 operator panel ("The layout"; the real KS10 has only three front-panel lamps **[its]**, `doc/kshack/ref.1`, `LT`). NeoKB11 preserves the 11/70 console layout and adds rows above and below for full processor status, devices, and PL core microarchitecture state.
- **Unified visibility.** Both panels display device activity (written by the PS to a PL register for HDMI) and a seven-segment MIPS readout ("The number").
- **Filament-style smoothing.** Host sampling runs asynchronously against the wall clock at ~1 ms intervals; both host and PL smooth lamp brightness with an exponential moving average.

## The parts

| Component | Machine-independent | NeoKS10 (KS10) | NeoKB11 (PDP-11/70) |
|---|---|---|---|
| Definition | `spec/common/gen_panel.py`, `spec/common/panel_font.txt` | `spec/pdp10/panel.toml` | `spec/pdp11/panel.toml` |
| Lamps, brightness, renderer | `emu/common/front-panel` | `emu/pdp10/ks10-panel` (generated table) | `emu/pdp11/kb11-panel` |
| Host window | `emu/common/front-panel-window` | `emu/pdp10/neoks10-panel` | `emu/pdp11/neokb11-panel` |
| PL logic | `rtl/common/panel/` (`panel_lamps.sv`, `panel_video.sv`, `panel_tmds.sv`, `panel_hdmi.sv`) | `rtl/pdp10/core/pdp10_panel.sv` | `rtl/pdp11/core/kb11_panel.sv` |
| Host sampling | `front_panel::Feed` (timing and frames) | `emu/pdp10/neoks10/src/panel.rs` | `emu/pdp11/neokb11/src/panel.rs` |

The PDP-11/70 console is the second panel layout. Unit and co-simulation tests for the machine-independent crates and RTL exercise both layouts so no KS10-specific assumption leaks into shared code. The PDP-11/70 panel also displays two rotary switches, with one lamp per position. [`architecture.md`](../pdp11/architecture.md), "Front panel", describes the PDP-11/70 lamps.

## The layout

The NeoKS10 panel follows the four-row lamp layout of the KI10 operator panel **[manual]** (KI10 Central Processor Maintenance Manual, A-MN-KI10-0-MAN1, 3.1.1 "Indicators"; [chapter 3 text and panel photograph](https://retrocmp.com/projects/blinkenbone/simulated-panels/230-virtual-pdp-10-ki10-understanding-the-console)). The lower section matches those rows, aligning bit n of the PC, instruction, and memory data in the same column.

Differences from the KI10 panel:

- Physical switches and keys are omitted.
- Processor modes show EXEC and USER instead of the KI10's four modes.
- MEMORY DATA displays the word at ADDRESS instead of an operator-selected register.
- PI REQUEST is labeled PROGRAM PI REQUEST and shows `WRPI` requests.
- The upper section shows program flags, processor flags, and device activity (on the KI10, flags sat on cabinet-top panels and the upper section held maintenance lamps).

`spec/pdp10/panel.toml` defines every NeoKS10 lamp and its meaning. On the software CPU, the instruction lamps show the instruction at the PC before execution. On the PL core, they show the instruction currently executing.

## The number

The seven-segment readout in the lower-right corner shows execution speed in MIPS (million instructions over the last second), from `0.0` to `199.9`. Rates above 199.9 saturate at `199.9`.

- The emulator fast-forwards guest idle loops and excludes skipped idle instructions from the counter. An idle system therefore reads near `0.0`.
- The readout updates once per second. During the first second, all segments stay off.
- Each digit has seven segments, and each segment acts as an individual lamp. The hundreds digit has only a `1`. Unlit segments remain visible as dark bars.
- The host executable (`neoks10` or `neokb11`) computes the MIPS rate for both software and PL CPUs from the same instruction counter used by `--stats`.

## One definition

Each machine defines its panel in `spec/<machine>/panel.toml`: lamp positions, labels, colors, and a 30 ms brightness time constant (chosen visually on 2026-12-26; no hardware manual specifies it). `spec/common/panel_font.txt` provides two bitmap fonts. Running `make gen` generates four files per machine:

| File (`pdp10` / `pdp11`) | Contents |
|---|---|
| `emu/pdp10/ks10-panel/src/table.rs`, `emu/pdp11/kb11-panel/src/table.rs` | Signal definitions, colors, and lamp geometry |
| `rtl/<machine>/gen/panel_pkg.sv` | Same tables for the PL, plus EMA filter constants |
| `rtl/<machine>/gen/panel_map.hex` | One 16-bit entry per cell of the display grid |
| `rtl/<machine>/gen/panel_tiles.hex` | Bitmap tile patterns |

Both the host window and the PL HDMI generator read the exact same `.hex` files, ensuring pixel-identical layouts.

## The drawing model

The PL cannot spare BRAM for a full framebuffer. **[estimate]** A 1280 × 720, 1-bit framebuffer alone requires 25 36-Kibit block RAMs, which are needed for the CPU caches.

Instead, the display uses a grid of 160 × 45 cells, each 8 × 16 pixels:

- **Text cell:** renders one tile in two of 8 palette colors. The generator rasterizes text, borders, and the nameplate, deduplicating identical 8 × 16 patterns into unique tiles. Text can start at any pixel offset.
- **Lamp cell pair:** two adjacent cells render one 16 × 16 lamp with variable brightness.
- **Segment cell:** renders one tile's foreground pixels at one lamp's brightness over a black background. Each cell belongs to one segment only. A digit spans 5 × 4 cells, with 2 to 6 cells per segment.

The PL stores the cell map (7,200 16-bit words) and tile ROM (up to 512 tiles of 16 bytes each) in block RAM. Segment cells allocate 6 bits for the tile index, so segment tiles are placed first.

The host renderer implements the exact same cell model. Any layout that renders in the host window is guaranteed to fit the PL renderer.

## Brightness

A lamp toggling faster than human flicker fusion must appear smoothly dimmed rather than flickering randomly. Both host and PL panels compute each lamp's duty cycle smoothed with filament-like thermal lag, and apply the sRGB transfer function so screen luminance tracks duty cycle linearly.

### On the host

- The machine thread samples processor state between instructions at random intervals between 0.7 ms and 1.3 ms. Under `--pace normal`, the guest 1 ms clock follows the host wall clock ([`emulator.md`](../pdp10/emulator.md), "Time"), so fixed-period sampling would alias onto the clock interrupt handler.
- Under `--pace normal`, each instruction batch ends at the next sample deadline, adding no overhead inside the instruction execution loop.
- Each sample reads processor state without side effects. On NeoKS10, it resolves the effective address and memory data from the current instruction, ACs, and page tables without modifying them.
- Each lamp holds its sampled state until the next sample. While the emulator sleeps in a guest idle loop, the lamps display that idle loop.
- Device activity lamps stay lit for 40 ms after the last device event. **[estimate]** Shorter pulses are hard to see.
- At 60 Hz, the emulator streams each lamp's duty cycle over the control socket, and the window process applies the exponential moving average.

### In the PL

`rtl/common/panel/panel_lamps.sv` filters lamp brightness directly on the core clock:

- Each sweep visits every lamp once. The sweep period in clock cycles is a prime number (367 for KS10, 181 for PDP-11/70) to prevent aliasing with short guest loops.
- On each sample, the brightness steps toward 0 or full scale by a fixed fraction: 1/8192 for KS10 and 1/16384 for PDP-11/70. This implements an exponential moving average with time constants of 30.06 ms and 29.66 ms, computed by the generator from the target 30 ms in `panel.toml`.
- On the first vertical blanking line of each frame, the logic snapshots all lamp brightness values in one sweep so every lamp in a frame reflects the same instant.

The PL samples each lamp roughly 4,500 times per frame on KS10 (9,200 times on PDP-11/70), compared with about 17 times per frame on the host. Low-duty-cycle lamps therefore have visibly less noise on HDMI than in the host window.

NeoKS10 PL lamp sources:

| Signals | Source |
|---|---|
| PC, flags, PI system, APR flags, AC block, paging | Core registers |
| Instruction, address | Stage X of the core (indirect words show their own address) |
| Memory data | Last word read or written by an instruction at its address |
| Run, stop, devices | `PANEL` register, written by `neoks10` |
| MIPS readout | `PANEL_MIPS` register, written by `neoks10` |

With `--cpu pl`, `neoks10` disables host sampling. It updates `PANEL` and `PANEL_MIPS` when their values change, and streams the PL's filtered brightness values from `PANEL_LAMPS` to control-socket clients. When `neoks10` exits, it clears both registers.

NeoKB11 PL lamp sources (see [`architecture.md`](../pdp11/architecture.md), "Front panel", for lamp definitions):

| Lamps | Source |
|---|---|
| ADDRESS, DATA, space DATA, MASTER | Last load, store, or instruction fetch in the core |
| Mode, ADDRESSING | Core registers |
| ADDRESS SELECT, DATA SELECT, display register | `PANEL` register, written by `neokb11` |
| PROCESSOR STATUS, PREV MODE, SPLIT I-D, BUS REQUEST | Core registers plus interrupt request level from the PS |
| FP11 | Active instruction in the FPU |
| Console and processor status lamps while halted or in `WAIT` | `PANEL_HOLD` registers, written by `neokb11` using the same sampler as software mode |
| WAIT | `PANEL_HOLD` (the PS handles `WAIT`) |
| Devices, MIPS readout | `PANEL_DEVICES` and `PANEL_MIPS` registers, written by `neokb11` |
| INSTRUCTION WINDOW, RETIRED, UNITS, MISS | Core microarchitecture counters (off while halted or in `WAIT`) |

- Because the PDP-11/70 core executes loads and stores out of order, the bus lamps reflect execution order and include speculative accesses later flushed after a misprediction. ADDRESS and DATA may come from different accesses.
- If a load, store, and fetch occur in the same cycle, the lamps show the first in that priority order.
- Because the PS handles `WAIT`, the core does not see it; starting the core again releases the lamp hold.
- When `neokb11` is not running, all lamps are off.

## Rules of the host panel

- The panel has no effect on guest execution. Replay produces identical state hashes with or without a connected panel.
- Because sampling depends on the wall clock, samples are never recorded and no test compares them.
- When no panel client is connected, the emulator performs no sampling.

## The host program

`neoks10-panel` and `neokb11-panel` display the panel in a native window. Each connects as a client to the emulator's control socket ([`emulator.md`](../pdp10/emulator.md), "The control socket"), keeping graphics dependencies out of `neoks10` and `neokb11`.

```sh
neoks10-panel [--control PATH | --command TEXT] [--scale N] [--tau MS]
              [--picture FILE [--after MS]]
```

(`neokb11-panel` accepts the same options.)

- Each framebuffer pixel scales to an integer N × N block on screen. Initially N rounds from the desktop scale factor (or uses `--scale`), capped to fit the screen when `--scale` is omitted. `+` and `-` adjust the scale interactively.
- When the window is resized, N adjusts to the largest integer that fits, filling the margins with the bezel color.
- `F11` toggles full-screen mode.
- On Wayland, frame pacing follows the compositor; on X11, a timer drives it. If no lamp changes, the window skips redrawing.
- `--tau` overrides the brightness time constant.
- `--picture` captures a single frame to a PPM file without opening a window.
- `--command` reads frames from a shell command instead of a local socket, expecting the output format of `ctl panel`. This lets a host display a panel running on the board:
  `neoks10-panel --command 'ssh BOARD neoks10 ctl --control PATH panel'`.
- `make cross` skips the window binaries because the board has no display server.

### The frames

After a client sends `panel`, the server replies with the signal names and widths. The client checks them against its compiled table. Each subsequent line is one frame: two hex digits per lamp, from `00` (off) to `ff` (full brightness). The connection accepts no further commands. Slow clients drop frames rather than stalling the machine.

## The picture on HDMI

HDMI output uses 1280 × 720 at 60 Hz progressive (CEA-861 VIC 4) with a 74.25 MHz pixel clock. An MMCM derives it from the 100 MHz core clock (`100 MHz × 37.125 / 5 / 10`), along with a 371.25 MHz DDR serial clock (one TMDS bit per clock edge).

The output follows DVI 1.0: no audio, no data islands during blanking, and no color-space metadata. The monitor chooses whether to interpret RGB values as full range (0–255) or limited range (16–235); limited range makes the panel background darker.

Video output runs continuously once the bitstream is loaded, even without `neoks10`, `neokb11`, or a connected monitor. The PL ignores EDID and hot-plug detect.

The NeoKS10 panel uses about 740 LUTs, 610 registers, and 8 36-Kibit block RAMs.

`make cosim-panel` simulates the panel RTL standalone without the CPU core or FPGA primitives (`tb/common/panel/`). The testbench decodes the TMDS stream, verifies timing and control characters, and checks every pixel against `emu/common/front-panel` for both the KS10 and PDP-11/70 layouts. `make cosim-pl` checks the live register signals on short programs.
