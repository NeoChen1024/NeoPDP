# NeoKB11: a PDP-11/70

NeoKB11 is the PDP-11/70 machine in NeoPDP. `neokb11` runs RT-11 and Unix V5 from RK05 disks and 2.11BSD from an RA92, RP06 or RP07 disk, with TM11 magnetic tapes, DZ11 terminal lines, SLIP, DEUNA Ethernet, a front panel, and an out-of-order PL core ([`core.md`](core.md)). See [`benchmarks.md`](benchmarks.md) for performance results and [`perf-model.md`](perf-model.md) for the pre-build performance study.

## Decisions

- **Single repository.** NeoKS10 and NeoKB11 stay in NeoPDP so shared-interface changes update all callers in one commit.
- **No proprietary images in git.** RT-11, Unix V5, and XXDP+ images remain local and are passed via Make variables (missing images report `SKIPPED`, not a pass). 2.11BSD installs from its public tape pinned in `third-party.lock`.
- **No cache or parity model in software.** `kb11-core-soft` models no 11/70 cache: error and Hit/Miss registers read 0, while control and maintenance registers retain written bits (`EKBA` writes the control register before its first test).
- **Skip unused hardware quirks.** KB11 microcode side effects that no guest software depends on are omitted; code comments and unit tests record each case.
- **Fixed 1 µs instruction time.** Every instruction takes 1 µs of device time. Only the 60 Hz line clock can run at another rate: that of the host under `--pace normal`, or that of `--mips` ([Time](#time)).
- **Display-only front panel.** Console commands change switch positions ([`front-panel.md`](../common/front-panel.md)).
- **No hardware workarounds for legacy mechanical-disk drivers.** The `xp` driver of 2.11BSD searches for a sector before each transfer, which has no use on a disk that does not turn. The PL has no hardware for this. Instead, the system is on a UDA50, whose unmodified `ra` driver gives one command for each transfer.

## The program

Running `neokb11 [OPTION...] DISK...` attaches the disk images to units 0, 1, and so on, and boots from unit 0. Run `neokb11 help` for all options. Guest writes modify the disk images unless `--ro` is passed. Running `neokb11 run CONFIG` loads a TOML configuration file.

- `neokb11` shares its main loop, operator console, control socket, recording/replay, and script runner with `neoks10` through the `engine` crate ([`engine.md`](../common/engine.md)). [`console.md`](console.md) lists all commands.
- `neokb11-panel` displays the front panel of a running instance in a host window.
- Each disk unit is an RK05 on the RK11, an RP06 or RP07 on the RH70, or an RA92 or RD53 on the UDA50, which has only the units 0 to 3. Image size selects the drive type unless `type` in the configuration or `--type` on `disk attach` overrides it. It never selects an RD53, because such an image can also be a short one of an RP06. Unit numbers match drive numbers, so each slot holds at most one disk.
- Disk images store consecutive 16-bit little-endian words, sector by sector. Reads past the end of a short image return 0.
- The TM11 supports 8 tape units configured via `tape N mount FILE` or `[tape.N]` using SIMH tape images. `boot tape` boots from the second tape record, matching the DEC boot ROM (the first record is a label) **[emulator]** (SIMH 87eb7d5e, `pdp11_tm.c`).
- `--cpu pl` runs the out-of-order core in the PL ([`core.md`](core.md)) instead of `kb11-core-soft`, using the same PS devices.
- Guest RAM defaults to 3840 KiB, the 11/70 maximum (the top 256 KiB of the 4 MiB address space is reserved for the Unibus). `--memory` accepts 8 KiB to 3840 KiB.

| Crate | Contents |
|---|---|
| `kb11-core-soft` | Software PDP-11/70 CPU with MMU and FP11-C FPU; memory and devices sit behind a trait |
| `kb11-machine` | Physical memory, Unibus map, primary and secondary DL11, KW11-L, RK11, and TM11; imports DZ11, RH70, UDA50, DEUNA, and tape image handling from `unibus-devices` |
| `kb11-core-pl` | PS driver for the PL core ([`core.md`](core.md), "The core and the PS") |
| `kb11-perf` | Performance model for design-space exploration ([`perf-model.md`](perf-model.md)) |
| `kb11-soft-jit` | Translates the instructions of `kb11-core-soft` into those of the host, for `neokb11-exec --jit` ([`jit.md`](jit.md)) |
| `kb11-cosim` | Instruction-by-instruction co-simulation against `kb11-core-soft` (`make cosim-pdp11`, `make diag-core-pdp11`) |
| `kb11-debug` | The names, the lines and the calls of a program of 2.11BSD or Unix |
| `kdb` | The debugger for these programs, over the control socket of `neokb11` ([`debugger.md`](debugger.md)) |
| `kb11-mca` | The clocks of a piece of assembly or a library function on the RTL ([`mca.md`](mca.md)) |
| `neokb11-exec` | Runs a program of 2.11BSD on the host, without the kernel of 2.11BSD, and gives its clocks on the RTL ([`exec.md`](exec.md)) |
| `kb11-panel` | Generated front-panel lamp table |
| `neokb11`, `neokb11-panel` | Main executable and host front-panel window |

Three fast paths in `kb11-core-soft` avoid redundant work per instruction:

- **Address translation** (`mmu.rs`). The first access to a page evaluates its PAR/PDR. If subsequent accesses of the same kind have no side effects (such as setting the W bit), the page caches a fast translation window holding the physical base and valid offset bounds. Writes to MMU registers invalidate affected windows; aborts invalidate all windows. Fast-path reads and writes go directly through `Cpu::read_any` and `Cpu::write`.
- **Interrupt arbitration** (`unibus.rs`). The bus caches the highest pending interrupt request level and recomputes it only after a device event, register access, interrupt acknowledge, or `RESET`. Debug builds assert equality with a full scan on every instruction.
- **Trap dispatch** (`Cpu::service`). A single bitmask test skips trap and interrupt checks on the common path when nothing is pending.

| Session | Rate **[measured]** (2026-12-30) |
|---|---|
| Unix V5, `session.script`, on the board (one Cortex-A9, 650 MHz) | 2.43 MIPS |
| RT-11, `files.script`, on the board | 2.88 MIPS |
| Unix V5, `kernel.script`, on a PC | 47.6 MIPS |

`spec/pdp11/devices.toml` is the single definition of PDP-11 device registers. For the DZ11, RH70, UDA50, and DEUNA, it specifies their bus addresses while `spec/common/unibus.toml` defines their shared register layouts. Absent Unibus addresses must raise a bus timeout rather than returning a value because guest systems (such as RT-11) probe hardware options at boot.

The RH70 sits at address `17776700`, vector `254`, priority level 5 **[manual]** (Peripherals Handbook, page 4-412). Its DMA transfers access 22-bit physical memory directly without passing through the Unibus map **[manual]** (RH70 Option Description, chapter 1).

The UDA50 sits at address `17772150`, priority level 5, as in 2.11BSD `/etc/dtab`. The program selects its vector in the initialization. It is the controller for MSCP disks: the program puts commands into a ring in memory, and the controller answers with messages in a second ring **[manual]** (Storage System Unibus Port Description, AA-L621A-TK; MSCP Basic Disk Functions Manual, AA-L619A-TK). Its addresses have 18 bits and pass through the Unibus map. The model implements all commands of the minimal disk subset.

- An RA92 has 2,940,951 blocks: 3099 cylinders, 13 tracks and 73 sectors **[manual]** (RA90/RA92 Service Manual, EK-ORA90-SV-003, table 1-1). Its model number in the unit identifier is that of SIMH **[emulator]** (SIMH 87eb7d5e, `pdp11_rq.c`).
- A real UDA50 has no RD53. The model permits one as a small disk.
- If the unit 3 has no image, `neokb11` puts an empty RD53 there at each start. Its contents are in the memory of the host, and only the blocks that the guest writes use memory. The disk ends with the program. `disk 3 detach` removes it.
- A disk has no bad blocks and no replacement table, and the controller sends no error log messages. `emu/common/unibus-devices/src/uda50.rs` lists all differences.

If a disk is on a drive of the RH70, the drives with lower numbers exist too, but they are offline. The `xp` driver of 2.11BSD needs this: it finds no drive if drive 0 does not exist. So an RP06 on unit 1 is `/dev/xp1`, also if unit 0 is an RA92.

The TM11 sits at address `17772520`, vector `224`, priority level 5 **[manual]** (Peripherals Handbook, page 4-513). Because the TS11 occupies the same address and vector, the machine cannot include both. Tapes have no physical end-of-tape limit (`EOT` always reads 0); reading past the last record signals a bad-tape error.

The DZ11 provides 8 serial lines at address `17760100` with vectors `300` and `304`, matching the first DZ11 when no other floating-space device precedes it **[manual]** (DZ11 User's Guide, EK-DZ110-UG-002, 3.1.1). Configuring `[dz11]` or running `dz line N listen` accepts Telnet connections; disconnected lines drop carrier. Because simulated time advances at 1 µs per instruction, 8 lines receiving concurrently at 9600 bps leave only 130 instructions per character, causing 2.11BSD to drop bytes and print `silo overflow`.

Enabling `[slip]` adds a second DL11 at unit 1's standard address `17776500` **[manual]** (Peripherals Handbook, page 4-137) with vectors `310` and `314` (the handbook assigns the first floating vectors to a DL11, but here the DZ11 occupies `300`/`304`). Without `[slip]`, the second DL11 is absent because 2.11BSD's `GENERIC` kernel allocates only one DL11 table slot and hangs at boot if `/etc/dtab` probes a present second line **[measured]** (2026-12-27).

A received character remains in `RBUF` until read, so clearing `DONE` without reading `RBUF` does not lose data (the 2.11BSD interrupt handler clears it after reading).

The DEUNA sits at address `17774510` and vector `120` **[manual]** (DEUNA User's Guide, EK-DEUNA-UG-001, 2.4.2.1 and 2.4.3.1), at priority level 5 (matching 2.11BSD `/etc/dtab`). It is present only when `[deuna]` is configured. Three behaviors simplify the real hardware:

- Incoming frames that find no free receive buffer queue up to 32 frames before dropping new frames.
- There is no T11 coprocessor; commands targeting T11 memory return a function error.
- Maintenance protocol messages are neither sent nor answered.

## The network

2.11BSD supports TCP/IP over either SLIP or DEUNA Ethernet. On both interfaces, the default guest IP is `10.0.2.15` and the host gateway is `10.0.2.2`. The distribution tape's `GENERIC` kernel has no networking; `make bsd-install` builds a networked kernel with both drivers (see [2.11BSD](#211bsd)).

| Metric | `[slip]` | `[deuna]` |
|---|---|---|
| Echo server throughput per direction, `--pace normal` **[measured]** (2026-12-27) | 24 KB/s to 30 KB/s | 217 KB/s to 244 KB/s |

`iperf1nh` from [2.11BSD-Ports](https://github.com/NeoChen1024/2.11BSD-Ports) (commit `87658c8`) in 2.11BSD over the DEUNA, to a server on the same host with its default socket buffers, one run of 3 s each **[measured]** (2027-01-02, with the kernel change for program interrupts below):

| `iperf1nh` over `[deuna]` | PL core, 100 MHz, on the PYNQ-Z2 | `kb11-core-soft`, Ryzen 7 5700X3D |
|---|---|---|
| Round trip, 64 bytes | 0.61 ms | 0.22 ms |
| Round trip with a busy program in 2.11BSD | 0.56 ms | 0.28 ms |
| TCP from 2.11BSD, 4 KiB socket buffer | 3.99 MB/s | 6.10 MB/s |
| TCP to 2.11BSD, 4 KiB socket buffer | 4.05 MB/s | 4.97 MB/s |
| TCP from 2.11BSD, 8 KiB socket buffer | 4.01 MB/s | 6.25 MB/s |
| TCP to 2.11BSD, 8 KiB socket buffer | 4.11 MB/s | 5.28 MB/s |
| UDP from 2.11BSD, 1 KiB datagrams | 6.74 MB/s, 3% lost | 6.53 MB/s, none lost |

These results depend on four rules:

- The 2.11BSD kernel handles a received packet at the end of its interrupt (`net_trap.s`). If the interrupt came in a critical section, a program interrupt (`PIRQ`, level 1) does the work when the priority is 0 again. The original kernel waits for the next tick of the 60 Hz clock, which limits TCP with 4 KiB buffers to 250 KB/s.
- A datagram ends the sleep of an idle machine at once, and stops a working PL core after its next instruction ([`core.md`](core.md), "The core and the PS"). An outgoing frame goes to the NAT while the guest still waits for the device, without a return to the engine loop.
- An arriving datagram does not restart the search for an idle loop unless the guest was in one. That search interprets instructions on the PS while the PL core stands still, and cost about 1 ms per packet.
- The PL core runs while a program interrupt waits for its priority. 2.11BSD executes about 12,700 instructions in such a section **[measured]** (2027-01-02, mean of 1,767 sections), which the PS would interpret otherwise.

**SLIP.** Configuring `[slip]` attaches the second DL11 to the engine's user-mode NAT ([`engine.md`](../common/engine.md), "The network"). Frames carry IP datagrams up to 1006 bytes using SLIP framing (RFC 1055). Guest-time baud pacing (9600 bps) limits throughput. Configure the interface in 2.11BSD with:

```
slattach /dev/ttyl1 9600
ifconfig sl0 10.0.2.15 10.0.2.2
route add default 10.0.2.2 1
```

**The DEUNA.** Configuring `[deuna]` attaches the controller to a virtual Ethernet shared with the NAT gateway. The guest MAC address is `02:00` followed by its 4-byte IPv4 address (locally administered). `/etc/rc.conf` brings up the interface automatically at boot.

## 2.11BSD

Tests use 2.11BSD patch level 500 from two installation tapes, which `make references` fetches. Each one becomes a disk image in `build/211bsd-install/`, in less than a minute:

| Image | Tape | Contents |
|---|---|---|
| `net.dsk` (`make bsd-install`) | The release of [2.11BSD for NeoKB11](https://github.com/NeoChen1024/2.11BSD) that `third-party.lock` pins | All programs and the kernel built with `kb11cc -O -lto`, faster libraries ([`libc.md`](libc.md), [`libfm.md`](libfm.md)), a kernel with DEUNA, SLIP and DZ11 (`tty00`–`tty07` logins), NAT addresses, and `/tmp` on the disk in memory. It is on an RA92 |
| `system.dsk` | The distribution from TUHS | Stock system with `GENERIC` kernel (TM11, RK11, RH70; no networking), on an RP06. The tests compare the other system with it |

The [2.11BSD repository](https://github.com/NeoChen1024/2.11BSD) is the primary source of all changes to the system. Its `README.md` lists them, and its `tools/` make the tape. No patch removes a check of the kernel or of the memory management. Two kernel patches avoid writes to PARs and PDRs: on the core in the PL, younger loads wait for such a write ([`core.md`](core.md)).

`tests/pdp11/211bsd/install.script` follows *Installing and Operating 2.11BSD on the PDP-11* (November 2026, chapter 2), using the standard RP06 partition layout. `original.script` does the rest, up to `fsck`. Running the script for the distribution on SIMH produces identical file contents **[measured]** (2026-12-27), differing only in timestamps and unused directory-entry padding bytes.

`install-ra92.script` does the same for an RA92 on the UDA50, with the partitions of the RA92 in `/etc/disktab`:

| Partition | Use | Blocks |
|---|---|---|
| `a` | `/` | 15,884 |
| `b` | Swap area | 16,720 |
| `d` | `/home` | 227,136 |
| `e` | `/usr` | 409,600 |
| `f` | `/usr/spool` | 182,464 |
| `h` | `/usr/src` | 2,089,147 |

- The partition `g` is over `d`, `e` and `f`. So a system uses `g` or these three, but not both.
- The standalone `disklabel` of the tape writes the first label, because it asks the controller for the geometry. The `ra` driver gives a disk without a label one partition `a` for all blocks. It then refuses a label with a smaller `a`.
- `newfs` limits the partition `h` to 65,488 inodes. `fsck` completes on it, but `icheck` ends with a memory fault, on SIMH too **[measured]** (2027-01-01).
- `neokb11.script` is its second part for `net.dsk`. `make bsd-ra92` uses it for the tape of the distribution, with `ra92.script` as its second part. The counts of `fsck` and `df` are those of the same script on SIMH **[measured]** (2027-01-01).

`/tmp` is the empty RD53 on unit 3, with 68 MB. `/etc/rc` makes a new file system on it at each start. The writes of its inodes do not wait (`async` in `/etc/fstab`). Without this unit, `/tmp` is a directory of `/`. The system starts for many users with 640 KiB of memory or more, and its C compiler works **[measured]** (2027-01-01).

The kernel of `net.dsk` has no driver for the RH70 and the RK11. For such a disk, start `ra(0,0)genunix`, which is the `GENERIC` kernel of the distribution. The [`README.md` of that repository](https://github.com/NeoChen1024/2.11BSD#kernel) gives the command for `autoconfig` with this kernel.

`/etc/hosts.allow` of `net.dsk` permits connections from the host gateway only. Its name server file is `/etc/resolv.conf.dist`, because the stock file queries public DNS servers and tests run offline. Rename it to `/etc/resolv.conf` to enable external DNS resolution.

The 2.11BSD boot loader always requires a disk on unit 0 even when booting from unit 1; without unit 0, the kernel fails to boot **[measured]** (2026-12-27).

## Time

- Each instruction takes 1 µs. This is a modeling convention rather than a KB11 cycle measurement, though it is close to real hardware: a Unix V5 kernel build averages 2.08 memory cycles per instruction **[measured]** (2026-12-27), and the handbook gives an effective cycle time of 0.41 µs **[manual]** (Processor Handbook, 1977-78, page C-6), or 0.85 µs before internal ALU and FPU cycles **[estimate]**.
- Device timings are expressed in these simulated microseconds. The console DL11 runs at 9600 bps.
- RK11 commands complete in 0.1 ms, much faster than a physical RK05, so the completion interrupt arrives before the OS sleeps. Unix V5 scans the process table and then executes `WAIT`; if an interrupt fires between the two, the process misses the wakeup until the next clock tick. At 0.5 ms, most transfers hit that race: a kernel build under `--pace normal` took 48.7 s, whereas seven other timings from 0.02 ms to 11 ms all took 13 s to 14 s **[measured]** (2026-12-27).
- RH70 commands also take 0.1 ms. 2.11BSD is insensitive to this delay: across six values from 0.02 ms to 11 ms, compiling the same C file under `--pace normal` took 1.8 s to 2.1 s **[measured]** (2026-12-27).
- A command of the UDA50 takes no time (design decision, 2027-01-01). The read of `IP` that starts the work also does it, and the end message is in the response ring after this read. The driver of 2.11BSD looks into this ring at the end of `rastart()`, so it takes the response there and needs no interrupt. This saves the event, the interrupt and a process switch for each transfer.
- The interrupt for a response of the UDA50 comes 20 ms after the response, and only if the program has not taken all responses by then. A later command starts this time again. If the program waits in `WAIT` or in an idle loop, the 20 ms pass at once.
- The first steps of the initialization of the UDA50 take 0.1 ms each, and always give their interrupt. The step with `GO` takes no time, because the boot block of 2.11BSD reads `IP` directly after it.
- TM11 commands take 0.1 ms, plus 1 ms for rewind.

| `--pace` | Execution speed | 60 Hz line clock | Deterministic across runs |
|---|---|---|---|
| `normal` (default with terminal or socket) | Uncapped (host speed) | Host wall clock | No |
| `realtime` | `--mips` (default 1 MIPS, throttled to wall clock) | Instruction count | Yes |
| `fast` (default with `--script` or `--replay`) | Uncapped (host speed) | Instruction count | Yes |

`--mips N` (0.001 to 1000, default 1) gives the line clock N million instructions per second under `fast` and `realtime`; the devices keep their 1 µs per instruction. At the default rate, a host that executes 40 MIPS runs the guest clock 40 times too fast under `--pace fast`, so a half-hour build advances the date of 2.11BSD by 20 hours. Files then carry dates from the future, and `make` skips targets that it must rebuild. With a rate above the host speed, the guest clock stays behind real time. `guest.py` uses `--mips 100` for this reason. The recording stores the rate, so `--replay` rejects the option.

Under `--pace normal`, only the line clock tracks host wall time; all other devices still count instructions. Device drivers therefore see a consistent instruction budget per character and per disk transfer, while terminal throughput exceeds 9600 bps wall-clock speed. After a host pause, missed ticks are delivered one at a time. No clock ticks accrue while the processor is halted.

**Idle detection.** Unix idles with `WAIT`, which immediately advances to the next device event. RT-11 idles in a 113-instruction spin loop. When one loop iteration leaves CPU state and memory unchanged and touches no device, `Machine::step_idle` fast-forwards all remaining iterations directly to the next event. Passing `--no-idle` disables fast-forwarding; both modes produce identical final state, verified by the OS boot tests ([Tests](#tests)). Because loop detection adds overhead during active work, the probe interval backs off while the guest is busy and resets on a clock tick only if the previous probe detected an idle loop. Under `--pace normal`, the host sleeps during idle periods: at the prompt, RT-11 uses 2% of one host core and Unix V5 uses under 1% **[measured]** (2026-12-27).

## Front panel

`panel address` and `panel data` control the two virtual rotary switches. The console lamps follow the PDP-11/70 handbook (chapter 11) **[manual]**:

- `ADDRESS` shows the address of the last bus cycle and `DATA` shows its value. When a virtual address position is selected, `ADDRESS` displays 16 bits.
- After `HALT` and during `WAIT`, `ADDRESS` shows the next instruction address and `DATA` shows `R0`. The handbook specifies this for `HALT` (page 4-79), and `EKBB` checks the same for `WAIT`.
- `mem examine` and `mem deposit` update the lamps to show that access.
- Because NeoKB11 does not run KB11 microcode, `µADRS FPP/CPU` reads 0; `PAUSE` and both parity lamps stay off.
- `MASTER` lights when the last cycle accessed the I/O page.

Additional lamp rows above and below the original 11/70 console expose extended machine and PL-core state:

| Lamps | Meaning |
|---|---|
| `PROCESSOR STATUS` | PSW fields outside the mode bits: register set, priority, T, N, Z, V, C |
| `PREV MODE` | Previous processor mode |
| `SPLIT I-D` | Processor modes with separate I and D spaces enabled |
| `BUS REQUEST` | Highest pending device interrupt level |
| `FP11` | Software CPU: next instruction is an FPU instruction. PL core: FPU is active |
| `WAIT` | Processor is waiting for an interrupt |
| `MSCP DISK` | `ACT`: any work of the UDA50, also its initialization. `RD`, `WR`: a read or write command. `INT`: an interrupt that the processor takes. `0`–`3`: a command for this unit |
| `RH70`, `RK11` | A command of an RP06 or RP07, a transfer of an RK05 |
| `TAPE` | A function of the TM11, or a tape rewind |
| `TERMINAL LINES`, `SLIP`, `ETHERNET` | Serial, SLIP, or Ethernet traffic |
| `MIPS` | Seven-segment readout showing million instructions over the last second (`0.0` to `199.9`, active on both software and PL CPUs; [`front-panel.md`](../common/front-panel.md), "The number") |
| `INSTRUCTION WINDOW` | Thermometer bar of occupied ROB entries in the PL core |
| `RETIRED` | One or two instructions retired per cycle (combined brightness tracks IPC) |
| `UNITS` | Activity of ALU0, ALU1, load, store, both EIS units, FPU, and device-register port |
| `MISS` | Instruction or data cache line refill from DDR memory |

The last four rows (`INSTRUCTION WINDOW`, `RETIRED`, `UNITS`, `MISS`) reflect the PL core ([`core.md`](core.md)) and stay off on the software CPU.

## Sources

Sources are ranked in strict priority order, matching `AGENTS.md`: a lower source never overrules a higher one.

1. DEC KB11-C and FP11-C hardware documentation: engineering drawings (`MP0KB11-C0`, `MP00038`) and technical manuals (`EK-KB11C-TM-001`, `EK-FP11C-MM-01`).
2. Expected results of the DEC 11/70 diagnostics (XXDP+).
3. DEC handbooks and manuals:
   - *PDP-11/70 Processor Handbook*, 1977-78: chapter 5 (processor control), chapter 6 (MMU and Unibus map), chapter 8 (floating point).
   - *PDP-11 Architecture Handbook*, 1983, appendix B (cross-model comparison table, 11/70 column).
   - *DZ11 User's Guide* (`EK-DZ110-UG-002`), *DEUNA User's Guide* (`EK-DEUNA-UG-001`).
   - *PDP-11 Peripherals Handbook*, 1976: DL11 (page 4-131), KW11-L (page 4-332), RK11-D (page 4-433), RJP04 (page 4-384), TM11 (page 4-501).
   - *RH70 Option Description* (`CSS-MO-F-5.2-27`), *RP05/RP06 Maintenance Manual* (`EK-RP056-MM-01`), and *RP07 Service Manual* (`ER-ORP07-SV`).
   - *Storage System Unibus Port Description* (`AA-L621A-TK`), *MSCP Basic Disk Functions Manual*, version 1.2 (`AA-L619A-TK`), and *RA90/RA92 Disk Drive Service Manual* (`EK-ORA90-SV-003`).
4. Guest operating systems: RT-11, Unix V5, and 2.11BSD (the Unix V5 disk and 2.11BSD tape include kernel sources).
5. Reference emulators, primarily SIMH, used to surface edge cases rather than settle disputes.

The first four documents are hosted at <https://bitsavers.trailing-edge.com/pdf/dec/pdp11/1170/>, the general handbooks at <https://bitsavers.trailing-edge.com/pdf/dec/pdp11/handbooks/>, and the Massbus manuals at <https://bitsavers.org/pdf/dec/unibus/RH70/>, <https://bitsavers.org/pdf/dec/disc/rp04_rp05_rp06/>, and <https://bitsavers.org/pdf/dec/disc/rp07/>. Those of the UDA50 and the RA92 are at <https://bitsavers.org/pdf/dec/disc/uda50/> and <https://bitsavers.org/pdf/dec/disc/ra90/>.

Appendix B serves as the starting point for any future PDP-11 `impldef` table analogous to `spec/pdp10/impldef.toml`.

## Tests

Verification follows the same three-pillar approach as NeoKS10 ([`verification.md`](../pdp10/verification.md)): DEC diagnostics, differential testing against a reference emulator, and scripted OS sessions.

| Command | Scope |
|---|---|
| `make diag-pdp11` | Runs DEC diagnostics for CPU, MMU, Unibus map, FPU, KW11-L, DL11, DZ11, and RH70 on `kb11-machine` from a local XXDP+ RL01 image |
| `make rt11-boot` | Scripted RT-11SJ V04.00C sessions on `neokb11`: Dungeon, file operations, and tape I/O |
| `make unix-boot` | Scripted Unix V5 sessions on `neokb11`: assembler, sort, editor, clock, floating-point BASIC, self-hosted kernel build and boot, and a TM11 `tp` tape build |
| `make bsd-install` | Scripted installation of 2.11BSD for NeoKB11 from its tape onto an RA92 |
| `make bsd-boot` | Scripted 2.11BSD session on `neokb11`: C compiler, creating and checking a filesystem on an RP07 and on an RA92, starting `GENERIC` from the RA92, writing two tapes, and booting from the first tape |
| `make bsd-ra92` | Installs the distribution from its tape onto an RA92 as the root disk, with 6 partitions, and starts it from there. The original driver `ra` does the work |
| `make bsd-lines` | Connects 8 concurrent Telnet clients across all DZ11 lines in 2.11BSD (`--pace normal`), verifying echo, file round-trips, and clean session teardown on disconnect |
| `make bsd-inodes` | Opens 600 files at random in 2.11BSD while the kernel's 16-bit inode counter wraps around once in each of 150 rounds, and checks that every file has its own contents |
| `make bsd-net` | Exercises 2.11BSD TCP/IP over both SLIP and DEUNA (`--pace normal`): FINGER, echo server, inbound TELNET and FTP from the host, and outbound TELNET to the host. Over the DEUNA, a round trip must not wait for the 60 Hz clock |
| `make oracle-pdp11` | Fetches SIMH at the commit in `oracle/simh-pdp11.pin` and builds it with the trace patch |
| `make check-oracle-pdp11` | Differential testing of `kb11-core-soft` against SIMH on random programs (part of `make check`); 75% use random MMU page tables and 50% include FPU instructions, checking PC, PSW, GPRs, CPU error register, MMU and FPU registers, and all memory writes before every instruction |

When `kb11-core-soft` and SIMH disagree and a DEC document or diagnostic sides against SIMH, `emu/pdp11/kb11-core-soft/tests/oracle.rs` lists that rule and stops comparing that random program. Because an exclusion rule could mask a real bug in `kb11-core-soft` (as happened once before `EKBB` caught it), `emu/pdp11/kb11-core-soft/tests/differences.rs`, `mmu.rs`, and `fpp.rs` explicitly test NeoKB11's side of every listed difference.

`make rt11-boot` verifies the output disk image byte for byte. After RT-11 copies, assembles, links, deletes, and squeezes files, the resulting blocks match SIMH; `tests/pdp11/rt11/files.sha256` records the SIMH reference hash **[measured]** (2026-12-27).

- The hash excludes `SWAP.SYS` because RT-11 spins in a two-instruction disk-wait loop and `SWAP.SYS` captures the interrupted PC, which varies with disk latency.
- Because the local XXDP+ images lack RK11, TM11 and UDA50 diagnostics, `emu/pdp11/kb11-machine/tests/rk11.rs`, `tm11.rs` and `uda50.rs` test those controllers against expected behaviors from the manuals.
- The numbers in `tests/pdp11/211bsd/mscp.script` come from SIMH. SIMH also starts 2.11BSD from an RA92 that NeoKB11 made, and NeoKB11 from one that SIMH wrote **[measured]** (2027-01-01).

`make unix-boot` verifies checksums of an assembled binary, the unique-word count across the kernel sources, BASIC floating-point output, and checksums of a self-compiled Unix V5 kernel against identical SIMH runs **[measured]** (2026-12-27). Note that Unix V5's C compiler requires an FPU; without one, it aborts with `Fatal error in /lib/c0` on SIMH as well.

`make bsd-boot` checks the size and checksum of a compiled C program, the checksum of `/usr/src/bin` and its RP07 copy, and `fsck` file/block counts against SIMH **[measured]** (2026-12-27).

**Tape verification.** Reference hashes for the Unix V5 `tp` tape and the 2.11BSD boot/`tar` tape come from identical SIMH runs **[measured]** (2026-12-27). Two nondeterministic byte categories are excluded from tape hashes:

- Odd-length records have one padding byte in SIMH tape format; SIMH writes stale buffer contents, whereas NeoKB11 writes 0.
- RT-11 tape labels fill 80 bytes of a 512-byte record and leave the remaining bytes from guest RAM; RT-11 verifies file contents itself.

**SIMH diagnostic baseline.** SIMH does not pass every 11/70 diagnostic, so a divergence from SIMH warrants investigation rather than immediately implying a bug in NeoKB11. Baseline below **[measured]** (2026-12-27, SIMH 87eb7d5e, 11/70 with 1 MiB RAM, 30 s to 85 s per diagnostic); titles come from the XXDP+ diagnostic index (`AH-FG66P-MC`, June 1992) **[manual]**:

| Program | Title | SIMH | NeoKB11 |
|---|---|---|---|
| `EKBAD0` | 11/70 CPU #1 | 39 passes, no error | Passes |
| `EKBBF0` | 11/70 CPU #2 | Errors in tests 14, 32, 35, 36, and 40 | Passes, with 2 known errors in test 14 |
| `EKBCD1` | 11/70 cache #1 | Errors (first: cache address registers) | Not run |
| `EKBDE0` | 11/70 cache #2 | Errors (first: parity error abort) | Not run |
| `EKBEE1` | 11/70 memory management | Errors (first: `MMR0` reads `171200` after writing `171000`) | Passes |
| `EKBFD1` | 11/70 Unibus map | Errors (first: cache address registers) | Passes, skipping tests 16, 32–35, and 41–44 (require cache parity) |
| `EKBGC0` | 11/70 power fail | Waits for power failure | Not run |
| `EQKCE1` | 11/70 instruction exerciser | Prompts for input; not run further | Not run |
| `EFPAA0` | FP11-C part 1 | Errors (first: trap to `244` in test 1) | Passes, with 24 known errors |
| `EFPBA1` | FP11-C part 2 | No output in 30 s | Passes, with 14 known errors |
| `CKBAB0`–`CKBDC0` | SXT, SOB, XOR, MARK | No output in 30 s | Passes |
| `CKBEC0` | RTI, RTT | Stops at `HALT` | Passes |
| `CKBIB0` | ASH | Repeats without error | Passes |
| `ZKWAG0` | KW11-L | Error in test 4 (`LKS` monitor bit) | Passes |
| `ZDLDH0` | DL11-W with clock | Not run | Passes |
| `ZDZAG1` | DZ11 | Not run | Passes in maintenance mode |
| `ERHAE1` | RH70 | Not run | Passes, with 30 known errors |
| `ZDLAH0`, `ZKLAE0` | DL11 | Stop at `HALT` | Stop at `HALT` (`ZDLA` expects a DL11-E) |

- Silence from a diagnostic is not a pass; check its listing or switch settings to confirm how it signals pass completion.
- `KFPA`–`KFPC` test the FP11-F rather than the 11/70's FP11-C.
- `EFPA` and `EFPB` exercise FP11-C internal data paths through maintenance mode (microcode breakpoints and internal register readouts), which `kb11-core-soft` does not model. The test harness injects the expected maintenance trap so the diagnostic runs to completion; 36 of the known errors are maintenance-mode tests.
- The remaining 2 FPU errors stem from asynchronous execution timing: on a real KB11/FP11-C, an interrupt can preempt an already-fetched FP instruction, and an FPU trap can arrive one instruction late because the FPU runs concurrently with the CPU. NeoKB11 delivers FPU traps synchronously on the faulting instruction.
- `ZDZA` (`CZDZA`) prompts for address, vector, and mode; its non-maintenance modes require external loopback connectors.
- `ERHA` probes the RP06 and tests RH70 registers, data buffer, and DMA transfers. Eleven known errors involve parity injection, 18 involve write-check failures where real RH70 prefetch leaves subsequent words visible in registers, and 1 inspects the data buffer mid-transfer.
- NeoKB11 matches diagnostic behavior only where guest software can observe or rely on it; cache data paths and parity error injection are non-goals.
- `CKBA`–`CKBE` ring the console bell at the end of each pass and halt on error.
- The 2 known errors in `EKBB` test microcode side effects of an overflowing `DIV`: a KB11 leaves the complement of a negative dividend in the registers and sets `N` and `Z` for `100000 000000 / 1`, whereas the handbook specifies only that the instruction aborts (page 4-31).

## Shared parts

| Component | Scope |
|---|---|
| `front-panel`, `front-panel-window`, `rtl/common/panel/`, `plio` | Machine-independent |
| `unibus-devices` | DZ11, RH11/RH70 with RP06/RP07 disks, UDA50 with RA92/RD53 disks, DEUNA, and tape image handling; each device accepts register offsets, masks, and timestamps without knowing its bus address, interrupt vector, or host architecture |
| `ch11.rs` | Uses no 36-bit words, but depends on `ks10-machine`'s event type and register table |
| `tm03.rs` | KS10-specific (36-bit words and KS10 tape packing formats) |
| `unibus.rs`, `imp.rs` | KS10-specific |
| `engine` | Main loop, operator console, scripts, control socket, and NAT; knows DZ11, otherwise machine-independent |

Each shared device exposes methods for register reads and writes, next scheduled event time, and running due work, leaving time units to the enclosing machine. DMA devices access guest memory through a `Memory` trait that transfers words between a guest address and a sector slice; the machine supplies address translation and word layout (for RH11/RH70, 16-bit vs 18-bit words also determine sector layout). No shared module branches on machine type.

## Directories

`emu/`, `rtl/`, `tb/`, `fpga/`, `spec/`, `docs/`, and `tests/` follow the same three-way split:

| Directory | Contents |
|---|---|
| `common/` | Machine-independent code: `engine` (console, scripts, NAT), front panel, `plio`, and shared Unibus devices (DZ11, RH11/RH70, UDA50, DEUNA, tape images) |
| `pdp10/` | NeoKS10 |
| `pdp11/` | NeoKB11 |

See `AGENTS.md`, "Layout", for the complete inventory. Any change under `common/` requires passing tests for both machines.

## Open points

[`todo.md`](todo.md) lists the proposed work.

1. Undocumented KB11 behaviors where `kb11-core-soft` currently follows SIMH:
   - `JSR` using `SP` as the link register;
   - `SP` value after a faulting pop or `RTI`;
   - behavior of the `T` bit in a trap vector's new PSW;
   - odd-address access to a non-permitted page (currently raises odd-address error before MMU abort);
   - trap push onto an unmapped or read-only kernel stack (currently raises a fatal stack error).

   `RESET` currently clears all bits of `FPS`, whereas the handbook specifies only the error bit and SIMH leaves `FPS` unchanged.
2. Whether any DEC document provides the KB11-C microcode in machine-readable form.
3. Which guest OS image can be redistributed for a public demonstration (requires checking image licenses first).
