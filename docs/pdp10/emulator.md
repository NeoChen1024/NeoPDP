# Emulator design

`neoks10` is the NeoKS10 emulator and host runtime. It boots ITS on `ks10-core-soft`, `ks10-core-uop`, and the pipelined PL core (`--cpu pl`), rebuilds ITS from source on both software and board hardware, and provides DZ11 Telnet lines, Chaosnet (CH11 over CHUDP), and user-mode NAT TCP/IP (SSIMP). See [`machine.md`](machine.md) for the emulated machine (`ks10-machine`), [`engine.md`](../common/engine.md) for the shared `engine` crate, and [`verification.md`](verification.md) for tests and diagnostics.

## Design

### Program structure

Workspace crates used by NeoKS10 (shared with NeoKB11 under `emu/pdp11/`):

| Crate | Path | Contents |
|---|---|---|
| `engine` | `emu/common/engine` | Machine-independent main loop, operator console, control socket, scripts, recording/replay, Telnet, and NAT ([`engine.md`](../common/engine.md)) |
| `unibus-devices` | `emu/common/unibus-devices` | Shared DZ11, RH11/RP06, and tape-image handling |
| `plio` | `emu/common/plio` | Linux PL MMIO register window, reserved DDR region, Verilator backend, and the driver parts that all PL cores share (`plio::core`) |
| `front-panel`, `front-panel-window` | `emu/common/front-panel*` | Machine-independent front-panel renderer and native window ([`front-panel.md`](../common/front-panel.md)) |
| `pdp10` | `emu/pdp10/pdp10` | `Word` (36-bit), octal formatting, generated instruction decode (`spec/pdp10/instructions.toml`), and `impldef` masks |
| `ks10-machine` | `emu/pdp10/ks10-machine` | Memory with KS10 ECC, debug stops, checkpoint schema, UBA/devices, 8080 console words, boot commands, SAV loader ([`machine.md`](machine.md)) |
| `ks10-core-soft` | `emu/pdp10/ks10-core-soft` | Full ITS interpreter (`Machine`) and reference for the pipelined PL core |
| `ks10-core-uop` | `emu/pdp10/ks10-core-uop` | Schematic-level microcode model ([`microcode-model.md`](microcode-model.md)) |
| `ks10-csl` | `emu/pdp10/ks10-csl` | Test-only 8080 CSL board model running DEC firmware on `ks10-core-uop` ([`csl-model.md`](csl-model.md)) |
| `ks10-core-pl` | `emu/pdp10/ks10-core-pl` | PS driver for the pipelined PL core ([`core.md`](core.md), "PS integration") |
| `ks10-cosim`, `ks10-perf` | `emu/pdp10/ks10-{cosim,perf}` | Verilator lockstep co-simulation and analytical performance model ([`perf-model.md`](perf-model.md)) |
| `ks10-panel`, `neoks10-panel` | `emu/pdp10/*panel` | KS10 lamp table and host front-panel window binary |
| `neoks10` | `emu/pdp10/neoks10` | Main executable: CLI, TOML config, processor selection, checkpoints, Chaosnet, IMP, image creation |

Key architectural properties (see [`AGENTS.md`](../../AGENTS.md), "Rules for the emulator"):

- **No guest-triggered panics:** guest errors become guest traps, device error bits, or console messages; no `unwrap` on guest data.
- **Deterministic host layer:** all host inputs (console, DZ11, network, wall clock) carry an instruction-count timestamp; `--record` logs them and `--replay` injects them at the exact same counts.
- **Single-owner `Machine`:** devices receive transient context (memory, interrupts, time) per call without `Rc<RefCell<_>>`.
- **Single `unsafe` boundary:** `plio::mmio` (`mmap` and PL registers) is the only `unsafe` module.
- **Generated specs:** decoders, device registers, register maps, `impldef` masks, checkpoint state, and ECC tables come from `spec/`.
- **Direct DMA and Step 0 formats:** contiguous disk transfers use `pread`/`pwrite` directly on 8-byte/word disk images and SIMH core-dump tapes ([`machine.md`](machine.md), "Image formats").

External dependencies:

| Crate | Used by | Decision |
|---|---|---|
| `toml`, `serde` | `engine`, `neoks10`, `ks10-machine` (config and checkpoints) | 2 |
| `libc` | `plio` (`mmap`, `munmap`, `pread`, `flock`) | 5 |
| `reedline`, `crossterm` | `engine` (line editor and raw terminal mode) | 6 |
| `serde_json` | `engine`, `neoks10`, `ks10-machine`, tests (control socket, records, checkpoints) | 10 |
| `sha2` | `engine`, `neoks10`, tests (image integrity for replay and checkpoints) | 12 |
| `smoltcp` | `engine` (user-mode TCP/IP NAT stack) | 31 |
| `winit`, `softbuffer` | `front-panel-window` (native host panel window) | [`front-panel.md`](../common/front-panel.md) |
| `x80-core` | `ks10-csl` (8080 CPU core, test-only) | [`csl-model.md`](csl-model.md), decision 2 |

Memory uses one interface over two backends: cached host RAM (`Vec<u64>`) for software CPUs (uncached DDR reads on the board cost ~133 ns/word, [`mem-path-experiment.md`](mem-path-experiment.md), B8) and the reserved uncached DDR region for `--cpu pl`.

Processor backends (`run --cpu`, `[machine] cpu`):

- `soft` (default): `ks10-core-soft` interpreter.
- `uop`: `ks10-core-uop` microcode model with the same devices. Operator commands map to 8080 commands (`cpu halt` = `HA`, `cpu continue` = `CO`, `cpu step` in halt loop = `SI`, `cpu start` = `HA` + `ST` **[its]**, `cmds.m80`). Power-up runs `MRINT`, leaving microcode in the halt loop with 1 ms clock, cache, and traps enabled. `mem examine`/`deposit` accept physical addresses only.
- `pl`: pipelined PL core (`ks10-core-pl`, [`core.md`](core.md)); `--pl-model PROGRAM` substitutes the Verilator simulation for board hardware. Matches `soft` at every instruction count.

Recordings begin with the `cpu` backend. Runs on `pl` and `soft` record identical instruction-count timelines and replay interchangeably between `--cpu pl` and `--cpu soft`.

### Time

[`time.md`](time.md) defines the nanosecond and 4.1 MHz MSEC counter time base used by `ks10-core-uop`, `ks10-machine`, `neoks10`, and `ks10-csl`. `ks10-core-soft` and the pipelined PL core use instruction-count timing (decision 29).

- **Device time:** `ks10-core-soft` and `pl` advance device time at 1,000 ns per instruction; `ks10-core-uop` advances `time_ns` by `ucycle_ns` per microcycle.
- **Instruction counts:** record timestamps and script waits always count instructions. `ks10-core-soft` and `pl` increment on each `Machine::step` (instruction + `XCT` chain, trap, interrupt, or fetch page fault); `ks10-core-uop` increments on each `SPEC/NICOND` microword. Idle-loop fast-forwards count one instruction per skipped pass in all backends.
- **Per-backend rate settings** (recorded in `--record` so replay reproduces them; passing the wrong backend's flag is an error):
  - `soft` and `pl`: `--mips N` (`0.001`–`1000`, up to 3 decimals) or `[machine] instructions_per_ms` (default 1 MIPS = 1,000 insn/ms on `soft`, 25 MIPS = 25,000 insn/ms on `pl`; [`core.md`](core.md)). Guest software times itself against this clock; running the ITS build at 1 MIPS trips MUDDLE's 8-minute CPU limit **[measured]** (2026-11-28). Internally stored as instructions per millisecond (decision 27).
  - `uop`: `--ucycle-ns T` or `[machine] ucycle_ns` (integer or `N/D` fraction, default `40` ns).
- **Pacing (`--pace`):**

| `--pace` | Wall-clock wait | Guest clock | Host CPU | Deterministic |
|---|---|---|---|---|
| `normal` (default with terminal, socket, or `[dz11]`) | Sleeps between ticks while ITS idles | Host wall clock (1 ms ticks catch up one interval at a time after host pauses) | <1% when idle | No (refuses `--record`/`--replay`) |
| `fast` (default with `--script`/`--replay`) | None | Runs ahead of wall clock | 100% of one core | Yes |
| `realtime` | Throttles virtual time to wall clock | Wall speed (capped by `--mips` or `ucycle_ns`) | Low | Yes |

Under `--pace normal`, `neoks10` follows SIMH's approach **[emulator]** (`kx10_cpu.c`: `sim_activate_after`, `sim_rtcn_calb`): full host speed during work, host sleep during idle, wall-clock 1 ms ticks. After a 10 s `SIGSTOP`, the guest clock caught up to wall time within 1 s **[measured]** (2026-11-27).

#### The idle loop

When idle, ITS executes `NULJOB`: `AOJA 0,17` loaded in AC 17 in user mode (`DB` leaves `KLH10P` unset, so there is no KLH10 HOST device) **[its]** (`its.1652`, `NULJOB`; `config.202`). `Machine::step_idle` detects this loop (decision 13) and fast-forwards iterations directly up to the next timer, 8080, or device event, adding the exact pass count to AC 0 and the instruction counter (stopping before any pass that would set overflow/carry flags, and never fast-forwarding after a step that emitted CTY output). `Machine::step` never skips passes; `--no-idle` / `[machine] idle = false` disables fast-forwarding for verification (identical state, disks, and recordings verified in `emu/pdp10/ks10-core-soft/tests/idle.rs`, cutting boot script wall time from 6.13 s to 1.01 s **[measured]** 2026-11-27). `ks10-core-uop` additionally fast-forwards any state-preserving short wait loop such as TOPS-10 operator waits ([`microcode-model.md`](microcode-model.md), "Loops at once").

Note that during ITS boot, `NETIME` waits for network time replies if no time server responds, causing ~2 minutes of wall-clock idle time under `--pace normal` or `realtime`.

#### Device work between events

`Machine::step` skips polling devices, timers, and the 8080 until `next_event` (caching pending interrupt levels), waking early via `Machine::wake` on any I/O instruction, interrupt acknowledge, 8080 doorbell, boot/reset, or operator/host input. While CTY input is queued, the 8080 checks word 32 on a fixed schedule (`INPUT_LOOK`) so PL memory writes are seen promptly. `emu/pdp10/ks10-core-soft/tests/next_event.rs` verifies identical state every 1M instructions across ITS boot and MIDAS assembly against per-step polling (`devices_each_step`); debug builds assert no missed events on every step.

### Command line

```
neoks10 run [CONFIG] [--control PATH | --no-control] [--record FILE]
            [--replay FILE] [--script FILE]
            [--pace normal|fast|realtime]
            [--no-idle] [--cpu soft|uop|pl] [--mips N] [--ucycle-ns T]
            [--stats] [--checkpoint FILE] [--microcode FILE]
            [--pl-model PROGRAM]
neoks10 console [--control PATH]
neoks10 ctl [--control PATH] [--json] COMMAND...
neoks10 help [--markdown]
neoks10 image create rp06|tape FILE
```

Planned (not yet built): `run --trace FILE`, `image info FILE`, `image convert --from klh10 IN OUT`, `tape list FILE`, and `trace diff A B`. [`console.md`](console.md) lists all operator commands.

- `run` starts the machine with the terminal attached to CTY and the operator console. On the board, `--cpu pl` acquires an exclusive `flock` on `/dev/mem` so only one instance drives the PL.
- `console` attaches an interactive operator prompt over the control socket; `ctl` executes one command (adding `--json` for machine-readable replies).
- `--mips`, `--ucycle-ns`, and `--microcode` override `[machine]` config keys (forbidden under `--replay`, which reads them from the recording). Only `--cpu soft` and `--cpu pl` may override the recorded processor during `--replay`.
- `--stats` prints non-idle instructions, machine-thread time, and MIPS to stderr at exit (counting skipped idle passes separately).
- `help --markdown` generates [`console.md`](console.md) via `make gen`.
- `image create` creates a sparse zeroed RP06 image (`ks10_machine::rh11::IMAGE_BYTES`) or empty tape image without overwriting existing files (`disk attach --create` and `tape mount --create` do the same and record the create flag so replays work in a clean directory).
- `run` exits on `quit` (or when the CPU halts if `--no-control` is set with no stdin terminal).

### Operator console

**Non-blocking operation.** Commands run while the guest continues executing unless `cpu halt` is issued (decision 7), so tape swaps do not interrupt active users. Commands requiring a halted CPU (`mem deposit`, `cpu step`, CPU registers) prompt for `halt`.

**Terminal modes.** CTY mode places the terminal in raw mode via `crossterm` (forwarding every byte to/from the guest CTY). Pressing `Ctrl-]` (`035`) or `Ctrl-\` (`034`, decision 3) opens the `reedline` command prompt while buffering CTY output; an empty line or `cty` returns to CTY mode.

**Syntax (`noun [unit] verb [args]`).** No SIMH abbreviations; typed tab completion replaces them (decision 8). Guest addresses and words are octal ([`AGENTS.md`](../../AGENTS.md), "Conventions"):

```
tape 0 mount minsys.tape --ro      tape 0 rewind      tape 0 unmount
disk 0 attach rp0.dsk              boot disk 0        boot tape 2
dz line 7 listen 127.0.0.1:10011   mem examine 1000..1017
mem examine exec:774000            mem deposit 1000 254000,,1000
cpu show      cpu halt      cpu continue      cpu step 10
show devices  record mark TEXT     quit
```

One Rust command table (`emu/pdp10/neoks10/src/cmd.rs`) drives parsing, typed tab completion (units, filtered `.dsk`/`.tape` paths, enums, `exec:`/`user:`/`phys:` spaces), history hints, typo suggestions, `help`, and [`console.md`](console.md).

#### The control socket

`run` opens a Unix domain socket (`0600`, default `neoks10.sock` beside the config file, overridden by `--control PATH`; uses a relative path if shorter than the ~107-byte `sun_path` limit). No TCP control port exists. Clients send one command per line and receive one JSON line (`{"ok":true,"result":...,"text":"..."}` or `{"ok":false,"error":"..."}`). Multiple clients can connect concurrently, each tracking its own CTY read offset for `expect`.

Socket-oriented commands:

| Command | Function |
|---|---|
| `cty send TEXT`, `send TEXT` | Send text to CTY (`\r`, `\e`, `\xHH` escapes); queues behind pending `--when-quiet`/`--quiet` sends so ordering is preserved **[measured]** (2026-11-28) |
| `cty send TEXT --when-quiet` | Send once guest consumed prior input and CTY output is quiet |
| `cty send TEXT --quiet N` | Send once CTY output has been quiet for `N` instructions |
| `cty read [--from N]` | Read CTY output from byte offset `N` and return next offset |
| `expect TEXT [--steps N]` | Wait for `TEXT` in CTY output within `N` instructions |
| `panel` | Stream front-panel lamp frames ([`front-panel.md`](../common/front-panel.md), "The frames") |

#### Threads and determinism

One machine thread owns `Machine` and processes commands from terminal and socket threads over `std::sync::mpsc` between instructions. Guest-mutating inputs receive an instruction timestamp and are written as one JSON line per event under `--record`, using paths relative to the record file and SHA-256 hashes of every attached image (replays fail with exit code 1 on any hash mismatch, and must run on fresh image copies). Computing SHA-256 of a 317 MB disk image adds ~0.25 s on x86-64 **[measured]** (2026-11-27).

### The control RAM

With `--cpu uop`, CRAM starts preloaded with the ITS microcode ([`microcode-model.md`](microcode-model.md)):

- `boot disk` / `boot tape` load microcode from disk or tape (`8080` `BT`/`MT`), while `--keep-microcode` preserves CRAM (`LB`/`MB`); `boot disk --diag` loads the diagnostic pre-boot (`BT 1`).
- `microcode load FILE` and `run --microcode FILE` load MICRO listings (`U` lines), `KS10.ULD`, or 14,000-word (octal) RAM files (8-byte, 5-byte 7-bit `t10backup`, or 5-byte core-dump format), verifying parity bits on RAM files.
- `microcode verify FILE` compares CRAM against a file; `microcode show` reports source and SHA-256.

Microcode loads are recorded for replay. Non-ITS microcode disables `checkpoint save` and ITS `NULJOB` detection (generic wait-loop skipping still works). `soft` and `pl` have no CRAM, skip boot microcode files, and reject `microcode load`.

### Debug stops

Three operator stop conditions live in `ks10_machine::debug` (decision 25). When any breakpoint or watchpoint is active on `--cpu pl`, `ks10-core-pl` delegates execution to `ks10-core-soft` ([`core.md`](core.md), "PS integration"; [`memory-word.md`](memory-word.md), "Watch registers"), while `cpu stop-at` uses hardware `LIMIT`.

| Command | Trigger |
|---|---|
| `break set exec:ADDR`, `break set user:ADDR` | Before instruction at virtual PC `ADDR` in that mode |
| `break set ADDR` (`phys:`) | Before instruction fetched from physical `ADDR` |
| `watch set ADDR [--read] [--write]` | After guest data read/write (or value-changing DMA write) to physical `ADDR` |
| `cpu stop-at N` | One-shot stop before instruction count `N` |

`break clear`, `watch clear`, and `cpu show` manage conditions.

- **Invisible to guest and recordings:** stops never alter guest state or instruction counts, are not recorded, and work during `--replay` (enabling live debugging via `neoks10 console` on a second terminal).
- **One-shot pass-through:** continuing from a breakpoint executes that instruction before arming again.
- **Watch scope:** matches guest data accesses and value-changing device writes; ignores instruction fetches, ACs (`0`–`17`), page-table walks, interrupt vectors, and process-table reads (`VMA PHYSICAL`).
- **Backend detail:** on `uop`, physical breakpoints stop at the fetch memory cycle (mid-instruction, so `checkpoint save` is disallowed there). Active breakpoints or watchpoints disable idle-loop fast-forwarding; `stop-at` caps it cleanly.

### Checkpoints

Both `ks10-core-soft` and `ks10-core-uop` save and load instruction-boundary checkpoints defined by `spec/pdp10/state.toml` ([`checkpoint.md`](checkpoint.md)):

- `checkpoint save FILE` writes `FILE` and image copies (`FILE.disk0`, `FILE.tape2`, etc.) with SHA-256 verification without overwriting existing files or stopping the guest.
- `neoks10 run --checkpoint FILE` validates format version, `state.toml` SHA-256, state hash, and image SHA-256s, copies writable images to fresh `FILE.*.run` working files, replays buffered CTY output, and starts from the checkpoint (rejecting conflicting image/boot/rate options).
- **File format:** header line `neoks10 checkpoint`, one JSON metadata/state line, and raw uncompressed 512 Ki × 8-byte little-endian memory (4 MiB; decision 26).
- **Cross-backend loading:** checkpoints interchange between `soft` and `uop`, carrying `uop`'s hardware page table and 1 ms flag latch for bit-exact `uop -> uop` resume (decision 4 of [`checkpoint.md`](checkpoint.md)); cross-backend loads convert timestamps and clear the TLB (`make its-checkpoint` verifies all four combinations `soft-soft`, `uop-uop`, `soft-uop`, and `uop-soft`).
- **Not saved:** debug stops, active recordings/scripts, and live DZ11 TCP connections. `checkpoint save` is allowed during `--replay` without altering the recording.

### Scripts

Script files contain one operator command per line (`#` comments) plus `expect TEXT [--steps N]` (default `1,000,000,000` instructions) and `send TEXT`. Scripts run via `run --script FILE` (exiting with status 1 on failure) or interactively via `script run FILE` / `script show` / `script stop` (failures stop only the script).

The machine thread drives script steps deterministically in instruction counts: `expect` checks CTY output on every printed character, `send` waits for quiet CTY output ("Input without loss"), and `cpu halt` cancels pending `expect` waits.

#### Input without loss

Decision 21 prevents character loss across both ITS and the DEC diagnostic monitor:

- **Input queue:** `console.rs` queues CTY bytes and delivers the next character only after the guest clears word 32 (`8CTYIN`, done by ITS, DSKDMP, NSALV, MTBOOT **[its]**, and DEC `SUBSMM.MAC` `$CYTYI` **[manual]**), waiting `INPUT_GAP` instructions (polling every `0.1 ms` via `INPUT_LOOK` if busy).
- **Quiet-output wait:** because the DEC diagnostic monitor drops non-control input arriving while `$TOUTB` prints **[manual]** (`SUBSMM.MAC`), script `send` and `cty send --when-quiet` wait until no 8080 service is pending and CTY output has been silent for `QUIET = 10,000` instructions (`10 × OUTPUT_DELAY`, well above the measured 53–56 instruction threshold where `DSKAI` stops losing replies **[measured]** 2026-11-28).

#### The ITS build

`its/build/neoks10/` adapts `3rdparty/its`'s `build/pdp10-ks/build.tcl` for `neoks10` (`neoks10.toml` + `build.tcl` driving the control socket via `neoks10 ctl`, using tape units 0 for read/write, 1 for `salv.tape`, 2 for `dskdmp.tape`).

- `build.tcl` replaces the upstream `type` procedure's 0.03 s inter-character host sleep with echo-driven `cty send`, while keeping a virtual-time pre-text quiet wait of `cty send --quiet 3400000` (equivalent to 0.1 s at SIMH's 34 MIPS; shorter waits of 10k–100k instructions failed on EMACS/DDT **[measured]** 2026-11-28; decision 22). Set `NEOKS10_TYPIST=no` or `NEOKS10_WAIT=host` to restore upstream behavior.
- `make its-build KS10_ITS_DISK=PATH` runs the full rebuild from source in `build/its-build/` using `--cpu soft --pace fast --mips 30` (overridable via `ITS_BUILD_*`), passing when `MAIN BUILD SCRIPT DONE` appears.

Full ITS rebuild times (`--pace fast --mips 30`, wait `3,400,000` instructions **[measured]** 2026-12-26):

| Processor | Wall time |
|---|---|
| `--cpu pl` on PYNQ-Z2 board (commit `097cc0c`) | 1,998 s |
| `--cpu soft` on x86-64 host (`make its-build`) | 1,293 s |

Both output tapes contain the exact same 5,936 files and 399 links; the 921 non-directory files that differ match the same nondeterministic set seen between `--cpu soft` and SIMH (timestamps, runtimes, generated symbol numbers, and text word bit 35).

### DZ11 lines

Each of the 8 DZ11 lines binds its own TCP Telnet port (`[dz11] listen = "HOST:PORT"` binds `PORT + k` for line `k`, loopback by default per decision 4; dynamic control via `dz line N listen|close|disconnect` and `dz show`).

- One active Telnet connection per line (second client gets `line N is busy`); negotiates character mode (`WILL ECHO`, `WILL/DO SUPPRESS-GO-AHEAD`, strips Telnet commands, maps `CR LF`/`CR NUL` to `CR`, escapes `IAC`).
- **Backpressure:** output buffers up to 64 KiB (`HOLD_HIGH`), pausing the DZ11 transmit scanner until drained to 32 KiB (`HOLD_LOW`), preventing output loss; hold transitions are recorded (`dz_hold`).
- **Carrier:** set on connect, cleared on disconnect. ITS ignores DZ11 modem status (`%DZRMS` unused in `its.1652`/`ts3tty.402` **[its]**), treating lines as hardwired terminals so reconnecting resumes the same job.
- Connections, input, and disconnects are recorded for deterministic replay (replays open no sockets). Runs with `[dz11]` exit only on `quit`.

### Chaosnet

CH11 communicates with peer emulators and Chaosnet bridges over UDP using the standard CHUDP format (header `1, 1, 0, 0`, big-endian packet words, destination, source, Internet checksum replacing CH11 CRC):

- `[chaosnet] listen = "HOST:PORT"` binds the local UDP socket; `[chaosnet.hosts]` maps octal peer addresses to `HOST:PORT` (unknown senders are dropped; destination `0` broadcasts to all peers).
- `[chaosnet] address` sets the interface address read by ITS at boot (`its.1652`, `XCTRI [IORDI A,CAIMYN]` **[its]**, default `177002` = `DB`). Use `--pace normal` when talking to real-time peers.
- **Built-in TIME server (decision 32):** ITS polls 6 Chaosnet hosts for time at boot and requires 3 agreeing replies **[its]** (`netime.128`). `neoks10` replies to TIME requests for unlisted hosts with host wall time (disable with `time = false`), setting ITS's clock automatically on boot.
- Queues up to 64 incoming packets before incrementing CH11 lost-packet count; incoming packets record as `chaos` inputs.
- `3rdparty/its` includes three networking fixes: `NM%CHA` subnet mask `255.255.0.0` (matching KLH10), `TZONE = 5` (US Eastern), and `netime.128` `days = 36500` so NETIME accepts current dates.
- Verified against SIMH KS10 (`sims 9556eca0`, `ks10_ch11.c`, `:CHTN DB` login and `SYS;` listing with zero checksum errors **[measured]** 2026-12-26) and automated via `make its-chaosnet` between two `neoks10` instances (`DB = 177002`, `BRIDGE = 177001`).

### TCP/IP

The `SSIMP` IMP interface connects ITS IPv4 datagrams to `engine`'s user-mode NAT ([`engine.md`](../common/engine.md), "The network"):

- Enabled via `[imp]` (otherwise reports "IMP not ready"). ITS reads its IP from the IMP at boot (`imp.369`, `IMPIN` **[its]**), defaulting to `192.168.1.100/24` (`DB-ITS`, host gateway `192.168.1.2`). Incoming datagrams record as `ip` inputs.
- ITS quirks verified via `make its-tcp` (**[measured]** 2026-12-26): FTP and mail servers (`ftps.336`) exit unless ITS knows the date (provided by Chaosnet TIME or `:PDSET`); ITS FTP supports only active mode (no `PASV`, and ITS's FTP client fails with external servers); ITS TCP throughput is ~3 KB/s due to its 2,680-byte window and 1 s delayed ACK; `:TELNET` takes octal port before host (`:TELNET 17141,192.168.1.2`).

### Configuration file

```toml
[machine]
memory_kwords = 512
cpu = "soft"
instructions_per_ms = 1000 # cpu = "soft" or "pl" only (pl defaults to 25000)
# ucycle_ns = "10/3"       # cpu = "uop" only; integer or "N/D"
# microcode = "ks10.ram"   # cpu = "uop" only
# idle = false             # same as run --no-idle

[disk.0]
type = "rp06"
image = "rp0.dsk"

[tape.0]
image = "minsys.tape"
read_only = true

[dz11]
listen = "127.0.0.1:10004"

[chaosnet]
address = 0o177002
listen = "127.0.0.1:42042"
# time = false             # disable built-in TIME server

[chaosnet.hosts]
177001 = "127.0.0.1:42043"

[imp]
address = "192.168.1.100/24"

[imp.forward]
10023 = 23

[control]
socket = "neoks10.sock"
```

`[boot]` optionally boots at startup (`device = "disk"|"tape"`, `unit`, `diag`, `keep_microcode`). All network listeners default to loopback. Config files are read once at startup (decision 28); CLI flags override config keys, and `--replay` takes processor and timing settings from the recording.

### Processor model

`emu/pdp10/ks10-core-soft` conforms to Levels A and B of [`conformance.md`](conformance.md) without stepping microcode:

- Models the 512-entry ITS pager (refilling from ITS page tables and clearing age bits, `itspag.98`; invalidated by sweeps and `CLRPT`), `AREAD` pre-check (ensuring page faults precede flag updates), traps, one-proceed, halt status block, 1 ms timer, PC sample table, and Unibus I/O space (NXM page fault when unmapped).
- Intentional differences from `ks10-core-uop` (decision 23; full sources in [`impldef.md`](impldef.md)):
  - **Level C:** `EXTEND` runs atomically and restores initial ACs on page fault (valid because strings must not overlap, PRM 2.12); halt status block zeroes microcode-internal temporaries.
  - **Level B flags (decision 24):** follows the PRM on [`trap-flags-clear`](impldef.md#trap-flags-clear), [`dmovn-carry`](impldef.md#dmovn-carry), and [`dmul-carry`](impldef.md#dmul-carry).
  - **[`pfw-address-high`](impldef.md#pfw-address-high):** bits 16 and 17 of the page fail word of a memory reference are 0 here. Microcode preserves `VMA` bits 16–17 **[microcode]** (`itspag.98`, `PFMAP`, `ADDRESS HIGH/MEMORY`), which hardware loads from `DP 14..17` on every `VMA` load **[manual]** (M8621-0-DPM4 rev B, E183), for example from `PUSH`'s stack pointer (`simple.42`, `PUSH1`). Verified during lockstep ITS boot at instruction 11,437,018 (`410001,,000637` in `uop` vs `410000,,000637` in `soft` **[measured]** 2026-11-28).

## Design decisions

1. 2026-11-26: Name the KS10 binary `neoks10`.
2. 2026-11-26: Use TOML (`toml`, `serde`) for configuration and checkpoint metadata.
3. 2026-11-28: Use `Ctrl-]` (`035`) as primary escape key so `Ctrl-\` (`034`) stays free for real 8080 console mode (`hcore.m80`, `USER` **[its]**); on the high-level console, `Ctrl-\` also opens the prompt.
4. 2026-11-26: Bind DZ11 and network listeners to loopback by default; LAN exposure requires explicit configuration.
5. 2026-11-26: Use `libc` in `plio::mmio` for `mmap`, `munmap`, and `pread`.
6. 2026-11-27: Use `reedline` and `crossterm` for interactive completion, history, and raw terminal mode (verified static `armv7-musl` cross-build, 1.4 MiB, zero async runtime **[measured]** 2026-11-27).
7. 2026-11-27: Keep the guest running while the operator console is open unless `cpu halt` is issued.
8. 2026-11-27: Use full `noun verb` syntax with typed completion instead of SIMH abbreviations.
9. 2026-11-27: Include a Unix control socket from the start for scripts, ITS builds, and remote consoles.
10. 2026-11-27: Use `serde_json` for the control socket, records, and checkpoints.
11. 2026-11-27: Allow running scripts interactively (`script run FILE`) where failures stop only the script.
12. 2026-11-27: Use `sha2` (`default-features = false`) to verify image integrity on replay and checkpoints.
13. 2026-11-27: Detect and fast-forward ITS's `NULJOB` idle loop ("The idle loop").
14. 2026-11-27: Default interactive runs to `--pace normal` (wall-clock ticks, sleep when idle, matching SIMH).
15. 2026-11-27: Map each DZ11 line to its own Telnet port so reconnections resume the same terminal.
16. 2026-11-27: Build `ks10-core-uop` running assembled ITS microcode (`KSHACK; MCR 262`) as executable ISA authority.
17. 2026-11-27: Add KLH10 alongside SIMH as a second differential oracle.
18. 2026-11-27: Pin `3rdparty/KS10FPGA` as a data-path reference.
19. 2026-11-28: Use a high-level 8080 console for daily use; reserve real 8080 firmware emulation (`ks10-csl`) for tests ([`console-interface.md`](console-interface.md)).
20. 2026-11-28: Make virtual clock rate configurable (`--mips` for `soft`/`pl`; `ucycle_ns` for `uop` per [`time.md`](time.md)).
21. 2026-11-28: Queue CTY input and wait for quiet CTY output before script answers ("Input without loss").
22. 2026-11-28: Use a 3,400,000-instruction virtual-time quiet wait before each ITS build text send ("The ITS build").
23. 2026-11-28: Base `ks10-core-soft` on manuals, diagnostics, and ITS requirements rather than copying microcode quirks.
24. 2026-11-28: Follow the PRM in `ks10-core-soft` for Level B flag cases `trap-flags-clear`, `dmovn-carry`, and `dmul-carry` ([`discrepancies.md`](discrepancies.md)).
25. 2026-11-29: Provide uniform operator breakpoints, watchpoints, and `stop-at` across all processors (PL core uses hardware `LIMIT` for `stop-at` and falls back to `ks10-core-soft` for breakpoints/watchpoints).
26. 2026-11-29: Keep checkpoint files uncompressed to avoid adding a compression dependency.
27. 2026-11-29: Store `soft`/`pl` timing internally as instructions/ms while accepting `--mips` on the CLI.
28. 2026-11-29: Read TOML config once at startup with no separate start-only key category.
29. 2026-12-24: Use `ks10-core-soft` as the reference and PS fallback engine for the pipelined core, keeping instruction-count timing for both ([`core.md`](core.md), "PS integration").
30. 2026-12-26: Connect CH11 over CHUDP with a static peer table (no host privileges required).
31. 2026-12-26: Implement `SSIMP` over a user-mode `smoltcp` NAT in `engine` (no TUN device or root privileges; loopback port forwards by default).
32. 2026-12-26: Answer Chaosnet TIME requests for unlisted hosts directly in `neoks10` (recorded as host inputs for replay).

## Open items

- **Device timing under `--pace normal`:** RH11/RP06, TM03, and DZ11 delays use simulated device time (1,000 ns/instruction on `soft`/`pl`), running faster than real-time hardware when the host is uncapped.
- **Board SHA-256 cost:** hashing a 317 MB disk image for `--record`/`--replay` takes ~0.25 s on x86-64, but Cortex-A9 lacks hardware SHA instructions.
- **8080 console comparison test:** recording real 8080 firmware effects from `ks10-csl` and comparing against the high-level console ([`console-interface.md`](console-interface.md), "Comparison").
- **Continue after halt:** microcode disables PI on halt (`inout.50`, `WRTHSB`) and 8080 `CO` does not re-enable it **[its]**; `ks10-core-soft` does not model post-halt continue.
- **`MOVNM` page-fault flags:** microcode updates flags in `MOVN` before faulting at `STMEM` **[microcode]** (`simple.42`), whereas `ks10-core-soft` and the pipelined core preserve old flags ([`conformance.md`](conformance.md), "Level A"; `emu/pdp10/ks10-core-uop/tests/ecc.rs` **[measured]** 2026-12-25: `300000` vs `0` in left half).
- **Missing microcode on `make its-build` disk:** `KSFEDR` logs `File too small. Nothing was written.` for `.;RAM RAM` and the build log contains no MICRO run **[measured]** (2026-11-29), leaving the front-end microcode file all-zero (`boot disk` fails on `uop`, and `boot disk --keep-microcode` / `soft` halt with code 1 at PC `777721`). Fix location (`its/build/neoks10/` vs `3rdparty/its`) is not yet identified.
