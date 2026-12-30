# The console and the KS10

Daily operation uses a high-level console: the `neoks10` operator console combined with the console communication words and boot routines in `emu/pdp10/ks10-machine` (`console.rs`, `boot.rs`). It does not emulate the DEC 8080 firmware. The 8080 CSL board model (`emu/pdp10/ks10-csl`) runs the real DEC console program only for testing against `ks10-core-uop` ([`architecture.md`](architecture.md)).

Design decision 2026-11-28: keep the simplified behaviors listed below in the high-level console across all daily-use processors (`ks10-core-soft`, `ks10-core-uop` under `neoks10`, and the pipelined PL core). Guest operating systems are unlikely to depend on exact 8080 firmware timing or side effects; exact firmware behavior is verified separately in `emu/pdp10/ks10-csl` ([`csl-model.md`](csl-model.md)).

For the pipelined core in the PL, the PS handles these console effects directly in shared guest memory while the core is stopped ([`core.md`](core.md), "Step P6"). For the archived microcode core, see [`pl-core.md`](../../archive/ucode-core/docs/pl-core.md), "Interface to `neoks10`".

The tables below list every console effect visible to the KS10, its source in the 8080 firmware, and the high-level console behavior:

- **same**: identical observable effect;
- **simpler**: simplified effect (explained in the row);
- **not done**: omitted (reason given in the row).

Rows marked **simpler** and **not done** are intentional divergences.

Citations refer to `src/kshack/*.m80` in the ITS tree, version `KS10 CSL.V4.2` (`hcore.m80`, `INIMS`) **[its]**. Addresses and values are octal, with DEC bit numbering. See [`machine.md`](machine.md), "The 8080 console", for the low-memory communication words (`30`–`40`).

## Boot from the disk

| Effect | 8080 source | High-level console |
|---|---|---|
| Home block: cylinder 0, sector 1 (else sector 10); word 0 must be `SIXBIT /HOM/` | `cmds.m80`, `FILEINIT`, `CHKHOM` | same (`boot.rs`, `boot_disk`) |
| Word 103 of the home block points to the front-end directory page | `cmds.m80`, `GOODPK` | same |
| First page of monitor pre-boot (directory entry 4) loads at `1000` | `cmds.m80`, `LBINT`, `FILEINIT`; pointer format in `BLKRDR` | same |
| Diagnostic pre-boot (entry 6) for `BT n` and `LB n` | `cmds.m80`, `BTCHOICE`, `LBCMD` | same (`boot_disk_with`, `boot disk --diag`) |
| `LB`: pre-boot without reloading microcode | `cmds.m80`, `LBCMD` | same (`boot disk --keep-microcode`) |
| `B2` (entry 12) and `FI` (entry 22) | `cmds.m80`, `B2CMD`, `FICMD` | not done |
| Channel program: UBA map word `763001` set to `140001`; RH11 and RP06 registers written in list order | `dr.m80`, `DSKSEQ`, `QXFR` | same |
| Microcode (directory entry 2, 3 memory words per CRAM word) loaded via registers `204`, `205`, `210`, and `103`–`113` | `cmds.m80`, `MICROP`, `DMEM2CR`, `MEM2CR`, `CADWR`, `WFUNC` | `ks10-core-uop`: loads the same pages through memory `1000`–`1777` into CRAM (`Machine::load_cram`) without diagnostic writes; rejects an all-zero file (`BootError::NoMicrocode`) instead of loading it. `ks10-core-soft` and PL core: not done (no CRAM) |
| Master reset: issued in each `FILEINIT` and again in `BT.GO` (`SM1`) after DMA transfers, leaving the final bus `RESET` after the last transfer | `cmds.m80`, `FILEINIT`, `BT.GO`, `SM1`; `hcore.m80`, `MRCMD`, `MRINT` | simpler: one reset before the transfers. If bus `RESET` clears UBA paging RAM, the 8080 leaves map entry 1 clear while the high-level console leaves it set ([`unknowns.md`](unknowns.md)) |
| Word 36: RH11 base with adapter number (`1,,776700`) | `cmds.m80`, `PASSSRC`; `ksdefs`, `8RHBAS` | same |
| Word 37: disk unit | `cmds.m80`, `PASSSRC`; `ksdefs`, `8QNUM` | same |
| Word 40: `DEN.SLV` (`0,,002000` by default, even on disk boot) | `cmds.m80`, `PASSSRC`; `ksdefs`, `8BOOTP` | simpler: 0 on disk boot (only `MTBOOT` reads word 40, `mtboot.177`, `MTHAK`) |

## Boot from the tape

| Effect | 8080 source | High-level console |
|---|---|---|
| Channel program: UBA map word set to `040001`; `TC` set to `DEN.SLV`; rewind | `dr.m80`, `MTASEQ`, `QTXFR` | same |
| First tape file (microcode) loaded into CRAM: records up to 512 words per page; frame count error non-fatal | `cmds.m80`, `MTCMD`, `MEM2CR`, `TAPDEV`, `NONFATAL` | `ks10-core-uop`: same (`read_microcode_tape`), rejecting an all-zero file as on disk. `ks10-core-soft` and PL core: not done. `MB` (`boot tape --keep-microcode`) skips it |
| Space forward over the first file; expected frame count error cleared | `cmds.m80`, `MBINT`; `dr.m80`, `MTARST` | same |
| One record of the second file loaded at `1000` | `cmds.m80`, `MBINT` | same |
| Words 36, 37, and 40: `3,,772440`, formatter, `DEN.SLV` | `cmds.m80`, `PASSSRC` | same for formatter 0 (`boot.rs`, `boot_tape`) |

## Start, halt and continue

| Effect | 8080 source | High-level console |
|---|---|---|
| Microcode start: registers `204 ← 5` and `100 ← 200`, word 0 `← 777777,,777777`, load CRAM address, start clock, wait for `HALT LOOP` | `cmds.m80`, `SMCMD`, `SM1`; `hcore.m80`, `MRINT` | `ks10-core-uop`: same at the signal level (`console_reset`). `ks10-core-soft` and PL core: not done (no microcode) |
| Post-boot enables: register `100 ← 174` (cache, 1 ms clock, parity), `205 ← 20` (`TRAP EN`) | `cmds.m80`, `BT.GO1`; `condef.m80`, `DEFLTE`, `TRPDEF` | `ks10-core-uop`: same, omitting parity enables |
| `ST`: clears words 31, 32, and 33 | `cmds.m80`, `STINT` | not done: fresh memory already holds 0; rebooting over a running image leaves old values |
| `ST`: executes `JRST` to start address from console instruction register (`I/O DATA CYCLE`, `EXECUTE` + `CONTINUE`, then `RUN` + `CONTINUE`) | `cmds.m80`, `EXINT`, `COCMD` | `ks10-core-uop`: same (`console_start`). `ks10-core-soft` and PL core: simpler, sets PC directly |
| `ST` and `CO`: writes word 31 with start code in bits 28–35 (1 keep-alive, 2 forced reload, 4 power fail, 10 auto-boot), `TRAP EN` in bit 12, maintenance mode in bit 13, enables in bits 6–11 | `cmds.m80`, `COCMD`; `hcore.m80`, `SETUSE`, `WRD31` | not done: ITS and DSKDMP ignore word 31; the diagnostic monitor reads bit 13 only (KLAD sources, `SUBSMT.MAC`, `$80MM`) **[manual]** |
| Halt reporting: reads words 0 and 1, prints `%HLTD/` and `PC/`; does not read the halt status block | `cmds.m80`, `HLTCM`, `SMVER`, `PCCOM` | simpler: `neoks10` formats halt code and PC in its own style |
| `HA`: writes `0` to register `212`; microcode writes halt code 2, PC, and halt status block | `cmds.m80`, `HACMD` | not done: `cpu halt` pauses at an instruction boundary without writing memory |
| `CO`: writes word 31, then `212 ← 5` | `cmds.m80`, `COCMD` | simpler: `cpu continue` resumes without writing word 31 |
| Power-on auto-boot: checks memory status register, waits for console input or `BOOT` switch, then boots | `hcore.m80`, `PWRCHK`, `SYSUP`, `BTAUT`, `PWR.FAIL` | not done: `neoks10` boots from CLI or config file (note: `SYSUP` code and comment disagree on the power-fail bit polarity) |

## Memory and I/O

| Effect | 8080 source | High-level console |
|---|---|---|
| `EM` and `DM`: physical bus cycle, allowed while CPU is running | `cmds.m80`, `EMCMD`, `DMINT` | simpler: `mem deposit` requires `cpu halt`; `mem examine` also supports virtual addresses |
| `EI` and `DI`: I/O bus cycle | `cmds.m80`, `EICMD`, `DICMD` | not done at operator console |
| `LC`, `DC`, `SM`, and other CRAM commands | `cmds.m80` | simpler: `microcode load` loads full CRAM and starts microcode (`ks10-core-uop` only; [`emulator.md`](emulator.md), "The control RAM") |
| `SI` | `cmds.m80`, `SICMD` | `ks10-core-uop`: same via `cpu step` in halt loop ([`emulator.md`](emulator.md), "Program structure") |
| `EX` and `MR` | `cmds.m80`, `EXCMD`; `hcore.m80`, `MRCMD` | not done at operator console |

## The console terminal

| Effect | 8080 source | High-level console |
|---|---|---|
| Input: writes `400 + char` to word 32, then pulses register `116 ← 1` twice without checking if word 32 was consumed (unconsumed bytes are overwritten) | `hcore.m80`, `TENCHR`, `INTCH` | simpler: queues input until the KS10 clears word 32 and waits `INPUT_GAP` instructions (`console.rs`, `poll`; [`emulator.md`](emulator.md), "Input without loss") |
| Input: strips bit 7 (parity) | `hcore.m80`, `INTCH` | not done: passes bytes unchanged (normal terminals send 7-bit ASCII; `cty send \xHH` can set bit 7) |
| Output: KS10 writes `400 + char` to word 33 and sets APR flag 2.2; 8080 checks word 35 then word 33 (byte 20–27 must be 1), waits for UART, clears word 33, sets APR flag 1.5 | `hcore.m80`, `LIVE10`, `CHRRDY`, `TTOCOM`, `POKE10`; `ksdefs`, `80INT` | same words and flags; simpler timing (`OUTPUT_DELAY` instructions, `console.rs`) |
| User mode: 8080 services word 33 and checks word 31 only in user mode; halt or `Ctrl-\` exits user mode | `hcore.m80`, `N4`, `LIVE10`, `USER`, `END.USR`, `CLRUSE` | simpler: no separate user mode; word 33 is always serviced. Both `Ctrl-\` and `Ctrl-]` enter the operator prompt ([`emulator.md`](emulator.md), decision 3) |

## Keep-alive and KLINIK

| Effect | 8080 source | High-level console |
|---|---|---|
| Keep-alive: if word 31 bit 5 is set and bits 20–27 stay static for 35 (decimal) checks, prints `?KA`, halts, executes word 71, and continues with start code 1 | `hcore.m80`, `CHKKA`, `DIEING`; `condef.m80`, `KPAINI`, `KATIMX` | not done: ITS never uses word 31 (`8KALIV` is defined in `ksdefs` with no other reference in `src/system` or `src/kshack`) |
| Forced reload: word 31 bit 4 prints `?FRC`, loads monitor pre-boot, and starts at `1000` | `hcore.m80`, `FRELOAD` | not done (same reason) |
| KLINIK: word 34 accepts input (`400 + char`) and status codes `001000` (active) and `001400` (carrier loss); word 35 holds output | `hcore.m80`, `CHRRDY`, `NULKL`, `KL3435`; `subrtn.m80`, `WRD34` | simpler: mode 0 only; writes to word 35 are discarded and word 34 is never written |
| Word 30: `SH` writes `0,,776700`, causing ITS to enter DDT | `cmds.m80`, `SHCMD`; `its.1652`, `CLKBKS` | not done |

## Comparison

This section defines the planned verification test (design decision 2026-11-28) using the CSL board model (`emu/pdp10/ks10-csl`, [`csl-model.md`](csl-model.md)) running the real DEC 8080 firmware against `ks10-core-uop`.

State (2026-12-30): `ks10-csl` boots ITS with the DEC 8080 firmware, but the recorded-effects trace and automated comparison test are not yet implemented.

- Run each console operation (power-on, microcode load, disk boot, tape boot, halt, continue, examine, deposit, CTY input/output, keep-alive) on `ks10-csl` + `ks10-core-uop` and record all KS10-visible effects:
  - memory writes and addresses;
  - sequence of console register writes;
  - boot parameters in words 31 and 36–40;
  - CTY words and paired APR flags;
  - post-halt reads and printed messages.
- Store these recordings under `tests/` as independent expected values (never generated from the high-level console).
- Test the high-level console against the recordings, excluding only the rows explicitly marked **simpler** or **not done** above.
- Test `ks10-csl` against the full recordings including the **simpler** and **not done** rows.
- Because the tables above cite firmware V4.2 while `V5-2.NOT` notes changes in `CHRRDY`, `TTOCOM`, and KLINIK, check each affected row against V5.2 before freezing expected data and log any conflict in [`discrepancies.md`](discrepancies.md).
