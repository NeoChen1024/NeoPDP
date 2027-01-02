# NeoKB11: TODO

Open ideas to try next. Remove an item when it is completed (document the result
in the relevant doc) or rejected.

## 2.11BSD & Ports

- **Kernel hot paths:** Profile and optimize `fmove` and overlay switching
  (`ovhndlr`) without weakening any MMU/PDR checks.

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

## Software JIT

- **`neokb11 --cpu jit`:** Use `kb11-soft-jit` ([`jit.md`](jit.md)) for the
  complete machine. Each write of a device into the memory has to reach
  `Jit::invalidate_phys`.
- **Remove single blocks:** An invalidation removes all blocks. For programs that
  change their own instructions, and for the disk transfers of a system, consider
  the removal of only the blocks that contain the changed words.
