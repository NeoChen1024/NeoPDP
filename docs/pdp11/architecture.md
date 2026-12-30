# NeoKB11: a PDP-11/70

This document is the plan of the second machine, a PDP-11/70, and the state of
its parts. The steps 1 to 11 are done: `neokb11` starts RT-11 and Unix V5 from an RK05, and
2.11BSD from an RP06. All three use its magnetic tapes.
"Decisions" is decided. The steps that are not done are a proposal, and "Open
points" lists what must be decided before the step that needs it.

## Decisions

All are of 2026-12-27, apart from those with another date.

1. The second machine is a PDP-11/70. The layout of its front panel exists
   (`spec/pdp11/panel.toml`).
2. RT-11 is the first system. It needs the smallest machine (see
   [What the first systems need](#what-the-first-systems-need)).
3. All machines stay in one repository. A shared interface changes often while
   the second machine grows. In one repository, one commit changes the
   interface and all its users.
4. The repository has the name NeoPDP. NeoKS10 is the name of the KS10.
5. Disk images of RT-11, Unix and XXDP+ stay local. They are not in the
   repository. A test takes the path of an image from a variable, as with
   `KS10_ITS_DISK`. Without the image, the test prints SKIPPED: a skip is not a
   pass. 2.11BSD has a public installation tape, which `third-party.lock` names. The
   tests install the system from this tape.
6. The name of the machine is NeoKB11: KS10 and KB11 are both names of a
   processor. The crates have the names `kb11-*` and are in `emu/pdp11/`.
7. There is no model of the cache. It always misses, and there is no parity
   error: the error registers and the Hit/Miss register read 0, and the control
   and maintenance registers keep their bits. EKBA writes the control register
   before its first test.
8. The behaviour of a KB11 that no program can need is not copied. The
   comment in the code and a test name each such case.
9. The front panel is a display only ([`front-panel.md`](../common/front-panel.md)). The
   console changes the switches and the two rotary switches.
10. Each instruction takes the same time, 1 µs. A table with the time of each
    instruction also needs a model of the cache, and no system needs it. `--pace normal`
    gives the clock of the host to the line clock only ([Time](#time)).
11. The logic has no part for work of a driver that helps only the hardware of its time. If this
    work costs much time, the installation script changes the driver (2026-12-29).
    `make bsd-boot` tests the distribution without this change.

## The program

`neokb11 [OPTION...] DISK...` runs the machine. The images of the disks go to
the units 0, 1 and so on, and the system starts from unit 0. `neokb11 help`
lists the options. The guest writes to the images; `--ro` protects them.
`neokb11 run CONFIG` takes the images from a file.

- The loop, the operator console, the control socket and the scripts are those of
  `neoks10`: the common crate `engine` ([`engine.md`](../common/engine.md)). [`console.md`](console.md)
  lists the commands.
- `neokb11-panel` shows the front panel of the running machine in a window.
- A disk unit is an RK05 on the RK11, or an RP06 or an RP07 on the RH70. The size of the
  image gives the type, and `type` in the configuration or `--type` of `disk attach` can
  say it. The number of the unit is also the number of the drive, so each number has one
  disk only.
- An image has words of 16 bits, the low byte first, sector after sector. A shorter image
  has words of 0 after its end.
- The TM11 has 8 tape units. `tape N mount FILE` and `[tape.N]` in the configuration give
  them their images, in the format of SIMH. `boot tape` starts the system from the second
  record of a tape, as a DEC boot ROM does; the first record is a label **[emulator]** (SIMH
  87eb7d5e, `pdp11_tm.c`).
- `--cpu pl` takes the core in the PL of the board in place of `kb11-core-soft`
  ([`core.md`](core.md)). The devices are the same.
- The memory has 3840 KiB, the maximum of an 11/70: the Unibus has the last 256 KiB of the addresses. `--memory`
  selects 8 KiB to 3840 KiB.

| Crate | Contents |
|---|---|
| `kb11-core-soft` | The processor with the memory management and the floating point processor. The memory and the devices are behind a trait |
| `kb11-machine` | The memory with the Unibus map, the DL11 and a second one, the KW11-L, the RK11 and the TM11. The common crate `unibus-devices` has the DZ11, the RH70 with its disks, the DEUNA, and the image of a tape |
| `kb11-core-pl` | The driver of the core in the PL ([`core.md`](core.md), "The core and the PS") |
| `kb11-panel` | The table of the lamps |
| `neokb11`, `neokb11-panel` | The program and the window |

Three parts keep a result, so that an instruction does not calculate it again:

- **The relocation** (`mmu.rs`). The first reference to a page looks at its registers. If the
  next reference of the same kind has no other effect, the page gets a window: the physical
  address, and the part of the page that is permitted. A write to a register of the memory
  management closes the windows that depend on it, and an abort closes all. A read or a write
  through a window has a short path (`Cpu::read_any`, `Cpu::write`).
- **The interrupts** (`unibus.rs`). The bus keeps the highest level of the requests. It asks
  the devices again only after an event, an access to a register, an acknowledge or an INIT.
  A build with debug assertions compares the two at each instruction.
- **The traps** (`Cpu::service`). One test finds that nothing waits, which is the usual case.

| Session | Rate **[measured]** (2026-12-30) |
|---|---|
| Unix V5, `session.script`, on the board (one Cortex-A9, 650 MHz) | 2.43 MIPS |
| RT-11, `files.script`, on the board | 2.88 MIPS |
| Unix V5, `kernel.script`, on a PC | 47.6 MIPS |

`spec/pdp11/devices.toml` is the only definition of the device registers. For the DZ11 and
the RH70, it has the place on the bus, and `spec/common/unibus.toml` has the registers.

The RH70 has the address 17776700, the vector 254 and the level 5 **[manual]** (Peripherals
Handbook, page 4-412). Its transfers go directly to the memory with addresses of 22 bits,
and not through the map of the Unibus **[manual]** (RH70 Option Description, chapter 1).

The TM11 has the address 17772520, the vector 224 and the level 5 **[manual]** (Peripherals
Handbook, page 4-513). A TS11 has the same address and vector, so the machine cannot have
both. A tape has no end: EOT is always 0. A read after the last record gives a bad tape
error.

The DZ11 has 8 lines, the address 17760100 and the vectors 300 and 304: those of the first
DZ11 without another device in the floating address space **[manual]** (DZ11 User's Guide,
EK-DZ110-UG-002, 3.1.1). `[dz11]` in the configuration, or the command `dz line N listen`,
lets a Telnet client connect to a line. A line without a client has no carrier. The unit of
the time is an instruction (1 µs), so eight lines that all receive with 9600 bits per second
leave the program 130 instructions for each character. 2.11BSD then loses characters, and it
says so on its console (`silo overflow`).

With `[slip]` in the configuration, the machine has a second DL11. Its address is 17776500,
that of the unit 1 **[manual]** (Peripherals Handbook, page 4-137). Its vectors are 310 and
314. The handbook gives the first floating vectors to a DL11 (page 4-137), but here the DZ11
has them. Without `[slip]`, there is no second DL11. The reason is the `GENERIC` kernel of
2.11BSD, which has a table for one line only. If `/etc/dtab` names a second line and the
machine has it, this kernel stops at its start **[measured]** (2026-12-27).

A character stays on the line until the program reads RBUF. So a program cannot lose one if
it clears DONE without a read. The interrupt routine of 2.11BSD does this after each read.

The DEUNA has the address 17774510 and the vector 120 **[manual]** (DEUNA User's Guide,
EK-DEUNA-UG-001, 2.4.2.1 and 2.4.3.1). Its level is 5, as in the `/etc/dtab` of 2.11BSD. It
is in the machine only with `[deuna]` in the configuration. Three things are not as in the
hardware:

- A frame that finds no receive buffer waits. The next frame is lost only if 32 frames wait.
- There is no T11 processor. The functions for its memory give a function error.
- It sends no message of the maintenance protocol, and it does not answer one.

## The network

2.11BSD has TCP/IP on two interfaces: a serial line, or the DEUNA. For both, the default
address of the guest is 10.0.2.15, and the host is 10.0.2.2. The kernel of the installation
tape has no network. `make bsd-install` makes one that has the drivers of both interfaces
(see [2.11BSD](#211bsd)).

| | `[slip]` | `[deuna]` |
|---|---|---|
| The echo server, in each direction, with `--pace normal` **[measured]** (2026-12-27) | 24 KB/s to 30 KB/s | 217 KB/s to 244 KB/s |

**SLIP.** `[slip]` in the configuration connects the second DL11 to the NAT of the engine
([`engine.md`](../common/engine.md), "The network"). The line has IP datagrams of at most
1006 bytes, with the characters of SLIP (RFC 1055). The time of a character limits the speed:
the line has 9600 bits per second of the time of the guest. These commands connect it:

```
slattach /dev/ttyl1 9600
ifconfig sl0 10.0.2.15 10.0.2.2
route add default 10.0.2.2 1
```

**The DEUNA.** `[deuna]` connects it to an Ethernet with one more station, the gateway to the
NAT. The Ethernet address of the guest is 02:00 and its IP address, so that it is not that of
a real device. The system starts this interface itself: `/etc/rc.conf` has its addresses.

## 2.11BSD

The tests use 2.11BSD at patch level 500. `make references` gets its installation tape, and
`make bsd-install` makes two images of an RP06 in `build/211bsd-install/`. It does this one
time, and it takes some minutes.

| Image | Contents |
|---|---|
| `system.dsk` | The system of the tape, with its `GENERIC` kernel: the TM11, the RK11 and the RH70, and no network |
| `net.dsk` | The same, with a kernel that has the DEUNA, SLIP and the DZ11, with the addresses of the NAT, with a login on each line of the DZ11 (`tty00` to `tty07`), and with `/tmp` on a RAM disk |

`tests/pdp11/211bsd/install.script` does the steps of the manual *Installing and Operating
2.11BSD on the PDP-11* (November 2026, chapter 2), from `boot tape` to `fsck`. The partitions
are those that the manual gives for an RP06. SIMH does the same script from the same tape.
The two disks then have the same files with the same contents **[measured]** (2026-12-27).
Two things are different: the times of the files, and the unused bytes after a name in a
directory.

`kernel.script` takes the configuration `EXAMPLE` of the distribution and changes the devices.
With the overlays that `config` gives, the kernel is too big, so the script moves some files to
other overlays.

The script also changes the driver of the RP06, `sys/pdpuba/xp.c`. If the kernel has more than one
drive, the driver first searches for the sector, and the interrupt at its end starts the transfer.
This lets a real disk turn while another drive works. Here a transfer needs no time for the disk, so
the script removes the search. Then each transfer has one interrupt, not two. The script also removes
three writes to registers for each transfer that then have no use. `xp.c.dist` is the file of the
distribution.

The kernel has the RAM disk of the distribution with 1 MiB, and `/tmp` is on it. The compiler has its temporary files
there. `/etc/rc` makes the file system at each start, so the files do not stay. A build
of the kernel needs at most 223 KiB of it. If the memory is too small, for example with `--memory 1024`, the kernel prints
`ram: nospace`, and `/tmp` is on the root file system. With 1472 KiB and 1600 KiB, the RAM disk leaves too little for the
programs, and the system does not start. So use at most 1280 KiB, or at least 2048 KiB.

The script also writes these files:

- `/etc/dtab` has the second DL11, at the vector 310.
- `/etc/rc.conf` and `/etc/hosts` have the addresses.
- `/etc/rc.conf` also has `RAMSIZE`, the size of the RAM disk in KiB. `/etc/fstab` has its line. `/etc/rc` of the distribution
  gives `mkfs` the arguments of an older version, so the script changes them.
- `/etc/hosts.allow` has the host. The distribution takes no connection from an unknown host.
- `/etc/resolv.conf` becomes `/etc/resolv.conf.dist`. It names public name servers, and
  a server of 2.11BSD can ask them for the name of a client. The tests do not use an outside
  network. To use names of the Internet, rename it back.

The boot program needs a unit 0, also if the system is on unit 1: without one, it does not
start the kernel **[measured]** (2026-12-27).

## Time

- An instruction takes 1 µs. This is a choice, and not a measurement of a KB11. It is near
  the real machine: the build of a Unix kernel has 2.08 memory cycles for each instruction
  **[measured]** (2026-12-27), and the effective cycle of an average program is 0.41 µs
  **[manual]** (Processor Handbook, 1977-78, page C-6). That is 0.85 µs, without the work
  inside of the processor and the floating point **[estimate]**.
- The time of the devices is a count of these units. The console terminal has 9600 bits
  per second.
- A function of the RK11 takes 0.1 ms, which is much less than on an RK05. The interrupt
  then comes before a program waits for it. Unix V5 looks for a process to run, and then it
  does a WAIT. If the interrupt comes between the two, the process waits for the next tick
  of the clock. With 0.5 ms, that was so for most transfers: a build of the kernel with
  `--pace normal` took 48.7 s, and with each of seven other times from 0.02 ms to 11 ms, it
  took 13 s to 14 s **[measured]** (2026-12-27).
- A command of the RH70 takes 0.1 ms too. 2.11BSD does not depend on this time: with six
  times from 0.02 ms to 11 ms, the C compiler took 1.8 s to 2.1 s for the same file with
  `--pace normal` **[measured]** (2026-12-27).
- A function of the TM11 takes 0.1 ms, and a rewind 1 ms more.

| `--pace` | Speed | The line clock | The same script gives the same run |
|---|---|---|---|
| `normal`, the default with a terminal or a socket | All of the host | The clock of the host | No |
| `realtime` | A million instructions a second | The count of the instructions; the program waits for the clock of the host | Yes |
| `fast`, the default with `--script` or `--replay` | All of the host | The count of the instructions, so it is too fast | Yes |

With `normal`, only the line clock follows the host. The other devices still count
instructions. A driver thus sees the same number of instructions for each character and
each transfer, and the terminal is faster than 9600 bits per second. After a stop of the
host, the lost ticks come back one at a time. The time in which the processor is halted
gives no ticks.

**The program waits.** Unix waits with a WAIT, which ends at the next event of a device.
RT-11 waits in a loop of 113 instructions. If one pass of a loop leaves the processor and
the memory as they were, and it does nothing with a device, the next passes do the same.
`Machine::step_idle` then does them at once, up to the next event. `--no-idle` does each
instruction. Both give the same state, and the scripts of the systems ([Tests](#tests))
compare them. A look for such a loop costs time, so the pauses between the looks become longer while the
program works. A tick of the host makes them short again only if the last look found a loop.
With `normal`, the host sleeps while the program waits: at the prompt, RT-11 takes
2 % of a processor of the host, and Unix V5 less than 1 % **[measured]** (2026-12-27).

## Front panel

`panel address` and `panel data` turn the two rotary switches. The lamps are
those of the handbook (chapter 11) **[manual]**:

- ADDRESS has the address of the last bus cycle, and DATA its data. If a virtual
  address is selected, ADDRESS has 16 bits.
- After a HALT and in a WAIT, ADDRESS has the address of the next instruction, and
  DATA has R0. The handbook gives this for the HALT (page 4-79). EKBB asks the
  operator to compare the same for the WAIT.
- After `mem examine` and `mem deposit`, the lamps show that access.
- There is no microprogram, so µADRS FPP/CPU shows 0. PAUSE and the two parity
  lamps are always off.
- MASTER is on if the last cycle went to the I/O page.

The areas over the console and below it have lamps that the 11/70 does not have:

| Lamps | What they show |
|---|---|
| PROCESSOR STATUS | The PS without the two modes: the second register set, the priority, T, N, Z, V, C |
| PREV MODE | The previous mode |
| SPLIT I-D | The modes that have a D space |
| BUS REQUEST | The highest level at which a device requests an interrupt |
| FP11 | The next instruction is one of the floating point. With the core in the PL: the floating point has one |
| WAIT | The processor waits for an interrupt |
| RP06 RP07 DISK, RK05 DISK, TAPE | A drive does a command; a tape rewinds |
| TERMINAL LINES, SLIP, ETHERNET | Characters, datagrams or frames |
| INSTRUCTION WINDOW | The places in the window of the core: a lamp is on from its number on |
| RETIRED | One or two instructions end in a clock. The brightness of the two lamps together is the number of instructions in each clock |
| UNITS | The two ALUs, a load, a store, the two units for MUL, DIV and ASH, the floating point, an access to a register of a device |
| MISS | A line of the instructions or of the data comes from the memory |

The last four are from the core in the PL ([`core.md`](core.md)). With the software processor, they are off.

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
- MASSBUS, DZ11 and RP06 are not necessary for these systems.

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
   - *DZ11 User's Guide* (`EK-DZ110-UG-002`), *DEUNA User's Guide* (`EK-DEUNA-UG-001`).
   - *PDP-11 Peripherals Handbook*, 1976: DL11 (page 4-131), KW11-L (page 4-332),
     RK11-D (page 4-433), RJP04 (page 4-384), TM11 (page 4-501).
   - The *RH70 Option Description* (`CSS-MO-F-5.2-27`), the *RP05/RP06 Maintenance Manual*
     (`EK-RP056-MM-01`) and the *RP07 Service Manual* (`ER-ORP07-SV`).
4. The systems: RT-11, Unix and 2.11BSD show what a system expects. The disk of Unix V5
   and the tape of 2.11BSD have the source of their kernels.
5. Other emulators, first SIMH. They find cases to examine. Their agreement
   does not decide a case.

The first four documents are in
<https://bitsavers.trailing-edge.com/pdf/dec/pdp11/1170/>, the general handbooks in
<https://bitsavers.trailing-edge.com/pdf/dec/pdp11/handbooks/>, and the documents of the
Massbus in <https://bitsavers.org/pdf/dec/unibus/RH70/>,
<https://bitsavers.org/pdf/dec/disc/rp04_rp05_rp06/> and
<https://bitsavers.org/pdf/dec/disc/rp07/>.

Appendix B is the start of an `impldef` table for the PDP-11, as
`spec/pdp10/impldef.toml` is for the KS10.

## Tests

The method is that of the KS10 ([`verification.md`](../pdp10/verification.md)): the
diagnostics, a differential run against another implementation, and the boot of
a system by a script.

| Command | Test |
|---|---|
| `make diag-pdp11` | The diagnostics of the processor, the memory management, the Unibus map, the floating point, the clock, the serial line, the DZ11 and the RH70 on `kb11-machine`, from a local XXDP+ RL01 image |
| `make rt11-boot` | RT-11SJ V04.00C on `neokb11`: Dungeon by a script, work with files, and a tape |
| `make unix-boot` | Unix V5 on `neokb11`, by scripts: the assembler, a sort, the editor and the clock; BASIC with floating point; a build of the Unix kernel, which then starts; a kernel with the TM11, and a `tp` tape |
| `make bsd-install` | 2.11BSD from its installation tape on a new RP06, by a script, and then a kernel with a network |
| `make bsd-boot` | 2.11BSD on `neokb11`, by a script: the C compiler, a new RP07 with a file system, and two tapes. The machine then starts from the first one |
| `make bsd-lines` | A Telnet client on each of the 8 lines of the DZ11 logs in to 2.11BSD, with `--pace normal`. All of them send a text at the same time, get its echo, and get it back from a file. A client that goes away ends its session |
| `make bsd-net` | TCP/IP of 2.11BSD on the SLIP line and on the DEUNA, with `--pace normal`: FINGER, the echo server, TELNET and FTP from the host, and TELNET to the host |
| `make oracle-pdp11` | Gets SIMH from the network at the commit of `oracle/simh-pdp11.pin` and builds it with a trace hook |
| `make check-oracle-pdp11` | Random programs on `kb11-core-soft` and on that SIMH (part of `make check`). Three quarters of them start with random pages, and one half has floating point instructions. It compares the PC, the PS, the registers, the CPU error register, the registers of the memory management and of the floating point processor, and all writes before each instruction |

If the two differ and a DEC document or a diagnostic decides against SIMH, the
difference is in a list in `tests/oracle.rs`, and it ends the comparison of
that program. Such a rule can also hide an error of `kb11-core-soft`. This
occurred one time: EKBB found it. Thus `tests/differences.rs`,
`tests/mmu.rs` and `tests/fpp.rs` test this side of each difference.

`make rt11-boot` compares the disk. RT-11 copies, assembles, links, deletes and
squeezes files. The same commands on SIMH change the same blocks to the same
contents. The hash in `tests/pdp11/rt11/files.sha256` comes from the disk of SIMH
**[measured]** (2026-12-27).

- The hash does not include `SWAP.SYS`. RT-11 waits for the disk in a loop of two
  instructions, and `SWAP.SYS` keeps the address at which the interrupt came. This
  address depends on the time of the disk.
- The XXDP+ images that are here have no diagnostic of the RK11. The tests in
  `kb11-machine/tests/rk11.rs` get their values from the Peripherals Handbook. The same is
  true of the TM11 and `tm11.rs`.

`make unix-boot` compares numbers: the checksum of an assembled file, the number of
the different words in the kernel sources, the results of a BASIC program, and the
checksums of a kernel that the C compiler makes from its sources. They come from the
same work on SIMH **[measured]** (2026-12-27). The C compiler of Unix V5 needs the
floating point processor. Without it, the compiler stops with "Fatal error in
/lib/c0", on SIMH also.

`make bsd-boot` also compares numbers with the same commands on SIMH **[measured]**
(2026-12-27): the checksum and the sizes of a program that the C compiler makes, the
checksum of the sources of `/usr/src/bin` and of their copy on the RP07, and the files and
blocks that `fsck` finds there.

**The tapes.** The hash of a tape comes from the tape that the same commands write on SIMH
**[measured]** (2026-12-27): the `tp` tape of Unix V5, and the first tape of 2.11BSD with a
boot program, a file and a `tar` archive. Two kinds of bytes are not the same as on SIMH,
and no hash has them:

- After a record with an odd number of bytes, the image has one more byte. SIMH writes an
  old byte of its buffer there, and NeoKB11 writes 0.
- A label of RT-11 has 80 characters in a record of 512 bytes. The rest is what was in the
  memory. RT-11 compares the files itself.

**SIMH does not pass all the 11/70 diagnostics.** Thus a difference from SIMH is a
case to examine, and not always an error. The table is the baseline
**[measured]** (2026-12-27, SIMH 87eb7d5e, 11/70 with 1 MiB, 30 s to 85 s for each
program). The titles come from the XXDP+ diagnostic index
(`AH-FG66P-MC`, June 1992) **[manual]**.

| Program | Title | SIMH | NeoKB11 |
|---|---|---|---|
| `EKBAD0` | 11/70 CPU #1 | 39 passes, no error | Passes |
| `EKBBF0` | 11/70 CPU #2 | Errors in the tests 14, 32, 35, 36 and 40 | Passes, with two known errors in test 14 |
| `EKBCD1` | 11/70 cache #1 | Errors. The first: the cache address registers | Not run |
| `EKBDE0` | 11/70 cache #2 | Errors. The first: the abort of a parity error | Not run |
| `EKBEE1` | 11/70 memory management | Errors. The first: `MMR0` reads 171200 after a write of 171000 | Passes |
| `EKBFD1` | 11/70 Unibus map | Errors. The first: the cache address registers | Passes, without the tests 16, 32 to 35 and 41 to 44. They need the parity of the cache |
| `EKBGC0` | 11/70 power fail | Waits for a power failure | Not run |
| `EQKCE1` | 11/70 instruction exerciser | Waits for a character. Not run further | Not run |
| `EFPAA0` | FP11-C part 1 | Errors. The first: a trap to 244 in test 1 | Passes, with 24 known errors |
| `EFPBA1` | FP11-C part 2 | No message in 30 s | Passes, with 14 known errors |
| `CKBAB0` to `CKBDC0` | SXT, SOB, XOR, MARK | No message in 30 s | Passes |
| `CKBEC0` | RTI, RTT | Stops at a HALT | Passes |
| `CKBIB0` | ASH | Repeats without an error | Passes |
| `ZKWAG0` | KW11-L | Error in test 4: the monitor bit of `LKS` | Passes |
| `ZDLDH0` | DL11-W, with the clock | Not run | Passes |
| `ZDZAG1` | DZ11 | Not run | Passes in the maintenance mode |
| `ERHAE1` | RH70 | Not run | Passes, with 30 known errors |
| `ZDLAH0`, `ZKLAE0` | DL11 | Stop at a HALT | Stop at a HALT. `ZDLA` finds no DL11-E |

- A diagnostic without a message is not a pass. Its listing or its switch
  settings must show how it reports the end of a pass.
- `KFPA` to `KFPC` test the FP11-F, which is not the floating point of the 11/70.
- `EFPA` and `EFPB` test the data paths of the FP11-C with its maintenance mode: a
  trap at an address of the microprogram, and instructions that show an internal
  register. `kb11-core-soft` has no model of these. The test program gives the trap, so
  that the diagnostics get to their end. 36 of the known errors are in such tests.
- The other 2 known errors come from the time. In a KB11, an interrupt can come before a
  floating point instruction that the processor already fetched. The trap of the FP11-C
  can come one instruction later, because it works at the same time as the processor.
  Here the trap comes directly after its instruction.
- `ZDZA` (`CZDZA`) asks for the address, the vector and the mode. Its other modes need a test
  connector on the lines.
- `ERHA` finds the RP06 and tests the registers of the RH70, its data buffer and its
  transfers. 11 of the known errors are in tests that make parity errors. 18 are in tests
  in which a write check finds an error: an RH70 then already has the next words from the
  memory, and its registers show that. One test looks into the data buffer during a
  transfer.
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
| 2. Done | DL11, KW11-L, RK11 and a small program with a console and scripts | RT-11 starts from the RK05, and a script plays Dungeon. The disk after work with files is that of SIMH. `neokb11-panel` writes a picture of the lamps **[measured]** (2026-12-27) |
| 3. Done | The division of the directories, and the name NeoPDP | All tests of both machines pass. Only paths change in the generated files |
| 4. Done | Memory management and the Unibus map | `EKBE`, and the parts of `EKBF` that apply; Unix V5 to a shell. 80000 random programs with 1.6 million instructions agree with SIMH, apart from the listed differences **[measured]** (2026-12-27) |
| 5. Done | The FP11-C | The parts of `EFPA` and `EFPB` that apply; the kernel of Unix V5, built on Unix V5, has the checksums of the same build on SIMH, and it starts. 120000 random programs with 2.1 million instructions agree with SIMH, apart from the listed differences **[measured]** (2026-12-27) |
| 6. Done | One DZ11 for both machines, in `emu/common/unibus-devices` | `CZDZA` on the 11/70 and `DSDZA` on the KS10, both without an error; a terminal logs in to ITS on a line of the DZ11 **[measured]** (2026-12-27) |
| 7. Done | One engine and one console for both machines, in `emu/common/engine` ([`engine.md`](../common/engine.md)) | Records of the earlier `neoks10` replay to the same state. The sessions of RT-11 and Unix V5 print the same as before, and a replay of each one ends in the same state. The echo test of `CZDZA` works through Telnet **[measured]** (2026-12-27) |
| 8. Done | One controller RH11 or RH70 with RP06 and RP07 disks for both machines, in `emu/common/unibus-devices` | `ERHA` with the known errors; 2.11BSD to multi-user, with the numbers of the same work on SIMH. On the KS10, all tests of the disk pass as before **[measured]** (2026-12-27) |
| 9. Done | The TM11 with TU10 tapes. The image of a tape is a common part, which the TM03 of the KS10 uses too | RT-11, Unix V5 and 2.11BSD write tapes and read them, with the hashes from SIMH; 2.11BSD starts from its own boot tape **[measured]** (2026-12-27) |

| 10. Done | TCP/IP on a serial line (SLIP). The NAT of the KS10 is now a part of the engine | 2.11BSD and the host connect to each other in both directions **[measured]** (2026-12-27) |

| 11. Done | The DEUNA, in `emu/common/unibus-devices`, with a gateway to the NAT | 2.11BSD builds a kernel with the driver of the DEUNA, and has the same connections as on the line **[measured]** (2026-12-27). There is no diagnostic of the DEUNA on the local XXDP+ images |

The core in the PL is separate work. [`core.md`](core.md) has its design and its steps, and
[`perf-model.md`](perf-model.md) the estimates of its speed. [`benchmarks.md`](benchmarks.md) has the benchmarks.

Steps 6 and 7 come late on purpose: an interface with one user is a guess. The
second layout of the front panel showed this: it found a width that was fixed
for the KS10.

## Shared parts

| Part | State |
|---|---|
| `front-panel`, `front-panel-window`, `rtl/common/panel/`, `plio` | Know no machine |
| `unibus-devices` | The DZ11, the RH11 or RH70 with its disks, the DEUNA, and the image of a tape. A device gets offsets, masks and times, and it knows no address, vector or machine |
| `ch11.rs` | Uses no 36-bit word. It uses the event type and the register table of `ks10-machine` |
| `tm03.rs` | Uses 36-bit words in the transfer and in the data formats |
| `unibus.rs`, `imp.rs` | Parts of the KS10. They stay with it |
| `engine` | The loop, the console, the scripts, the control socket. It knows the DZ11, and no machine |

A shared device has functions for a read and a write of a register, for the time of its
next work, and for the work that is due. The unit of the time is a choice of the machine.
A device with transfers also gets the memory, through the trait `Memory`: it moves a number
of words between an address and a part of a sector. The machine has the map of the
addresses and the form of the words. For the RH11, the words have 16 or 18 bits, and that
also gives the number of the sectors. A shared part does not test which machine it is in.

## Directories

`emu/`, `rtl/`, `tb/`, `fpga/`, `spec/`, `docs/` and `tests/` have the same division:

| Part | Contents |
|---|---|
| `common/` | What knows no machine: the engine with the console and the NAT, the front panel, `plio`, the DZ11, the RH11 and the RH70, the image of a tape |
| `pdp10/` | NeoKS10 |
| `pdp11/` | NeoKB11 |

`AGENTS.md`, "Layout", has the details. If a common part changes, the tests of both
machines must pass.

## Open points

1. What the KB11 does in the cases that no document gives, and in which this
   processor does the same as SIMH:
   - a JSR with the SP as the link register;
   - the SP after a pop or an RTI that has an error;
   - the T bit in the PS of a trap vector;
   - an odd address in a page that is not permitted: the odd address error comes
     first;
   - a push of a trap on a kernel stack that is not permitted: it is a fatal stack
     error.

   `RESET` clears all bits of the FPS here. The handbook gives only the error bit, and
   SIMH does not change the FPS.
2. If a DEC document gives the microcode of the KB11-C in a form that a program
   can read.
3. Which system a public demonstration can use. The licence of each image must
   be read first.
