# The common engine and console

This document is a proposal of 2026-12-27 for step 7 of
[`architecture.md`](../pdp11/architecture.md) of the PDP-11/70. Nothing of it exists, and
"Open points" lists what must be decided first.

## The state now

`neoks10` and `neokb11` have two programs around the machine that do the same work.

| Part | `neoks10` | `neokb11` |
|---|---|---|
| Commands | A table that gives the parser, `help`, the completion and `console.md` | A parser and a help text, written by hand |
| Terminal | Line editor with history and completion | Lines without editing |
| Control socket | All commands, `ctl`, `console` | The front panel only |
| Scripts | `expect` ends at the instruction that prints the text | `expect` ends in the next 1000 instructions |
| Record and replay | Yes | No |
| Terminal lines (DZ11) | A Telnet listener for each line | The device only |
| Pace | `normal`, `realtime`, `fast` | `realtime`, `fast` |

The code of `neoks10` has 7500 lines without its tests, and that of `neokb11` has 920.

## The division

A new crate `engine` in `emu/common/engine/` has what knows no machine. The two programs
stay, and each one gives its machine to the engine.

| Module of `engine` | Contents | Comes from `neoks10/src/` |
|---|---|---|
| `command` | The elements of a command line, the parser, `help`, the completion, the Markdown table, the common commands | `cmd.rs` |
| `terminal` | The line editor, the raw mode, the output of the guest and the messages | `term.rs` |
| `control` | The socket, `ctl`, `console`, the frames of the front panel | `control.rs` |
| `script` | The script files | `script.rs` |
| `telnet` | The listeners of the terminal lines | `dz.rs` |
| `run` | The loop of the machine: requests, pace, scripts, `expect`, record, replay, the terminal lines, the times of the lamps | `engine.rs`, `engine/run.rs`, `engine/scripts.rs`, parts of `engine/input.rs`, `engine/lines.rs` and `panel.rs` |

These parts stay with their machine:

- `neoks10`: the choice of the processor, the control RAM, the checkpoints, the debug
  stops, the idle loop of ITS, the Chaosnet, the IMP, the words of 36 bits, the lamps.
- `neokb11`: the switches of the front panel, the words of 16 bits, the lamps.

## The interface

The engine is generic: `Engine<M: Machine>`. The compiler makes one engine for each
machine, so the loop has no indirect calls. The trait has these groups of functions:

| Group | Functions |
|---|---|
| Time | The count of the instructions, the time of the machine in ns, one step, a step with the idle time at once |
| Console terminal | The output, new input, the count at which the output is quiet |
| Processor | Halt, continue, N steps, the text of `cpu show` |
| Media | Attach and detach an image; the names of the kinds of units |
| Terminal lines | The DZ11 (`unibus-devices`) |
| Lamps | One sample |
| Own work | The commands, the inputs and the requests that only this machine has |

- **Commands.** A command is a row of a table: its elements, its help text, and a function
  that makes the command from its arguments. The engine has the rows of the common
  commands, and the machine adds its rows. The elements for an address and a word use
  functions of the machine, because the machine has the number of bits and the names of
  the address spaces.
- **Inputs.** An input is a common one or one of the machine. Both have the same form in a
  record, so the record files do not change. A test program read the 7 records of
  `make verify` with this division and wrote them again: all 52 lines were equal
  **[measured]** (2026-12-27). A cost: the message for a wrong line of a record does not
  name the error.
- **The core in the PL.** It gives the brightness of its lamps itself. Thus the function for
  the lamps gets the feed of the panel, and not only a place for one sample.

## What changes for a user

`neoks10` does not change: the same commands, options, configuration and records.

`neokb11` changes:

- It gets the line editor, the completion, `ctl`, `console`, `script run`, `--record` and
  `--replay`, and the listeners of the DZ11.
- The commands that both programs have, have one syntax: that of `neoks10`. `mem examine
  A..B` replaces `mem examine A N`. `mem deposit` takes one or more words in both programs.
- `neokb11 run [CONFIG]` takes a configuration file with `[disk.N]`, `[control]` and `[dz11]`,
  as `neoks10` does. `neokb11 DISK...` stays as the short form.

## Steps

Each step is one commit or more, and the rows of both machines pass after each one.

| Step | Contents | Test, apart from the rows |
|---|---|---|
| 7a | The command table, the parser, `help` and the completion | `console.md` is the same. The PDP-11 gets its own `console.md` |
| 7b | The terminal and the control socket | `make its-tcp` and the ITS build use the socket of `neoks10`; `ctl` on `neokb11` |
| 7c | The loop, with `neoks10` on it | Records of the program before this step replay to the same state hash. The rate of `make mips` is the same |
| 7d | `neokb11` on the loop. Its own engine, terminal and socket go away | The hash of the RT-11 disk and the numbers of Unix V5 are those of now. A record and its replay give the same output |
| 7e | The listeners of the DZ11 for both, and the configuration file of `neokb11` | The echo test of `CZDZA` through a Telnet connection |

Step 7c has the largest risk. The records protect it: they have the count of the
instructions of each input, so a different order of the work gives a different state.

## Open points

1. One engine with a trait, or only the parts at the edge (commands, terminal, socket).
   With the second one, `neokb11` keeps a loop of its own, and it does not get records.
   Proposal: one engine.
2. Two programs or one program with a choice of the machine. One program would put both
   machines on the board, and each option and each configuration would have to name its
   machine. Proposal: two programs, and `neokb11` keeps its name.
3. If the syntax of `neokb11` changes as above. Its scripts in `tests/pdp11/` use only `boot`,
   `send`, `expect` and `quit`, so they do not change. Proposal: yes.
4. `--pace normal` for the PDP-11/70: full speed with a clock from the wall clock. It needs a
   time of an instruction that is not fixed, and that is the open point about the time
   model of the PDP-11/70. Proposal: not in step 7.
