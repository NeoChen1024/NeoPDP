# The debugger

`kdb` is a program on the host that debugs what runs in `neokb11`: the kernel and the programs of 2.11BSD and Unix. It shows
instructions, calls, the source and variables with their C types, and stops the machine at a place or at a reference. [`kdb.md`](kdb.md) lists its
commands.

## The two parts

`kdb` uses the control socket of `neokb11` ([`engine.md`](../common/engine.md)). This division is a design decision of
2027-01-01: an emulator without knowledge of an operating system stays small, and another system can have a front end of its own.

| Part | Contents |
|---|---|
| `neokb11` | Registers, memory, pages, instructions as numbers, the last instructions, and stops at an address with a condition ([`console.md`](console.md)) |
| `kdb` | Names, lines of the source, C types, overlays, calls, the steps over a line, a call or a function, and the processes of 2.11BSD |

- **One moment:** if the machine runs, `kdb` lets it wait with `cpu hold` while it reads. The guest does not see this.
- **A stop:** the emulator decides about each stop, because the machine cannot wait for another program at each instruction. `kdb`
  thus gives it an address and a condition with numbers. For a function in an overlay of the kernel, this is
  `&kernel-i:ADDRESS=PHYSICAL`: the page has this part of the memory now.
- **A label:** `break set ... --label TEXT` gives the emulator the name for its messages. A breakpoint stays there when `kdb` ends,
  and another `kdb` shows it with its name.
- **The board:** the socket can be on another computer. `ssh -L ./sock:DIRECTORY/neokb11.sock BOARD` brings it here.

The guest does not see the debugger:

- It does not read a device register, and it does not set a bit of a page descriptor.
- A stop does not change the time or the state of the guest.
- The looks and the stops are not in a record, and a replay permits them.

Both processors are possible. If the machine runs, a command shows one moment, and `cpu halt` stops it first.

## An example

The kernel of the disk is necessary as a file of the host, with its names. `make perf-kernel-pdp11` leaves `/unix` in
`build/perf-kernel/kernel/`. The operator console stays free, because `kdb` is on another terminal.

```
kdb --control neokb11.sock --source /usr/src/sys unix netnix:super
b open
c
bt
s
n
f
```

`bt` shows the calls, the last one first. This is a stop in 2.11BSD:

```
#0  166002  _open+4()  overlay 1  ../sys/ufs_syscalls.c:107
#1  167466  _syscall+224(dev=0, sp=0177502, r1=5040, ov=4, nps=12480, r0=378, pc=05512 <_ttlowat+6>, ps=-4088)  overlay 4  ../machine/trap.c:357
#2  005074  syscall+34()
```

`c` waits for the next stop. While it waits, Ctrl-C stops the machine, and Enter gives the prompt while the machine runs. A
command that `kdb` does not have goes to the emulator, for example `cty send "ls\r"`. For scripts, `kdb` takes commands with `-c`
or from its standard input.

## Names

`sym load FILE [MODE]` reads the names of an executable file for the program in one mode: `kernel` (the default), `super` or
`user`. The network part of the kernel of 2.11BSD, `/netnix`, runs in the supervisor mode. Files of 2.11BSD and of Unix V5 to
V7 are possible. A file after `strip` has no names.

The debugger does not know which program the user mode has at the moment. The names for `user` are correct only for the
program of the file.

## Lines of the source

`kb11cc -g` gives a program a table of its lines, and `kld` writes this table to `PROGRAM.kdbg`
([`debug.md`](https://github.com/NeoChen1024/kb11cc/blob/master/docs/debug.md) of `kb11cc`). `sym load PROGRAM` also reads
`PROGRAM.kdbg`, if it is there. If the file belongs to another program, `sym load` says so, and the names stay without lines.

- `bt` shows the line of each call, and `disasm` the line before its instructions.
- `b namei.c:120` stops at the first instruction of this line, or of the next line with code. The line is decimal. The name can
  be without its directory. A part of a loop can be in two places: the breakpoint is at the first one.

- `list` shows the source, and each stop shows its line. `source DIRECTORY` or `--source DIRECTORY` says where the files are. The
  table has the names from the compiler, for example `../sys/ufs_namei.c`. `kdb` also looks for them without the `../`.
- `s` runs to another line, also into a function that has lines. In `n`, a call runs to its end. Without lines, both do one
  instruction, as `si` and `ni` always do.
- An interrupt during a step runs to its end, so the step stays in the program.

The Makefile of the kernel of 2.11BSD calls `as` and `ld` itself. `make native-pdp11` leaves its kernel with `unix.kdbg` and
`netnix.kdbg` in `build/211bsd-install/native.logs/`. On its disk, these commands make them again. The kernel is the same as
without them:

```
mkdir /usr/k; cp /usr/local/lib/kb11cc/kld /usr/k/ld; PATH=/usr/k:$PATH; export PATH
cd /usr/src/sys/conf; ./config NEOKB11; cd ../NEOKB11
make CC="/usr/local/bin/kb11cc -trad -vol -g" AS="/usr/local/lib/kb11cc/kas -g -V"
```

## Expressions

`PROGRAM.kdbg` also has the types of the program. `p EXPR` shows the value of an expression of C:

```
p u.u_procp->p_pid
p *(struct buf *)r5
p proc[3].p_un
p/x nbuf * 2
```

- **Names:** first the arguments and the variables of the function, then the variables of the program and of the other modes. A
  register (`r0` to `r5`, `sp`, `pc`) is a number without a sign. A cast gives a type to a number.
- **Operators:** those of C without an effect: no assignment, no call, no `&&`, `||` and `?:`. Numbers are as in C: `010` is
  octal, and `10` is decimal.
- **Values:** a number with a sign is decimal. One without a sign, a bit field and an address are octal, with a `0` before them.
  `p/o`, `p/d`, `p/x` and `p/c` select another form. An address has its name behind it, and a pointer to `char` its text.
- **Members:** the compiler does not keep the macros. If a structure does not have a member itself, `p` looks for it in the
  structures inside of it. For the macro `p_addr` of the kernel, `P_addr` is thus sufficient.
- **The function:** `p` without an expression shows the arguments and the variables of the function at the PC. `frame N` takes
  call N of `bt` in its place, until the next instruction.

The table has the variables of a function only with `kb11cc -O0`. With the optimizer, only the arguments are there. `p` reads
them from the stack, so it does not see a new value that is only in a register.

`bt` shows the arguments with their names. After `kb11cc -lto`, the first ones can come in R0 and R1. Only the first instruction of
the function still has them there. After it, `bt` shows `?` for them, and `p` refuses their names.

## The processes and the buffers of 2.11BSD

These commands need a kernel with types:

- `ps` shows the processes. `>` is before the one that has the processor.
- `bt PID` shows the calls in the kernel of a process that waits. `swtch` put its registers into its user structure. The
  process must be in the memory. A process can wait in the part for the network, which has the supervisor mode. The list then ends at
  the call from there.
- `buf` shows the buffers of the disks.

The places of all members come from the types. Only the numbers of the states and of the flags are in `kdb` (`bsd.rs`).

kb11cc has another `kdb`, which runs in 2.11BSD and reads the same tables
([`docs/kdb.md`](https://github.com/NeoChen1024/kb11cc/blob/master/docs/kdb.md)).

## Addresses

An address is `[SPACE:]ADDRESS`:

| Part | Values |
|---|---|
| `SPACE` | `phys`, `kernel`, `super` or `user`, or its first letter. `i` or `d` behind it selects the instructions or the data: `ud` or `user-d` |
| `ADDRESS` | An octal number, a name of the file, or a name with an octal offset: `namei+12`. `FILE:LINE` is also an address ("Lines of the source"). A name of C can be without its `_`. `.` is the PC, and `r0` to `r5` and `sp` are the addresses in these registers. A space can be before them: `ud:r0` is a pointer of the user mode in R0 |

Without a space, a number is in the current mode, and a name is in the program that has it. `disasm` then uses the
instructions, and `mem peek` the data.

## Overlays

A program of 2.11BSD with overlays has more than one function at the same address. The debugger finds the overlay in this way:

- **The kernel:** the table `ova` has the page address of each overlay. The debugger compares it with the page register. It can
  also show an overlay that is not in its page, because all of them are in the memory.
- **A program:** the word `__ovno` has the number of the current overlay. The code of the other overlays comes from the file of
  the names.
- **A function that waits for a call:** `csv` puts the number of the overlay below the saved R5.

## The calls

`bt` calculates the depth of the stack at an instruction from the code of its function. It follows all ways from the start of the
function to the instruction, and adds what each instruction does with SP. This gives the place of the return address, also for
a function without a frame, for example from `kb11cc -priv`. The objects need no table for this.

- **An interrupt or a trap in the kernel:** the list continues with the function that it stopped. The first function after an
  interrupt of the user mode is the end of the list.
- **An unknown depth:** some functions in assembly take a new value for SP or take the return address from the stack. `bt` also
  makes sure that an instruction before the return address is a call. If it finds no return address, it takes the next frame
  from R5, which `csv` makes at the start of a function of C. It then shows `a call can be missing here`.
- **In `csv`, `cret` and the code that changes the overlay:** the function for which they run is not in the list, and `bt`
  shows the same line.
- **Without names:** `bt` does not know where a function starts. It shows only the functions with a frame.

## An abort of the memory management

After an abort, MMR0, MMR1 and MMR2 keep their state until the handler writes MMR0. `mmu show` then has a line for it:

```
abort: a write to a page only for reads, user-d 1, by the instruction at user-i:4, R1 +2, R2 -2
```

The changes of the registers are those that the instruction made before the abort. The PC on the stack is not the address of the
instruction: it is behind the words that the processor read. The trap handler of 2.11BSD (`mch_trap.s`) writes the three registers into
`ssr` and clears the abort. `w phys:250 --read` stops the machine before that, and `x ssr 3` shows them later.

## Limits

- `bt` cannot always find the return address of a function in assembly ("The calls"). It then says that a call can be missing.
- The number of the arguments comes from the instructions around the call. It is not always possible to find it.
- `disasm` gives a name to each number that is the address of a function or in a variable. The number can have another meaning.
- `ni`, `n` and `f` find the end of a call by its stack. If the program changes the stack in another way, for example with
  `longjmp`, the machine does not stop.
- `cpu next` of the emulator does not know the function `csv`. It stops behind each `JSR` with a link register that is not the
  PC, without a look at the stack. If the data of the call are behind the `JSR`, the return is not at this place.
- `s` and `n` do one instruction after the other. A long loop in one line takes some time, and they stop after 20 000 instructions.

## Stops

```
b namei
b _syscall count=20.
w nproc
w phys:17776700 --read
c
```

| Command | The machine stops |
|---|---|
| `break set WHERE [COND]` | Before the instruction at a place |
| `break once WHERE [COND]` | As `break set`, but only one time: the breakpoint then goes away |
| `watch set WHERE [COND]` | After an instruction or a device that writes a word. With `--read`, after an instruction that reads it |
| `step`, `next` | At another line of the source |
| `cpu next` | After the next instruction. A call, and a trap instruction as EMT, runs to its end |
| `cpu finish` | At the return from the current function, if `bt` finds its return address. It also shows R0 |
| `cpu stop-at N` | Before the instruction with the count N |

- **A function of C:** the breakpoint is behind the call of `csv`, so the frame is ready and `bt` shows the arguments. A call
  from another overlay does not go through the first instruction. `NAME+0` is this first instruction.
- **An overlay:** a breakpoint in an overlay is only for the function in this overlay.
- **A physical address:** `break set phys:ADDRESS` is for one place in the memory. It needs no names, so it is also for a
  system with other overlays.
- **A word:** the address of a watchpoint becomes physical when the command is given. It can be a register of a device or of the
  processor. A vector is a word too: a read of `phys:250` is an error of the memory management.
- **A condition:** `COND` has one or more comparisons, for example `r0=5`, `*nproc>=12` or `r0=5,count=20.` ([`kdb.md`](kdb.md)).
  All of them must be true. `count` has only the times at which the others are true, so other overlays at the same address do not
  count.
- **Only for one program:** `*_u+76` is the start of the name of the current program in 2.11BSD (`u_comm`), and `*_u+72` is the
  address of its process (`u_procp`). `b namei *_u+76=71554` stops only in `ls`, because 071554 is the word with these two
  letters.
- **Off and on:** `break off N` keeps a breakpoint with its condition, but the machine does not stop there. `break on N` turns
  it on again. Without `N`, they are for all breakpoints. `watch off` and `watch on` are the same for watchpoints.

After a stop, a step and `cpu continue` go on as if the machine did not stop. If the stop is between an interrupt and the
first instruction of its handler, a run with a record permits no input before `cpu step`.

The software processor has another copy of its code for a run with stops, which looks at each reference. A run without them has
no work for it.

### The core in the PL

The logic has places for four breakpoints and two watchpoints ([`core.md`](core.md), "The stops of a debugger"). The conditions
and the counts are the same as with `--cpu soft`, because the PS decides about each stop. The differences:

- A breakpoint that is off needs no place.
- A step over a call and `cpu finish` need one of the four places for the time of their run, and `step` into an overlay two. Two breakpoints at the same address, for
  example in two overlays, need only one place.
- A breakpoint at a physical address needs `--cpu soft`.
- CLR and SXT do not read their operand in the logic. A watchpoint only for reads thus does not see them.

If a frequent instruction has a breakpoint with a condition that is false, the program is slower: the core stops for each one.

## The trace

`trace show N` (`t N`) gives the last instructions, with the PS and the name of each one.

- **The software processor:** `trace on` starts it. It keeps 4096 instructions with their physical addresses, so `kdb` finds the
  overlay that each one had.
- **The core in the PL:** the logic always keeps its last 512 ends of instructions, also for a program that ran without the
  debugger. One of them is for one or two instructions, so some instructions are missing. Those that the PS did are also not
  there. The overlay of an address is the one that the page has now.

## The files

| Path | Contents |
|---|---|
| `emu/pdp11/kdb/` | The debugger: its commands (`cmd.rs`, `lib.rs`), the stops and the steps (`run.rs`), the socket (`link.rs`), the expressions (`expr.rs`) and what it knows of 2.11BSD (`bsd.rs`) |
| `emu/pdp11/kb11-debug/` | The names (`symbols.rs`, `names.rs`), the lines (`lines.rs`), the types (`types.rs`) and the calls (`calls.rs`, `depth.rs`). `kb11-mca` and `neokb11-exec` use the same names for their reports |
| `emu/pdp11/kb11-core-soft/src/view.rs` | The view of the memory and the pages without an effect, for `kdb` and `neokb11` |
| `emu/pdp11/kb11-machine/src/observe.rs` | The step that shows each reference to the debugger |
| `emu/pdp11/kb11-core-pl/src/machine.rs` | The places in the logic, and the instructions that the PS does for them |
| `emu/pdp11/neokb11/src/debug.rs`, `stops.rs` | What the emulator shows of the machine, and its stops |
