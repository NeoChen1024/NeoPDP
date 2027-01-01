# The common engine and console

The `engine` crate (`emu/common/engine/`) provides the runtime shell around a machine: the execution loop, the operator console, the control socket, scripts, recording and replay, and terminal lines. Both `neoks10` and `neokb11` instantiate this crate with their own machine implementation.

[`emulator.md`](../pdp10/emulator.md) defines the common rules for time, the operator console, recording and replay, and scripts ("Time", "Operator console", and "Scripts"). Those rules apply to both programs. This document describes the crate structure, the `Machine` trait, the shared network stack, and the differences specific to `neokb11`.

## Design decisions

1. 2026-12-27: Use one shared engine for all machines instead of sharing only peripheral utilities. Each machine then gets recording, replay, scripts, and terminal lines without duplicating loop logic.
2. 2026-12-27: Build a separate executable for each machine. A single binary would force every option and configuration file to select a machine and would bundle unrelated machines onto the board.
3. 2026-12-27: Keep one command syntax across all programs for shared commands.
4. 2026-12-27: Make the engine generic over a `Machine` trait (`Engine<M: Machine>`). Monomorphization compiles a dedicated loop per machine and avoids indirect calls on every instruction.

## The modules

| Module | Contents |
|---|---|
| `command` | Command-line grammar, parser, `help`, tab completion, `console.md` generation, and common command definitions |
| `config` | Configuration file sections shared by all machines |
| `terminal` | Line editor, raw terminal mode, guest console output, and status messages |
| `control` | Unix control socket, `ctl`, `console`, and front-panel frame streaming |
| `script`, `scripts` | Script parser and step execution inside the main loop |
| `telnet`, `lines` | TCP listeners and I/O routing for DZ11 terminal lines |
| `input` | Common input events, recording log format, and SHA-256 image hashing |
| `run` | `Engine`: operator requests, pacing, replay, and front-panel sampling intervals |
| `program` | Shared CLI options and thread setup for a run |
| `machine` | The `Machine` trait |

## The interface

The `Machine` trait groups its methods into six areas:

| Group | Methods |
|---|---|
| Time | Recording counter, machine time in ns, single step, idle-loop fast-forward, and host clock sync |
| Console terminal | Guest output, terminal input, and output quiescence check |
| Operator | Halt, continue, `cpu show` text, attach and detach images, and image creation |
| Terminal lines | DZ11 device access (`unibus-devices`) |
| Lamps | Front-panel sampling |
| Machine-specific hooks | Machine-specific commands, input events, and operator requests |

- **Commands.** Each command is a table row specifying its syntax, help text, whether it requires a halted processor, whether it modifies guest state, and a constructor from parsed arguments. The engine provides the common rows. Each machine selects the common rows it supports and appends its own. The command table also defines the address spaces and the word-read helper.
- **Short forms.** The table maps a short form of one or two letters to the start of a command, for example `s` to `cpu step`. A line that a person types can also have the start of each fixed word, if only one word has it. Scripts and the socket need complete words or a short form, because a new command can have the same start.
- **Inputs.** A recorded input is either a common event or a machine-specific event. Both use the same log format. If a log line fails to parse, the error message does not report which parser rejected it.
- **Quiet output.** A script `send` step waits until console output is quiet. Each machine defines that condition. The earliest-quiet-count helper must never overestimate, because the loop ends the execution batch at that count so `send` triggers deterministically across runs.
- **Requests.** The terminal, the sockets and the networks give their requests to the engine through one channel, and each request also sets a mark. The loop tests the mark after each step, so a request ends the current batch. A machine with a batch also looks at the wall clock and the lamps after each one. A machine whose step can be ended at any time (the PDP-11 core in the PL) has no batch: it runs until its own next event, and a timer thread sets the mark 60 times per second for the clock and the lamps.
- **A machine that waits for a client.** `cpu hold` on a connection of the control socket stops the execution loop until `cpu release` or the end of the connection. The client can then read the processor and the memory with several commands at one moment. It is no halt: the guest does not see it, and a record does not have it. `cpu wait` replies when the processor stops, with the state of `cpu show`. `kdb` ([`debugger.md`](../pdp11/debugger.md)) uses both.
- **The core in the PL.** The PL computes lamp brightness in hardware. The lamp hook therefore receives the `Engine` and its panel feed directly rather than a single-sample buffer.

`toy.rs` implements a minimal mock machine for crate unit tests.

## The pace

Interactive runs (with a terminal or control socket) default to `--pace normal`. Scripted runs and replays default to `--pace fast`. `--mips N` sets the instruction rate of the guest clock for the paces that derive it from the instruction count ([`../pdp10/emulator.md`](../pdp10/emulator.md), [`../pdp11/architecture.md`](../pdp11/architecture.md#time)). A machine without wall-clock pacing rejects `--pace normal`. Under `--pace realtime`, if the machine falls more than 100 ms behind the wall clock (for example, after host sleep), it skips catching up.

## The network

A user-mode NAT (`nat.rs`) connects a guest network interface to host sockets, similar to QEMU user networking. It requires no root privileges and no host network device. On the KS10, it attaches to the IMP (`[imp]`); on the PDP-11/70, it attaches to a SLIP serial line (`[slip]`) or the DEUNA Ethernet interface (`[deuna]`). In front of the NAT, `ethernet.rs` acts as an Ethernet gateway: it answers ARP for its own MAC address and accepts only IPv4 frames.

- `address = "A.B.C.D/N"` sets the guest IP address and subnet prefix length.
- The guest can reach any address reachable from the host. Host address `.2` on the virtual subnet maps to the host loopback interface.
- The host initiates the outbound TCP connection before answering the guest SYN, so a refused port appears as a refused connection to the guest.
- `[imp.forward]`, `[slip.forward]`, and `[deuna.forward]` expose guest ports on the host. For example, `10023 = 23` forwards host port 10023 to guest port 23 on loopback. Use `"HOST:PORT"` as the key to bind another interface.
- UDP supports guest-initiated flows. A flow expires after 60 s without a response.
- The gateway replies to ICMP echo requests. Echo requests to other hosts receive no reply.
- The NAT does not rewrite application payloads. Because active FTP embeds IP addresses in its control stream, a client connecting to the guest must supply the gateway address for data connections.
- `imp show`, `slip show`, and `deuna show` display the addresses, active port forwards, and packet counters.
- Incoming datagrams and frames are recorded as inputs. Replay feeds the recorded traffic back to the guest without opening host sockets.
- Networking requires `--pace normal`. A networked run exits only on `quit`.

## `neokb11`

| Behaviour | `neoks10` | `neokb11` |
|---|---|---|
| Clock locked to host wall clock (`normal`) | 1 ms interval timer | 60 Hz line clock ([`architecture.md`](../pdp11/architecture.md), "Time") |
| Quiet output condition | No 8080 service pending, and no output for 10,000 instructions | Guest consumed all input, and no output for 200,000 µs |
| `mem examine` | Side-effect-free read | Full bus cycle (matching the EXAM switch); reading a device register triggers its side effects, so the command is recorded as an input |
| `mem deposit`, `cpu start` | Require a halted processor | Allowed while running |
| Console escape keys | `Ctrl-]` and `Ctrl-\` | `Ctrl-]` |
| Storage units | Disks and tapes | Typed disks and tapes |
| `--stats` hash | Full checkpoint state hash | Hash of memory, registers, and PSW |

[`console.md`](../pdp11/console.md) lists all `neokb11` commands. Running `neokb11 DISK...` boots directly from the first disk image. Running `neokb11 run [CONFIG]` loads a TOML configuration file.

### The configuration of `neokb11`

File paths are relative to the directory containing the configuration file. All sections are optional.

```toml
[machine]
memory_kib = 1024            # 8 to 3840; default is 3840
cpu = "soft"                 # or "pl", the core in the PL (docs/pdp11/core.md)

[disk.0]                     # units 0 to 7; without [disk.3], the unit 3 is an empty RD53 in memory
type = "rk05"                # or rp06, rp07, ra92, rd53; if omitted, the image size selects the type
image = "rk0.dsk"
read_only = false

[tape.0]                     # units 0 to 7
image = "work.tap"

[boot]                       # if omitted, the machine stays halted
device = "disk"              # or tape
unit = 0

[control]
socket = "neokb11.sock"      # default

[dz11]
listen = "127.0.0.1:10100"   # line 0; line k listens on port + k

[slip]                       # second DL11 running TCP/IP over SLIP
address = "10.0.2.15/24"     # guest address (default)

[slip.forward]
10023 = 23                   # host port = guest port

[deuna]                      # DEUNA Ethernet; takes the same keys as [slip]
```
