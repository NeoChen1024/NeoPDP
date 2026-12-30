# NeoKB11: `neokb11-exec`

`neokb11-exec` runs an executable file of 2.11BSD on the host, without the kernel of 2.11BSD. `kb11-core-soft` does the
instructions of the user mode, and the program does the system calls on the files of the host. So a test of a compiler or
of a library needs no boot, no disk image and no tape.

## Use

`make exec-pdp11` builds the program and the root directory `build/211bsd-root`, and runs the test. Then the program runs
in the root directory of the repository:

```sh
neokb11-exec cc -O -o hello hello.c
neokb11-exec ./hello
neokb11-exec sh -c 'make && ./test | sort'
neokb11-exec vi hello.c
```

- The root directory of the program is a copy of the files of a 2.11BSD disk. `--root` selects another one. The program
  can change these files.
- The working directory of the host is `/work`. `--work` selects another one. Its files are the only ones of the host that
  the program has.
- `/tmp` is a new directory for each run.
- `--env NAME=TEXT` sets a variable. The environment of the host does not go to the program. `TERM` is `vt100`.
- The exit status is that of the program. If a signal ends the program, the status is 128 and the number of the signal.
- `--stats` prints the number of the instructions and their rate.

## Memory

The processor has the pages of a process of 2.11BSD: the text, the data and the stack, with separate spaces for
instructions and data if the file has them (`/usr/include/sys/exec.h`). The vectors of the kernel mode go to `HALT`
instructions. So the processor stops at each trap, and the program does the work of the kernel. `kb11-core-soft` has no
change for this.

- **A stack that is too short.** If an instruction uses an address below the stack, and `SP` is below it too, the stack gets
  longer. The instruction runs again.
- **An access outside of the memory** is the signal `SIGSEGV`. The registers have the values from before the instruction.
  `sh` needs this: it uses memory behind its data, and its function for the signal gets more memory with `sbrk`.
- **Overlays.** `EMT` selects an overlay of the text. `vi`, `csh`, `m4` and `nm` have overlays.

## Processes and system calls

All processes of 2.11BSD are in one process of the host. One process runs until it waits or has done 1,000,000
instructions. Then the next one runs. The number of the first process is 2.

- The user is `root`. The owners of files do not change.
- The numbers of files, processes and errors are those of 2.11BSD, not of the host.
- A directory gives its files in the order of their names.
- `select` gives all files as ready.
- If a program needs a system call that does not exist here, the call returns `EINVAL`, and a message has its number.

These parts of 2.11BSD do not exist: the network, `ptrace`, core files, the signals that stop a process, the timers for the
time of the processor, and the files of `/dev` other than `null` and `tty`.

## The terminal

If the standard input is a terminal, the program gets a terminal of 2.11BSD. The host gives each key at once, and
`neokb11-exec` does the lines, the echo and the signals. A program can change the modes with `ioctl`. The keys for
corrections are those of a terminal of today: DEL or Ctrl-H erases a character, Ctrl-W a word, and Ctrl-U the line.
Ctrl-C ends the program.

## The test

`make exec-pdp11` runs the scripts of `tests/pdp11/exec/commands` in 2.11BSD on the emulator, and again with
`neokb11-exec`. Each output and each file that they make must be the same. The scripts use the shells, the tools for files
and text, `cc`, `as`, `ld`, `make`, `lex` and `yacc`, and programs that test signals, pipes and memory. `vi` gets the same
keys in both systems.

`make libfm-pdp11` and `make check-gcc-pdp11` use `neokb11-exec`.
