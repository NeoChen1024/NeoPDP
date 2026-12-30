# The front panel

The system gets a front panel with lamps, in two forms:

- on the screen of a host computer, with a running `neoks10`;
- on HDMI, made by the PL ([`architecture.md`](../pdp10/architecture.md), row
  "Front panel").

| Part | State |
|---|---|
| The table of the lamps and its generator (`spec/pdp10/panel.toml`, `spec/common/gen_panel.py`) | Built |
| The samples in `neoks10` (`emu/pdp10/neoks10/src/panel.rs`) | Built |
| The picture (`emu/common/front-panel`) | Built |
| The host program (`emu/common/front-panel-window`, `emu/pdp10/neoks10-panel`) | Built |
| The lamps in the PL (`rtl/pdp10/core/pdp10_panel.sv`, `rtl/common/panel/panel_lamps.sv`) | Built |
| The picture on HDMI (`rtl/common/panel/panel_video.sv`, `panel_tmds.sv`, `panel_hdmi.sv`) | Built |

## Decisions

2026-11-29:

1. The host panel comes first. A layout is tried on the host before it
   goes to HDMI.
2. The host panel takes samples of the machine state by the wall clock,
   about one for each millisecond. The brightness of each lamp is an
   exponential moving average.

2026-12-26:

3. The host panel is a native window, with the crates `winit` and
   `softbuffer`. It shows 60 pictures in each second, as HDMI does. A page
   in a web browser is not used.
4. The picture has 1280 × 720 pixels, on the host and on HDMI.
5. The panel has the style of the KI10 operator panel ("The layout"). The
   KS10 gives no model for it: its panel has three lamps **[its]**
   (`doc/kshack/ref.1`, command `LT`).
6. HDMI also shows the activity of the devices. The PS writes it to a
   register of the PL, because the devices are on the PS.

2026-12-27:

7. The parts that know no machine are apart from those of the KS10, so that a
   panel of a different machine can use them ("The parts").
8. The panel has no controls, on HDMI and in the window. A panel can show the
   position of a switch with lamps. Only a command of the operator console
   changes the position.

2026-12-30:

9. Each panel has a number with the million instructions in the last second
   ("The number").
10. The panel of the PDP-11/70 also shows what its console does not: the rest of
    the processor status, the devices, and the work of the core in the PL. These
    lamps are over and below the console, which keeps its own lamps.

Rules that exist:

- The front panel is a display only. It must not change the state of the
  processor (AGENTS.md, "Rules for the logic").
- On HDMI, the PL makes the video signal.

## The parts

| Part | Knows no machine | For the KS10 | For the PDP-11/70 |
|---|---|---|---|
| Definition | `spec/common/gen_panel.py`, `spec/common/panel_font.txt` | `spec/pdp10/panel.toml` | `spec/pdp11/panel.toml` |
| Lamps, brightness, picture | `emu/common/front-panel` | `emu/pdp10/ks10-panel`: the generated table | `kb11-panel` |
| Window | `emu/common/front-panel-window` | `emu/pdp10/neoks10-panel`: the name and the table | `neokb11-panel` |
| PL | `rtl/common/panel/` | `rtl/pdp10/core/pdp10_panel.sv`: the signals of the lamps | `rtl/pdp11/core/kb11_panel.sv` |
| Samples of the machine | `front_panel::Feed`: their times, and the frames | `emu/pdp10/neoks10/src/panel.rs` | `neokb11/src/panel.rs` |

The console panel of the PDP-11/70 is the second layout. The tests of the parts in
the second column use both, so an assumption about one machine in them shows. This
panel also has two rotary switches, with one lamp for each position.
[`pdp11.md`](../pdp11/architecture.md), "Front panel", describes its lamps.

## The layout

The operator panel of the KI10 has four rows of lamps **[manual]** (KI10
Central Processor Maintenance Manual, A-MN-KI10-0-MAN1, 3.1.1
"Indicators"; [the text of chapter 3 and a photograph of the
panel](https://retrocmp.com/projects/blinkenbone/simulated-panels/230-virtual-pdp-10-ki10-understanding-the-console)).
The lower part of this panel has the same rows. Bit n of the PC, of the
instruction and of the memory data is in the same column.

The differences from the KI10:

- The switches and the keys are not there.
- The processor modes are EXEC and USER. The KI10 has four modes.
- MEMORY DATA is the word at ADDRESS. The KI10 shows there what the
  operator or the program selects.
- PI REQUEST of the KI10 is PROGRAM PI REQUEST: the requests of `WRPI`.
- The upper part has the program flags, the flags of the processor and
  the devices. On the KI10, the flags are on the panels at the tops of
  the cabinets, and the upper part has the maintenance panel.

`spec/pdp10/panel.toml` has each lamp, with what it shows. The lamps of the
instruction show the instruction at the PC, before the processor does it.
In the PL, they show the instruction in progress.

## The number

The number at the right lower corner shows the million instructions in the last second, from 0.0 to 199.9. If a
machine does more, it shows 199.9.

- The emulator does an idle loop of the guest at once, and the number does not count these instructions. So a system
  that has no work shows almost 0.
- The number changes once in a second. In the first second, all its segments are off.
- Each digit has seven segments, and each segment is a lamp. The hundreds have only a 1. A segment that is off stays
  visible as a dark one.
- The program computes the number on the host and also for the PL, from the count of the instructions that it has for
  `--stats`.

## One definition

`spec/pdp10/panel.toml` has the lamps, their places and labels, the colours and
the time constant of the brightness, 30 ms. The time constant is a design
decision of 2026-12-26, by eye: no source gives it. `spec/common/panel_font.txt` has two small
fonts. `make gen` writes from them:

| File | Contents |
|---|---|
| `emu/pdp10/ks10-panel/src/table.rs` | The signals, the colours, the shape of a lamp |
| `rtl/pdp10/gen/panel_pkg.sv` | The same for the PL, with the numbers of its filter |
| `rtl/pdp10/gen/panel_map.hex` | One word for each cell of the picture |
| `rtl/pdp10/gen/panel_tiles.hex` | The patterns of the cells |

The host program and the PL use the same two hexadecimal files. Thus the
layout on the host is the layout on HDMI.

## The drawing model

The PL cannot hold a full picture. **[estimate]** 1280 × 720 pixels at
1 bit for each pixel are 25 block RAMs of 36 Kibit, and the block RAMs
are for the memory cache.

So the picture is a grid of 160 × 45 cells of 8 × 16 pixels:

- A text cell shows one tile in two of the 8 colours. The generator draws
  the text, the frames and the name plate, and makes one tile of each
  different pattern. Text can thus start at any pixel.
- Two lamp cells show one lamp: a fixed shape of 16 × 16 pixels, with a
  brightness.
- A segment cell shows the pixels of one tile with the brightness of one lamp. The other pixels are black.
  So a cell has a part of one segment only. A digit has 5 × 4 cells, and a segment has 2 to 6 of them.

The PL has the map (7200 words of 16 bits) and the tiles (at most 512, of 16
bytes) in block RAM. The word of a segment cell has 6 bits for its tile, so the tiles of the segments are the first
ones.

The host program draws with this model only. A layout that the host can
draw is then a layout that the PL can draw.

## Brightness

A lamp that changes faster than the eye can see must look dim, not
random. Both forms of the panel show, for each lamp, the share of time
that its signal is 1, with the lag of a lamp filament. The colour of the
lamp follows the transfer function of sRGB, so that the light on the
screen follows the share of time.

### On the host

- The machine thread takes a sample between two instructions. The time
  between two samples is a random one from 0.7 ms to 1.3 ms. With `--pace
  normal`, the 1 ms clock of the guest comes from the wall clock
  ([`emulator.md`](../pdp10/emulator.md), "Time"). A sample at the same phase each
  time would always show the clock interrupt routine.
- With `--pace normal`, a batch of instructions ends at the time of the
  next sample. The path of a normal instruction gets no new work.
- A sample reads the state of the processor. It computes the address and
  the memory data from the instruction, the ACs and the page tables,
  without a change to them.
- Each lamp keeps the state of the last sample until the next one. While
  the emulator sleeps in the idle loop of ITS, the lamps show the idle
  loop.
- A lamp of a device is on for 40 ms after the last work of the device.
  **[estimate]** A shorter time does not show.
- 60 times in each second, `neoks10` sends the share of time of each lamp.
  The host program computes the exponential moving average.

### In the PL

`rtl/common/panel/panel_lamps.sv` computes the brightness from the clock of the
core:

- In each sweep, the logic looks at each lamp once. The clocks of a sweep are a
  prime number, so a loop of a program does not run in step with it. This is 367 for the
  KS10 and 181 for the PDP-11/70.
- At each look, the brightness moves by a fixed share of its distance to 0 or to
  the full brightness: 1/8192 for the KS10, 1/16384 for the PDP-11/70. This is an
  exponential moving average with a time constant of 30.06 ms and 29.66 ms. The generator
  computes both numbers from the time constant of the table.
- At the first blank line of the picture, the logic copies the brightness of
  all lamps in one sweep. All lamps of a picture are thus of one time.

The PL looks at each lamp about 4500 times (KS10) or 9200 times (PDP-11/70) for each picture, and
the host about 17 times. A lamp that is on for a small share of the time has more
noise on the host.

The lamps of the KS10 get their signals from these places:

| Signals | Source |
|---|---|
| PC, flags, PI system, APR flags, AC block, paging | The registers of the core |
| Instruction, address | The instruction in the stage X of the core. An indirect word shows its own address |
| Memory data | The last word that an instruction read or wrote at its address |
| Run, stop, devices | The register `PANEL`, which `neoks10` writes |
| The number | The register `PANEL_MIPS`, which `neoks10` writes |

With `--cpu pl`, `neoks10` takes no samples. It writes these registers when one of
their lamps changes, and the clients of the control socket get the
brightness that the PL computed (`PANEL_LAMPS`). `neoks10` turns off the
lamps of both registers at its end.

The lamps of the PDP-11/70 are those of [`architecture.md`](../pdp11/architecture.md), "Front panel".
In the PL, they have these sources:

| Lamps | Source |
|---|---|
| ADDRESS, DATA, DATA of the space, MASTER | The last load, store or fetch of the core |
| Mode, ADDRESSING | The registers of the core |
| ADDRESS SELECT, DATA SELECT, the display register | The register `PANEL`, which `neokb11` writes |
| PROCESSOR STATUS, PREV MODE, SPLIT I-D, BUS REQUEST | The registers of the core, and the level that the PS gives |
| FP11 | The floating point has an instruction |
| The lamps of the console and of the processor status, while the processor is halted or waits | The registers `PANEL_HOLD`, which `neokb11` writes from the same sample as without the PL |
| WAIT | The same registers: the PS does the wait |
| The devices, the number | The registers `PANEL_DEVICES` and `PANEL_MIPS`, which `neokb11` writes |
| INSTRUCTION WINDOW, RETIRED, UNITS, MISS | The core. They are off while the processor is halted or waits |

- The core does its loads and stores out of order. So the lamps show the order of the core, and also work
  that goes away after a wrong guess. The address and the data can be of two references.
- If a load, a store and a fetch come in one clock, the lamps show the first of these three.
- The PS does the wait of a `WAIT` instruction, so the core does not see it. The next start of the core
  ends the hold of the lamps.
- Without `neokb11`, all lamps are off.

## Rules of the host panel

- The panel has no effect on the guest. A replay gives the same state
  hashes with the panel and without it.
- The samples depend on the wall clock. They are not part of a record, and
  no test compares them.
- Without a panel, the emulator takes no samples.

## The host program

`neoks10-panel` shows the panel in a window. It is a client of the control socket of a running `neoks10`
([`emulator.md`](../pdp10/emulator.md), "The control socket"). `neoks10` itself has
no graphics library.

```sh
neoks10-panel [--control PATH | --command TEXT] [--scale N] [--tau MS]
              [--picture FILE [--after MS]]
```

- The window shows each pixel of the picture as N × N pixels of the screen.
  N is a whole number. At the start, it is the scale of the desktop, rounded,
  or the number of `--scale`. `+` and `-` change it. Without `--scale`, the
  window is not larger than the screen.
- If the size of the window changes, N is the largest number that fits. The
  rest of the window has the colour of the frame.
- F11 changes to the full screen and back.
- On Wayland, the compositor gives the time of each picture. On X11, a
  timer gives it. If no lamp changes, the program draws nothing.
- `--tau` tries another time constant.
- `--picture` writes one picture as a PPM file and opens no window.
- `--command` takes the frames from a shell command in place of the
  socket. The command prints what `neoks10 ctl panel` prints. Thus the
  host shows the panel of a `neoks10` on the board:
  `neoks10-panel --command 'ssh BOARD neoks10 ctl --control PATH panel'`.
- `make cross` does not build this program: the board has no window
  system.

### The frames

After the command `panel`, the reply gives the names and the sizes of the
signals. The program compares them with its own table. Then each line of
the connection is one frame: two hexadecimal digits for each lamp, from
00 (never on) to ff (always on). The connection takes no more commands. A
connection that is too slow loses frames; the machine does not wait for
it.

## The picture on HDMI

The video mode is 1280 × 720 at 60 Hz, progressive (CEA-861, video code 4),
with a pixel clock of 74.25 MHz. An MMCM makes it from the 100 MHz of the
core: 100 MHz × 37.125 / 5 / 10. The serial clock has 371.25 MHz, with a bit
at each edge.

The signal is that of DVI 1.0: it has no sound, no data between the lines
and no information about the colours. A screen decides itself if the colours
use the full range (0 to 255) or the limited range (16 to 235). With the
limited range, the black of the panel is darker.

The picture is always on the output, also without `neoks10` and without a
screen. The logic does not read the EDID or the hot plug signal of the
screen.

The panel of the KS10 uses about 740 LUTs, 610 registers and 8 block RAMs of 36 Kibit.

`make cosim-panel` runs the logic without the core and without the cells of
the FPGA (`tb/common/panel/`). The testbench decodes the TMDS characters, checks
them and the video mode, and the test compares each pixel with the picture
of `emu/common/front-panel`, for both layouts. `make cosim-pl` checks the signals with short programs.
