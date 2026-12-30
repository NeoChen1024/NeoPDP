# The debugger

The operator console of `neokb11` has commands that look at the program in the machine: its instructions, its data, its calls
and its pages. They use the names of 2.11BSD and Unix. [`console.md`](console.md) lists all commands. They also work through
the control socket ([`engine.md`](../common/engine.md)).

These commands only read. The guest does not see them:

- They do not read a device register, and they do not set a bit of a page descriptor.
- They are not in a record, and a replay permits them.

They work with both processors. If the processor runs, a command shows one moment. `cpu halt` stops it first.

## An example

`/unix` of the disk is necessary as a file of the host. `make perf-kernel-pdp11` leaves it in `build/perf-kernel/kernel/`.

```
sym load build/perf-kernel/kernel/unix
cpu halt
bt
d namei 4
x _u 8
mmu show
```

`bt` shows the calls, the last one first. This is the idle loop of 2.11BSD:

```
#0  005300  _idle+54()
#1  033302  _tsleep+412(52740, 0)
#2  033732  _sleep+36(52740)
#3  131142  _sched+150()
#4  162104  _main+1776()  overlay 6
#5  004270  start+232()
```

## Names

`sym load FILE [MODE]` reads the names of an executable file for the program in one mode: `kernel` (the default), `super` or
`user`. The network part of the kernel of 2.11BSD, `/netnix`, runs in the supervisor mode. Files of 2.11BSD and of Unix V5 to
V7 are possible. A file after `strip` has no names.

The debugger does not know which program the user mode has at the moment. The names for `user` are correct only for the
program of the file.

## Addresses

An address is `[SPACE:]ADDRESS`:

| Part | Values |
|---|---|
| `SPACE` | `phys`, `kernel`, `super` or `user`, or its first letter. `i` or `d` behind it selects the instructions or the data: `ud` or `user-d` |
| `ADDRESS` | An octal number, a name of the file, or a name with an octal offset: `namei+12`. A name of C can be without its `_`. `.` is the PC |

Without a space, a number is in the current mode, and a name is in the program that has it. `disasm` then uses the
instructions, and `mem peek` the data.

## Overlays

A program of 2.11BSD with overlays has more than one function at the same address. The debugger finds the overlay in this way:

- **The kernel:** the table `ova` has the page address of each overlay. The debugger compares it with the page register. It can
  also show an overlay that is not in its page, because all of them are in the memory.
- **A program:** the word `__ovno` has the number of the current overlay. The other overlays are not visible.
- **A function that waits for a call:** `csv` puts the number of the overlay below the saved R5.

## Limits

- `bt` follows the chain of R5, which `csv` makes at the start of each function of C. A function in assembly has no such frame.
  If one of them runs, `bt` can miss the function that called it.
- The number of the arguments comes from the instructions around the call. It is not always possible to find it.
- `disasm` gives a name to each number that is the address of a function or in a variable. The number can have another meaning.
- The debugger has no breakpoints yet ([`todo.md`](todo.md), "A debugger").

## The files

| Path | Contents |
|---|---|
| `emu/pdp11/kb11-debug/` | The names (`symbols.rs`, `names.rs`), the view of the memory (`view.rs`) and the calls (`calls.rs`). `kb11-mca` and `neokb11-exec` use the same names for their reports |
| `emu/pdp11/neokb11/src/debug.rs` | The commands |
