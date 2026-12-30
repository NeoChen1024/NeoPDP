# The machine around the processor

State (2026-12-30): `emu/pdp10/ks10-machine` implements all devices of ITS configuration `DB` (RH11/RP06, RH11/TM03, DZ11, CH11, and SSIMP), with host networking and terminal lines in `neoks10` ([`emulator.md`](emulator.md)). `DSDZA` passes; `DSUBA` and `DSRPA` still report known device-model differences ("Open items").

This document describes `emu/pdp10/ks10-machine`: the system configuration, Unibus devices, non-Unibus processor registers, 8080 console model, device timing model, and disk/tape image formats. `ks10-core-soft`, `ks10-core-uop`, and the pipelined PL core all share this crate for memory, devices, and the console. See [`emulator.md`](emulator.md) for the `neoks10` executable.

## Configuration

ITS configuration `DB` specifies **[its]** (`build/pdp10-ks/config.202`, `IFE MCOND DB`):

- A KS10 processor (`KS10P`) with 512 Ki words of memory (`TSYSM==512.`).
- One RH11 disk controller with one drive (RP06, RP07, RM03, or RM80; Step 0 built an RP06).
- One RH11 tape controller with one TM03 formatter (`TM03S`, `NMTCS==1`).
- One 8-line DZ11 terminal multiplexer (`DZ11NB==1`, `NDZTYS==8.`).
- The 8080 console terminal (`NKSTYS==1`).
- A CH11 Chaosnet interface (`CH11P`, address `MYCHAD==177002`).
- A simulated simple IMP (`SSIMP`, an emulator-only interface type).

## Unibus devices

The KS10 uses Unibus adapter 1 (`UBAQ`, disk) and Unibus adapter 3 (`UBAI`, all other devices) **[its]** (`src/system/ksdefs.194`, `UBAQ`, `UBAI`). An I/O address places the adapter number in the left half and the 18-bit Unibus address in the right half.

| Device | Adapter | Base register | Vector | Source **[its]** |
|---|---|---|---|---|
| RH11 disk | 1 | `776700` | `254` | `rh11.defs48`, `%HRCS1`, `PHVEC`; `its.1652`, `UBAQIT` |
| RH11 tape | 3 | `772440` | `224` | `tm03s.defs5`, `%TMBAS`, `%TMVEC`; `its.1652`, `UBAIIT` |
| DZ11 | 3 | `760010` | `340` rx, `344` tx | `config.202`, `DZ0BA`; `its.1652`, `UBAIIT` |
| CH11 | 3 | `764140` | `270`, `230` | `ch11.defs1`, `CAICSR`; `its.1652`, `UBAIIT` |
| IMP (`SSIMP`) | 3 | `767600` | `250` in, `254` out | `lhdh.defs5`, `%LHBAS`, `%LHVEC`; `its.1652`, `UBAIIT` |

`spec/pdp10/devices.toml` defines all register layouts (rendered in [`devices.md`](devices.md)), and `make check` verifies every definition against the ITS sources.

Each Unibus adapter provides **[its]** (`ksdefs.194`, `UBAPAG`, `UBASTA`, `UBAMNT`):

- A 64-entry paging RAM at `763000`–`763077`, mapping Unibus DMA addresses into KS10 physical memory.
- A status register at `763100`, holding PI priority assignments for high requests (BR7/BR6) and low requests (BR5/BR4).
- A maintenance register at `763101`.

**Interrupts.** EPT word `EPTUIT + n` points to adapter `n`'s interrupt vector table **[its]** (`ksdefs.194`, `EPTUIT`), where ITS stores `JSR` instructions at `vector / 4` **[its]** (`its.1652`, macro `UBINT`). The processor polls requesting adapters on the active PI level (WRU cycle), reads the vector from the first responder (vector cycle), and executes the instruction at `table + vector / 4` in executive space **[microcode]** (`inout.50`, `PI10`, `VECINT`). A zero table pointer halts with code `102`.

An I/O access to an unmapped address triggers a page fault with `%PFNXI` set **[its]** (`ksdefs.194`, page fail word). The memory status register sits at I/O address `100000` **[its]** (`ksdefs.194`, `KSECCS`), modeled from EK-OKS10-TM-002 figure 5-30 and the MMC schematics (`memory.rs`, `MemStatus`) **[manual]**:

- Every guest word carries KS10 memory controller check bits ([`memory-word.md`](memory-word.md)). The memory status register, force check bits, `ECC OFF`, corrected data, and uncorrectable bad data match KS10 semantics; all memory traffic routes through `ks10_machine::memory`.
- Memory errors occur only via `mem inject` or guest force-check-bits; `REF ERR` stays 0.
- `POWER FAIL` reads 1 after power-on; `ECC ON` reads 1 after bus `RESET`.
- When no error is latched, the error address reflects the current read.
- The high-level 8080 console reads communication words raw without going through the ECC controller, while its writes pass through the controller.

## Processor registers outside the Unibus

`ksdefs.194` documents these instructions and formats; where it differs from the microcode, the emulator follows the microcode ([`AGENTS.md`](../../AGENTS.md), "Sources of truth"):

- APR flags, PI system, and `APRID` (`RDAPR`, `WRAPR`, `RDPI`, `WRPI`, `APRID`).
- Paging: `WREBR`, `WRUBR`, ITS `DBR1`–`DBR4`, `LPMR`, `SPM`, page fail word, and page table entries.
- Time: `RDTIM` reads a 71-bit counter ticking at 4.1 MHz; `WRINT` loads the interval timer, setting APR flag "interval done" (bit 1.6) on expiry **[its]** (`ksdefs.194`, `RDTIM`, `RDINT`).
- Halt: writes halt code to address `0`, PC to address `1`, and halt status block to address `500` **[its]** (`ksdefs.194`, `RDHSB`, halt codes).
- ITS I/O instructions `IORDI`–`IOWRQ` (`710`–`715`), `IORDBI`–`IOWRBQ` (`720`–`725`), and `BLTBU`/`BLTUB` (`716`, `717`) **[its]** (`ksdefs.194`).

`spec/pdp10/instructions.toml` (rendered in [`instructions.md`](instructions.md)) is the single instruction table, recording the ITS microcode dispatch ROM, AC-field dispatches, and MIDAS/KSDEFS mnemonics. `make check` verifies it against the ITS sources.

## The 8080 console

The KS10 has no physical switch register; an 8080 front-end microprocessor provides a command console **[manual]** (`doc/kshack/consol.24`). The 8080 and ITS communicate through low-memory words **[its]** (`ksdefs.194`, 8080 communication area):

| Word | Name | Use |
|---|---|---|
| `30` | `8SWIT0` | Simulated switch 0 (set by `SH`) |
| `31` | `8KALIV` | Keep-alive and status |
| `32` | `8CTYIN` | Console terminal input |
| `33` | `8CTYOT` | Console terminal output |
| `34`, `35` | `8KLKIN`, `8KLKOT` | KLINIK serial line |
| `36` | `8RHBAS` | Boot RH11 base address |
| `37` | `8QNUM` | Boot unit number |
| `40` | `8BOOTP` | Tape boot format and slave number |

Console terminal handshake **[its]**:

- **Output:** ITS writes `400 + char` to `8CTYOT` and asserts the "KS interrupting 8080" APR flag (`ts3tty.402`, `TTKSDO`), which microcode pulses and immediately clears (`inout.50`, `WRAPR2`). The 8080 checks `8KLKOT` first (discarding it in mode 0 without KLINIK; `hcore.m80`, `NULKL`; `subrtn.m80`, `SETM0`), reads `8CTYOT`, clears it, and asserts the "8080 interrupting KS" APR flag (`hcore.m80`, `CHRRDY`, `TTOCOM`, `POKE10`).
- **Input:** The 8080 writes `400 + char` to `8CTYIN` and asserts "8080 interrupting KS" (APR bit 1.5). ITS reads the character, clears `8CTYIN`, and clears the flag (`its.1652`, `CLKBKS`).
- **Switch 0:** If `8SWIT0` is nonzero, ITS enters DDT and clears the word (`its.1652`, `CLKBKS`).

8080 boot commands **[its]** (`src/kshack/cmds.m80`):

- **`BT` (`BTCMD`):** reads the disk home block and front-end directory, loads the microcode file, loads the pre-boot program at `1000`, writes RH11 base and unit to words `36`–`40` (`PASSSRC`), and starts at `1000`.
- **`MT` (`MTCMD`):** loads microcode from tape file 1, skips to file 2, loads it at `1000`, writes words `36`–`40`, and starts at `1000`.
- **`MB` (`MBCMD`, `MBINT`):** skips microcode load; rewinds, spaces forward over file 1 (expecting and clearing the tape-mark frame count error in `MTARST`), loads one record of file 2 at `1000`, and starts.

Step 0 images match these layouts **[measured]** (2026-11-26, Python inspection):

- `rp0.dsk` has `SIXBIT /HOM/` at word 0 of sectors 1 and 8 (`ksdefs.194`: sector 1, fallback octal 10). Home-block word `103` points to the front-end directory, with nonzero entries 2 (microcode) and 4 (boot program).
- `salv.tape` and `dskdmp.tape` store a 6,144-word (6-block, `88RAM`) microcode file in file 1 and the boot program in file 2.

`ks10-core-soft` and the PL core skip microcode files; `ks10-core-uop` loads them into its CRAM ([`emulator.md`](emulator.md), "The control RAM"). [`console-interface.md`](console-interface.md) catalogs every KS10-visible difference between the high-level console and the real 8080 firmware.

## Device model

- **Time base.** Device events are scheduled in nanoseconds ([`time.md`](time.md)) and fire at the first instruction boundary at or after their timestamp. Device and CTY delays come from the estimates in [`unknowns.md`](unknowns.md) (originally expressed in instructions at 1,000 ns each). `ks10-core-uop` supplies its `time_ns`; `ks10-core-soft` and the PL core advance at 1,000 ns per instruction. `ks10_machine::time` implements `time_ns`, the 4.1 MHz MSEC counter, and their fractional remainders.
- **Timestamp wrapping.** Device timestamps wrap at `2^64` ns alongside `time_ns` ([`pl-core.md`](../../archive/ucode-core/docs/pl-core.md), decision 53) for CTY, RH11, TM03, and CH11 events, while DZ11 timestamps saturate at `u64::MAX`, ensuring no guest can trigger an overflow panic (`2^64` ns is 584 years). `Io::shift_time` clamps when rebasing checkpoints.
- **I/O bus adapter.** `ks10_machine::bus` services I/O cycles for `ks10-core-uop` (and previously the archived microcode core; [`pl-core.md`](../../archive/ucode-core/docs/pl-core.md), decisions 6, 34, and 39). Each response carries a data word and an "asserts I/O LATCH" flag without timing. `bus::read` handles read, WRU, and vector cycles (signaling no response for unmapped addresses); `bus::write` reports whether a controller accepted the write. The memory status register always responds. `ks10-core-soft` calls device handlers directly without this layer.
- **Unibus adapters:** paging RAM, status register PI levels, Unibus init, and mapped DMA.
- **RH11 and RP06:** shared from `emu/common/unibus-devices` (also used as RH70 on NeoKB11), implementing registers, commands, attention, errors, write-check, and IE interrupts. Commands complete after a fixed device-time delay, transferring data on completion. `rh11.rs` maps 18-bit DMA transfers through the UBA paging RAM.
- **RH11 and TM03 (up to 8 TU45 drives):** registers from `tm03s.defs5`, commands used by `nmtape.30` and the 8080 firmware, rewind with `PIP`, frame-count spacing, core-dump and industry-compatible formats, and read-reverse.
- **DZ11:** shared from `emu/common/unibus-devices` (also used by NeoKB11), with silo, transmit scanner, baud/character-length settings, maintenance mode, and rx/tx interrupts. Idle lines schedule no events. ITS configures all 8 lines at 9600 bps, 8N1 (`ts3tty.402`, `DZINIT`; `ttytyp.323`, `MCONDX DB`) **[its]**.
- **CH11:** transmit, receive, loopback, CRC check, and lost-packet counter; an incoming packet waits on the cable while the receiver buffer is full.
- **IMP:** 18-bit halfword DMA interface backed by `SSIMP` (NOP with ITS address and IP datagram messages). The 16-bit ACC LH/DH (`KSIMP`) is not modeled. Without a configured address, it reports "IMP not ready".
- **Host interfaces:** TCP/Telnet/NAT backends for DZ11, CH11, and IMP live in `neoks10` ([`emulator.md`](emulator.md), "DZ11 lines", "Chaosnet", "TCP/IP").
- **Boot sequences:** `BT` executes `DSKSEQ` (`dr.m80`) against the emulated RH11 (`boot::boot_disk_load` encapsulates the disk phase between master reset and start, also used by the archived microcode core's co-simulation; [`pl-core.md`](../../archive/ucode-core/docs/pl-core.md), "Verification"). `MB` executes `MTASEQ` and `QTXFR` on the emulated TM03 (`emu/pdp10/ks10-machine/src/boot.rs`); `MT` first reads the microcode file into CRAM when supported.

**[measured]** 2026-11-27 (`cargo test --release -p ks10-core-soft --test idle` with Step 0 `rp0.dsk`): `BT`, `its`, and `ESC G` at DSKDMP run Salvager, print `DB ITS 1652 IN OPERATION`, start the system job, log in on CTY, and list `SYS;` in ~140 million instructions.

**[measured]** 2026-11-27 (`cargo test --release -p ks10-core-soft --test tape` with Step 0 `rp0.dsk` and adjacent tapes):

- `MB` on drive 2 with `dskdmp.tape` prints `ITS MTBOOT.176`; `ESC G` launches DSKDMP and boots ITS from disk.
- DUMP `LIST` under ITS reads all 16 files of SIMH-written `minsys.tape` through `E-O-T`.
- DUMP writes `SYS; TS PDSET` to a fresh tape; `ICHECK` confirms zero differences vs disk and `LIST` displays the file.
- Comparing all 1,439 data words of that dumped file against `SYSBIN; PDSET BIN` on SIMH's `output.tape` showed 100% agreement (only file headers differed).

## Image formats

- **Disk:** 8 bytes per 36-bit word, little-endian, bits 63:36 zero, 128 words per sector. `rp0.dsk` is 317,132,800 bytes (815 cylinders × 19 tracks × 20 sectors) **[measured]** (2026-11-26, file size and home block) **[its]** (`rp06.defs1`, `NCYLS`, `XCYLS`, `NHEDS`, `NSECS`, `SECBLK`).
- **Tape:** SIMH tape format (32-bit little-endian record length before and after each record; `0` for tape mark). Core-dump format packs 36-bit words at 5 bytes per word (`tools/dasm/README` in the ITS tree); `salv.tape` records are 2,560 bytes (512 words) **[measured]** (2026-11-26).

## Design decisions

1. 2026-11-26: Emulate ITS configuration `DB` from Step 0 ("Configuration") so Step 0 disk and tape images run unmodified.
2. 2026-11-26: Keep Step 0 disk and tape image formats ("Image formats") so images work without conversion.
3. 2026-11-27: Factor UBA, devices, 8080 console words, boot routines, SAV loader, and memory into a dedicated crate (`ks10-machine`) shared by all processors over one I/O interface.

## Open items

- Remaining device-model failures from the second round of DEC diagnostics ([`verification.md`](verification.md), "Second round: memory and device diagnostics"): UBA timeout bit and wrap-around (`DSUBA`), RH11/RP06 register checks (`DSRPA`), followed by bringing `DSTUA`, `DSMMD`, and `DSMMA` to a pass.
