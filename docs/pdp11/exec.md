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
- `/tmp`, `/usr/tmp` and `/var/tmp` are new directories for each run.
- `--env NAME=TEXT` sets a variable. The environment of the host does not go to the program. `TERM` is `vt100`.
- The exit status is that of the program. If a signal ends the program, the status is 128 and the number of the signal.
- `--stats` prints the number of the instructions and their rate.
- `--detail` gives the clocks on the core in the PL ("The clocks on the core").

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
- `ptrace` has all requests of 2.11BSD. Of the user structure, it has the registers, those of the floating point and the overlay.
  If a traced process waits in a system call and its parent gives it a signal, 2.11BSD stops it with this signal a second time.
  `neokb11-exec` does not.
  A program that is traced stops at each signal and after `exec`.
- If a program needs a system call that does not exist here, the call returns `EINVAL`, and a message has its number.

These parts of 2.11BSD do not exist: the network, core files, the signals that stop a process, the timers for the
time of the processor, and the files of `/dev` other than `null` and `tty`.

## The clocks on the core

With `--detail`, the program gives a report like that of [`kb11-mca`](mca.md) for a complete run:

```sh
neokb11-exec --detail cc -O -c hello.c
neokb11-exec --function sqrt ./hello
neokb11-exec --detail --sample 0,100000,100000 ./hello
```

The program always runs on `kb11-core-soft`. In a sample, `neokb11-exec` records the state of the processor, and what the
system calls change in the memory. Other threads do the instructions of the sample again on the RTL in Verilator, one
sample in each thread. So the report does not change what the program does. `kb11-core-soft` does the same instructions
there. If one result is different, the program stops with an error, as `kb11-cosim` does.

- A sample starts with 150,000 instructions that fill the caches and the predictors. They are not in the result. The next
  150,000 instructions count. The next sample starts 2,000,000 instructions after the start of the last one.
- `--sample W,N,P` changes these three numbers. If `W` is 0 and `N` is `P`, all instructions count. With a fourth number,
  the first sample starts after so many instructions, and not at the start of the program.
- If a run is so short that no sample gets to the instructions that count, all of them count. The report says this.
- With `--function NAME`, a sample starts at a call of this function. The report has all instructions of the function.
- The instructions of the kernel of 2.11BSD are not there, so the report has only the work of the user mode.

The report has the reasons of `kb11-mca`, and then the parts of each program, of each function and of the instructions
with the most clocks. The names of the functions come from the executable file. The programs of 2.11BSD have no names. In
such a file, `neokb11-exec` looks for the code of the libraries in `/lib` and `/usr/lib`, and gives it the names of the
library. `no name` is then the code of the program itself.

For Whetstone from GCC (`-O2`), the samples give 0.49 instructions for each clock **[measured]** (2026-12-30). The board
gives the same number ([`benchmarks.md`](benchmarks.md)).

## The workloads

`make perf-exec-pdp11` runs the 19 workloads of `tests/pdp11/exec/workloads` with samples: compilers, tools for text and
files, the shells, `nroff`, `ex`, `compress` and `bc`. It prints the instructions for each clock of each one. Then it
prints the functions of the libraries, with the mean of their part of the clocks. All workloads have the same weight in
this mean. The work of the kernel is not in these numbers.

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

Then the scripts run in the 2.11BSD of the distribution. The output of its programs must be that of the programs of 2.11BSD
for NeoKB11, which have other libraries. Only a program that a script compiles, and its size, can be another one.

### The complete system

`make system-pdp11` tests [kb11cc](https://github.com/NeoChen1024/kb11cc) with all programs of `/usr/src`. It uses the system
of `make bsd-install`, and runs for some minutes on a computer with many cores. `tests/pdp11/system/system.py` makes four
systems, with one process for each directory:

- `cc` has the programs from the compiler of 2.11BSD.
- `new` has the programs from `kb11cc -O -trad`.
- `tools` has the programs from the compiler of 2.11BSD, but the shell, `make`, the compiler, the linker and the other tools
  for this are those of `new`, and the assembler is `kas` of `kb11cc`.
- `lto` has the programs from `kb11cc -O -trad -lto`, which optimizes each complete program. The preprocessor, the assembler and
  the linker of this system are `kcpp`, `kas` and `kld`.

Then there are three checks:

1. `new` and `lto` have each program that `cc` has. The exceptions are six programs of `new` whose overlays are full.
2. The scripts of `tests/pdp11/system/scripts` and `tests/pdp11/exec/commands` and the 19 workloads give the same output and
   the same files with the programs of `cc`, `new` and `lto`.
3. `tools` has the same files as `cc`, byte for byte. The exceptions are files with a date, and `boggle`: the second pass
   of the compiler of 2.11BSD needs a little more memory for it than its program from `kb11cc` leaves.


### The compiler and the kernel

`make native-pdp11` runs `kb11cc` in 2.11BSD, on the emulator (`tests/pdp11/211bsd/native.py`):

1. The compiler of 2.11BSD makes `kb11cc`. This one compiles its own sources, and the result does it again. The second and the
   third compiler must be the same.
2. The third compiler makes a kernel with `-trad -vol -g`, with `kas` and `kld`. The disk `native.dsk` has both.
3. The `kdb` of the third compiler runs the program of `tests/pdp11/211bsd/kdb/`, which has overlays and a signal, and reads its
   core file.
4. With this kernel, the tests of the network (SLIP and DEUNA) and of the terminal lines must pass.
5. `ps` of [`kdb`](debugger.md) must show the same processes as `ps` of 2.11BSD, and `bt` all their calls in the kernel
   (`tests/pdp11/211bsd/debugger.py`). `kdb -k` in 2.11BSD must show the same.

The kernel of the distribution cannot come from `kb11cc`: a part of `in_cksum` in C knows the registers of its variables. In the
sources of [2.11BSD for NeoKB11](https://github.com/NeoChen1024/2.11BSD), this function is in assembly, `make CC=...` gives the
compiler to all Makefiles of the kernel, and the overlays have room for the code from `kb11cc`, which is 2 % larger.

### A kernel with `-lto`

`make kernel-lto-pdp11` builds the kernel with the whole-program optimization of `kb11cc` (`tests/pdp11/211bsd/kernel_lto.py`).
This kernel is only a test of `kb11cc`: no other disk has it. The usual kernel is without `-lto`, because the gain is less than
1 % and the build has more steps
([`docs/linker.md`](https://github.com/NeoChen1024/kb11cc/blob/master/docs/linker.md) of `kb11cc`, "The kernel").

1. `neokb11-exec` runs the build, and the disk `build/kernel-lto/lto.dsk` has the result.
2. With this kernel, the tests of the network (SLIP and DEUNA) and of the terminal lines must pass.
3. The scripts of `make exec-pdp11` must give the same in 2.11BSD with this kernel and in `neokb11-exec`.

### 2.11BSD with `kb11cc` as its compiler

`make bsd-cc` makes the disk `cc.dsk` from `native.dsk`. In 2.11BSD, `tests/pdp11/211bsd/compiler.sh` puts `kb11cc` in the
place of `/bin/cc`, `kcpp` in the place of `/lib/cpp`, `kas` in the place of `/bin/as`, and `kld` in the place of `/bin/ld`. The old
programs stay there with the end `.orig`. The Makefiles of `/usr/src` do not install the old programs again.

Then the system builds and installs its libraries and programs. With the name `cc`, `kb11cc` optimizes each complete program
(`-lto`), so the Makefiles do not change. `cc -nlto` is without this.
With this system, the scripts of `make exec-pdp11` must give the same in 2.11BSD and in `neokb11-exec`, and the tests of the
network and the terminal lines must pass. `make system-pdp11` compares programs from `kb11cc` with those from `cc`.

### Other tests

`make libfm-pdp11` and `make check-gcc-pdp11` use `neokb11-exec`.

`make cosim-exec-pdp11` is a part of `make cosim`. It runs `sh`, `cc`, `m4`, `sort` and `awk` with samples that have no gap.
So the RTL does each of their 6 million instructions, with the comparison of each result.
