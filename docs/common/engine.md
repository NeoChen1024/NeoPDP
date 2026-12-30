# The common engine and console

The crate `engine` (`emu/common/engine/`) is the program around a machine: the loop, the
operator console, the control socket, the scripts, the records and the terminal lines.
`neoks10` and `neokb11` are both this crate with their machine.

[`emulator.md`](../pdp10/emulator.md) of NeoKS10 gives the rules of the console, the pace,
the records and the scripts: "Time", "Operator console" and "Scripts". They apply to both
programs. This document gives the division, and what is different for `neokb11`.

## Design decisions

1. 2026-12-27: one engine for all machines, and not only common parts at its edge. Reason:
   a machine then gets the records, the scripts and the terminal lines without work.
2. 2026-12-27: each machine has its own program. Reason: with one program, each option and
   each configuration must name its machine, and the board gets the code of all machines.
3. 2026-12-27: a command that both programs have, has one syntax.
4. 2026-12-27: the engine is generic, and a machine is a trait: `Engine<M: Machine>`. The
   compiler makes one engine for each machine. Reason: the loop calls the machine at each
   instruction, and an indirect call costs time there.

## The modules

| Module | Contents |
|---|---|
| `command` | The elements of a command line, the parser, `help`, the completion, the text of `console.md`, the rows of the common commands |
| `config` | The parts of a configuration file that all machines have |
| `terminal` | The line editor, the raw mode, the output of the guest and the messages |
| `control` | The socket, `ctl`, `console`, the frames of the front panel |
| `script`, `scripts` | The script files, and their steps in the loop |
| `telnet`, `lines` | The listeners of the terminal lines, and the flow of their data |
| `input` | The common inputs, the lines of a record, the SHA-256 of the files |
| `run` | `Engine`: the requests, the pace, the replay, the times of the lamps |
| `program` | The options that all programs have, and the threads of a run |
| `machine` | The trait `Machine` |

## The interface

`Machine` has these groups of functions:

| Group | Functions |
|---|---|
| Time | The count that a record uses, the time of the machine in ns, one step, a step with the idle time at once, the clock of the host |
| Console terminal | The output, new input, the count at which the output is quiet |
| Operator | Halt, continue, the text of `cpu show`, attach and detach an image, make an image |
| Terminal lines | The DZ11 (`unibus-devices`) |
| Lamps | One sample |
| Own work | The commands, the inputs and the requests that only this machine has |

- **Commands.** A command is a row of a table: its elements, its help text, if it needs a
  stopped processor, if it changes the guest, and a function that makes the command from
  its arguments. The engine has the rows of the common commands. The table of a machine
  names those that it has, and adds its own. The table also gives the address spaces, and
  the function that reads a word.
- **Inputs.** An input is a common one or one of the machine. Both have the same form in a
  record. If a line of a record is wrong, the message does not say which part is wrong.
- **Quiet output.** A `send` of a script waits until the output is quiet. Each machine
  decides when this is. The function for the earliest count must not give a later one: the
  batch ends there, so that the `send` comes at the same count in each run.
- **The core in the PL.** It makes the brightness of its lamps itself. Thus the function for
  the lamps gets the engine with the feed of the panel, and not a place for one sample.

`toy.rs` is a small machine for the tests of the crate.

## The pace

A run with a terminal or a socket uses `normal`, and a run with a script or a replay uses
`fast`. A machine without a wall clock mode refuses `--pace normal`. With `--pace realtime`, a
machine that is more than 100 ms later than the wall clock does not catch up, for example
after a sleep of the host.

## The network

A NAT (`nat.rs`) connects a network interface of the guest to the sockets of the host, as the
user-mode network of QEMU does. It needs no privilege and no device of the host. The interface
is the IMP of the KS10 (`[imp]`), or on the PDP-11/70 a serial line (`[slip]`) or the DEUNA
(`[deuna]`). In front of the NAT, `ethernet.rs` has the gateway of an Ethernet: it answers ARP
for its own address, and it takes no other protocol than IP.

- `address = "A.B.C.D/N"` is the address of the guest and the length of its network part.
- The guest can connect to each address that the host can reach. The host 2 of the network is
  the host itself: its loopback interface.
- The host dials before the guest gets the answer to its SYN. So the guest sees a refused
  connection as refused.
- `[imp.forward]`, `[slip.forward]` or `[deuna.forward]` has the listeners for connections to
  the guest: `10023 = 23` connects port 10023 of the host to port 23 of the guest. The
  listener is on the loopback interface. For another interface, the key is `"HOST:PORT"`.
- UDP works for flows that the guest starts. A flow ends after 60 s without an answer.
- The gateway answers an ICMP echo request. A request to another host gets no answer.
- The NAT does not change the data of a connection. FTP has addresses in its data, so a client
  that connects to the guest gives the address of the gateway for the data connection.
- `imp show`, `slip show` or `deuna show` gives the addresses, the listeners and the counts.
- A datagram or a frame for the guest is an input. So a replay repeats it, and opens no
  socket.
- Use `--pace normal`. A run with a network ends only with `quit`.

## `neokb11`

| | `neoks10` | `neokb11` |
|---|---|---|
| What follows the clock of the host with `normal` | The 1 ms clock | The line clock ([`architecture.md`](../pdp11/architecture.md), "Time") |
| Quiet output | No service of the 8080 is due, and no character for 10000 instructions | The guest took all input, and no character for 200000 µs |
| `mem examine` | Has no effect on the guest | Is a bus cycle, as the switch EXAM. A read of a device register has its effects, so the command is an input |
| `mem deposit`, `cpu start` | Need a stopped processor | Do not need one |
| Escape characters | Ctrl-] and Ctrl-\ | Ctrl-] |
| Units | Disks and tapes | Disks with a type, and tapes |
| `--stats` | The hash of the state of a checkpoint | The hash of the memory, the registers and the PS |

[`console.md`](../pdp11/console.md) has its commands. `neokb11 DISK...` starts the system on
the first image. `neokb11 run [CONFIG]` takes a configuration file.

### The configuration of `neokb11`

A path is relative to the directory of the file. All sections are optional.

```toml
[machine]
memory_kib = 1024            # 8 to 3840, the default
cpu = "soft"                 # or "pl", the core in the PL (docs/pdp11/core.md)

[disk.0]                     # units 0 to 7
type = "rk05"                # or rp06, rp07; without it, the size of the image decides
image = "rk0.dsk"
read_only = false

[tape.0]                     # units 0 to 7
image = "work.tap"

[boot]                       # without it, nothing starts
device = "disk"              # or tape
unit = 0

[control]
socket = "neokb11.sock"      # the default

[dz11]
listen = "127.0.0.1:10100"   # line 0; line k listens on the port + k

[slip]                       # a second DL11, with TCP/IP on its line
address = "10.0.2.15/24"     # of the guest: the default

[slip.forward]
10023 = 23                   # a port of the host, and one of the guest

[deuna]                      # a DEUNA, with the same keys as [slip]
```
