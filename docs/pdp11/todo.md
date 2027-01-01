# NeoKB11: TODO

Open ideas to try next. Remove an item when it is completed (document the result
in the relevant doc) or rejected.

## 2.11BSD & Ports

- **`iperf1nh` in [2.11BSD-Ports](https://github.com/NeoChen1024/2.11BSD-Ports):**
  Build it natively in 2.11BSD; so far it is only cross-built.
- **A later tape for ports:** Ship `kb11cc` on the installation tape, and add the
  standard pieces that ports miss: `stddef.h`, `stdbool.h`, `memmove`, `atexit`,
  `strtod`, and `bsearch` in `libc`; `_Bool` and designated initializers in `kb11cc`.
- **NEOKB11 kernel overlays & LTO:** Reorganize `Make.nsunix` to move cold
  TTY/swap/prot objects out of `BASE` (`tty.o` alone in one overlay for `kb11cc`),
  promote `trap`, `sys_generic`, `sys_pipe`, `vfs_vnops`, `ufs_syscalls`,
  `ufs_syscalls2`, `kern_sig2`, and `ufs_disksubr` into `BASE`, group
  `kern_exec`/`fork`/`exit`/`vm_text` and `uipc_syscalls`/`kern_time` into shared
  overlays, and build the shipped `NEOKB11` kernel with `kb11cc -O -lto`.
- **Kernel hot paths:** Profile and optimize `fmove` and overlay switching
  (`ovhndlr`) without weakening any MMU/PDR checks.
- **`libc`:** Evaluate optimizing `offtime` (13% of `ls -lR`), and decide
  whether `malloc` needs smaller-than-1 KiB `sbrk` retries or heap shrinking.
- **`libtmpmem`:** Build a portable C89 paged-memory library only when a
  toolchain pass or port actually hits the 64 KiB data limit.

- **Report upstream:** Prepare the fixes of faults in the official 2.11BSD for its
  maintainer: inode numbers in the name cache, `malloc`, and network interrupts.

## DEUNA network performance

- **Baseline measurements (`iperf1nh`):** Measure small-packet RTT, one-way TCP
  TX/RX (4 KiB vs 8 KiB socket buffers), and one-way UDP on both
  `kb11-core-soft` and the PL core.
- **`engine` loop (`run.rs`, `processor.rs`):** Wake early from `Engine::wait()`
  when a network frame makes the machine non-idle; exit `step_idle()` early when
  `deuna.output` becomes non-empty, and reduce PL `batch()` (200k instructions)
  receive latency during active transfers.
- **`deuna.rs`:** Batch RX frame delivery into all free descriptors per event
  (`receive_all()`), avoid the 1 ms backoff when the RX ring fills, evaluate
  synchronous `PDMD` (like UDA50 `IP`), and switch `crc()` to a 256-entry table.
- **`nat.rs` (`smoltcp`):** Test disabling delayed ACKs (`set_ack_delay(None)`).

## Debugger (`kdb`)

- **Integrate with `neokb11-exec`:** Reuse `kb11-debug` for backtraces,
  breakpoints/watchpoints, and syscall stops.
- **Richer tracing:** Record registers and memory accesses in the software
  trace, and support stopping the PL core trace ring on an event.
- **Other guests:** Add text symbol tables (`nm`-like) and stack `bt scan` for
  RT-11, XXDP+, bare assembly, and KS10/ITS (moving shared symbol handling to
  `emu/common/`).
- **Enhanced `kdb`:** Track optimized (`-O`) variables across address ranges,
  unwind supervisor-mode (networking) stack frames in `bt PID`, and consider a
  TUI or Debug Adapter Protocol front end.

## PL core

- **Store ring sizing:** Evaluate a 32-entry store ring against the current
  16-entry ring (LUTs, 100 MHz timing, IPC).
- **Seed regression audit:** Re-verify `tests/pdp11/core-seeds.txt` against
  their original bugs under current pipeline timing.
