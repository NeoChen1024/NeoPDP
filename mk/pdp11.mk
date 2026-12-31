# NeoKB11. The disk images are not in the repository; each target works on a copy.

##@ NeoKB11 (KB11_XXDP=, KB11_RT11=, KB11_UNIX= or local.mk)

.PHONY: perf-pdp11 perf-core-pdp11 diag-pdp11 rt11-boot unix-boot bsd-install bsd-boot bsd-net bsd-net-slip bsd-net-deuna bsd-lines
diag-pdp11: need-KB11_XXDP ## The DEC diagnostics, from XXDP+
	cd emu && KB11_XXDP=$(abspath $(KB11_XXDP)) $(TEST) -p kb11-machine --test diag -- --nocapture

# $(call sessions,IMAGE,DIRECTORY,SCRIPT...)
sessions = $(NICE) sh tests/pdp11/sessions.sh $(BIN)/neokb11 $(abspath $(1)) $(2) $(3)

# RT-11SJ V04.00C. The disk after files.script has the hash of the same work on SIMH,
# without the blocks 38 to 62. These are SWAP.SYS: it keeps the address at which the end
# of a disk transfer interrupted a wait loop, and that depends on the time of the disk.
rt11-boot: need-KB11_RT11 neokb11 ## RT-11: Dungeon, work with files, and a tape
	$(call sessions,$(KB11_RT11),$(OUT)/rt11,$(addprefix tests/pdp11/rt11/,dungeon.script files.script tape.script))
	cd $(OUT)/rt11 && { head -c 19456 files/system.dsk; tail -c +32257 files/system.dsk; } > files.part && \
	    sha256sum -c $(CURDIR)/tests/pdp11/rt11/files.sha256

# The scripts have the numbers that the same work gives on SIMH, and tape.sha256 has the
# hash of the tape.
# $(call tape,DIRECTORY,SYSTEM)
tape = cd $(1)/tape && sha256sum -c $(CURDIR)/tests/pdp11/$(2)/tape.sha256

unix-boot: need-KB11_UNIX neokb11 ## Unix V5: a session, BASIC, a new kernel, and a tape
	$(call sessions,$(KB11_UNIX),$(OUT)/unix-v5,$(addprefix tests/pdp11/unix-v5/,session.script basic.script kernel.script tape.script))
	$(call tape,$(OUT)/unix-v5,unix-v5)

# 2.11BSD comes from its installation tape. install.script makes system.dsk, and
# kernel.script makes net.dsk from it, with a kernel and the addresses for the network. That
# takes some minutes, one time.
BSD = $(OUT)/211bsd-install
bsd-install: $(BSD)/net.dsk ## 2.11BSD from its installation tape, with a network: build/211bsd-install/net.dsk

# $(call bsd-script,SCRIPT,OUTPUT) runs SCRIPT, which makes or changes new.dsk.
bsd-script = cd $(@D) && $(NICE) $(BIN)/neokb11 --no-control --script $(CURDIR)/$(1) </dev/null >$(2) 2>&1 || \
    { tail -n 5 $(2); echo "$(1) failed, see $(@D)/$(2)" >&2; exit 1; }
$(BSD)/system.dsk: tests/pdp11/211bsd/install.script $(BSD_TAPE) | neokb11
	mkdir -p $(@D) && rm -f $(@D)/new.dsk
	bzip2 -dc $(BSD_TAPE) >$(@D)/PL500.tap
	$(call bsd-script,$<,install.out)
	mv $(@D)/new.dsk $@
$(BSD)/net.dsk: tests/pdp11/211bsd/kernel.script $(wildcard tests/pdp11/211bsd/kernel/*) $(BSD)/system.dsk | neokb11
	cp $(BSD)/system.dsk $(@D)/new.dsk
	$(PYTHON) tests/pdp11/211bsd/guest.py tape tests/pdp11/211bsd/kernel $(@D)/kernel.tap
	$(call bsd-script,$<,kernel.out)
	mv $(@D)/new.dsk $@

bsd-boot: $(BSD)/system.dsk neokb11 ## 2.11BSD from an RP06: a compiler, a new RP07, and tapes
	$(call sessions,$(BSD)/system.dsk,$(OUT)/211bsd,$(addprefix tests/pdp11/211bsd/,session.script tape.script))
	$(call tape,$(OUT)/211bsd,211bsd)

# The same sessions on the emulator and on the Verilator model of the core with its driver
# (docs/pdp11/core.md, "The core and the PS"): the output, the disks and the last state must be
# the same. Some minutes, and an hour for 2.11BSD.
.PHONY: rt11-boot-pl unix-boot-pl bsd-boot-pl
pl-sessions = SECOND='--cpu pl --pl-model $(abspath $(TB_KB11_PL))' $(sessions)
rt11-boot-pl: need-KB11_RT11 neokb11 $(TB_KB11_PL) ## RT-11 on the core in the PL, as a model
	$(call pl-sessions,$(KB11_RT11),$(OUT)/rt11-pl,$(addprefix tests/pdp11/rt11/,dungeon.script files.script tape.script))
unix-boot-pl: need-KB11_UNIX neokb11 $(TB_KB11_PL) ## Unix V5 on the core in the PL, as a model
	$(call pl-sessions,$(KB11_UNIX),$(OUT)/unix-v5-pl,$(addprefix tests/pdp11/unix-v5/,session.script tape.script))
bsd-boot-pl: $(BSD)/system.dsk neokb11 $(TB_KB11_PL) ## 2.11BSD on the core in the PL, as a model
	$(call pl-sessions,$(BSD)/system.dsk,$(OUT)/211bsd-pl,tests/pdp11/211bsd/session.script)

bsd-net: bsd-net-slip bsd-net-deuna ## TCP/IP between 2.11BSD and programs of this computer: SLIP and DEUNA

bsd-net-slip bsd-net-deuna: bsd-net-%: $(BSD)/net.dsk neokb11
	$(NICE) $(PYTHON) tests/pdp11/211bsd/net.py $(BIN)/neokb11 $< $(OUT)/211bsd-net-$* $*

bsd-lines: $(BSD)/net.dsk neokb11 ## A login on each of the 8 lines of the DZ11 in 2.11BSD
	$(NICE) $(PYTHON) tests/pdp11/211bsd/lines.py $(BIN)/neokb11 $< $(OUT)/211bsd-lines

# The benchmarks, with the compiler of 2.11BSD and with GCC (docs/pdp11/benchmarks.md). GCC needs some
# minutes, one time. BENCH_OPTIONS are options of neokb11.
BENCH         = $(OUT)/pdp11-bench
BSD_ROOT      = $(OUT)/211bsd-root
GCC_PDP11     = $(OUT)/pdp11-gcc
GCC_JOBS     ?= $(shell nproc)
BENCH_ROUNDS ?= 3
BENCH_SEEDS  ?= 1 150
bench = $(NICE) $(PYTHON) tests/pdp11/bench/bench.py --out $(BENCH) --neokb11 $(BIN)/neokb11 --disk $(BSD)/net.dsk \
    --gcc $(GCC_PDP11) --exec $(BIN)/neokb11-exec --root $(BSD_ROOT)
.PHONY: gcc-pdp11 bench-pdp11 bench-disk-pdp11 check-gcc-pdp11
gcc-pdp11: $(GCC_PDP11)/bin/pdp11-aout-gcc ## Get GCC from the network and build it for the PDP-11, with corrections
$(GCC_PDP11)/bin/pdp11-aout-gcc: tests/pdp11/bench/gcc.patch tests/pdp11/bench/gcc.sh
	$(NICE) sh tests/pdp11/bench/gcc.sh $(GCC_PDP11) $(GCC_JOBS) $$($(PYTHON) tests/pdp11/bench/bench.py fetch /binutils- /gcc-)

bench-disk-pdp11: $(BSD)/net.dsk $(GCC_PDP11)/bin/pdp11-aout-gcc neokb11 ## A disk and a script with the benchmarks
	$(bench) disk $(BENCH_ROUNDS)
bench-pdp11: bench-disk-pdp11 ## CoreMark, Dhrystone, Whetstone and mnist in 2.11BSD, on this computer
	$(bench) run $(BENCH_OPTIONS)
check-gcc-pdp11: $(BSD_ROOT).stamp $(GCC_PDP11)/bin/pdp11-aout-gcc neokb11 neokb11-exec ## Random programs against that GCC
	$(bench) random $(BENCH_SEEDS)

# The files of 2.11BSD, as the root directory of neokb11-exec (docs/pdp11/exec.md)
.PHONY: exec-pdp11 cosim-exec-pdp11 perf-exec-pdp11
$(BSD_ROOT).stamp: $(BSD)/net.dsk tests/pdp11/211bsd/guest.py | neokb11
	$(NICE) $(PYTHON) tests/pdp11/211bsd/guest.py root $(BIN)/neokb11 $< $(BSD_ROOT)
	touch $@

exec-pdp11: $(BSD_ROOT).stamp neokb11 neokb11-exec ## Programs of 2.11BSD in neokb11-exec and in 2.11BSD: the same output
	$(NICE) $(PYTHON) tests/pdp11/exec/exec.py --out $(OUT)/exec --neokb11 $(BIN)/neokb11 --exec $(BIN)/neokb11-exec \
	    --disk $(BSD)/net.dsk --root $(BSD_ROOT)
cosim-exec-pdp11: $(BSD_ROOT).stamp $(TB_KB11_MCA) neokb11-exec ## All instructions of some programs of 2.11BSD on the core of the PDP-11
	$(NICE) sh tests/pdp11/exec/rtl.sh $(BIN)/neokb11-exec $(BSD_ROOT) $(TB_KB11_MCA) $(OUT)/exec-rtl
perf-exec-pdp11: $(BSD_ROOT).stamp $(TB_KB11_MCA) neokb11-exec ## The clocks of common programs of 2.11BSD on the core, by function (WORKLOADS)
	$(NICE) $(PYTHON) tests/pdp11/exec/perf.py --out $(OUT)/perf-exec --exec $(BIN)/neokb11-exec --root $(BSD_ROOT) $(WORKLOADS)

# The same workloads in 2.11BSD on the complete machine: the functions of its kernel (docs/pdp11/mca.md, "The kernel").
# KERNEL_DISK is another disk, for example that of bsd-world.
KERNEL_DISK ?= $(BSD)/net.dsk
KERNEL_JOBS ?= $(shell expr $$(nproc) / 2)
.PHONY: perf-kernel-pdp11
perf-kernel-pdp11: $(KERNEL_DISK) $(TB_KB11_MCA) neokb11 kb11-mca ## The clocks of the kernel of 2.11BSD on the core, by function (WORKLOADS)
	$(NICE) $(PYTHON) tests/pdp11/exec/kernel.py --out $(OUT)/perf-kernel --neokb11 $(BIN)/neokb11 \
	    --kernel $(BIN)/kb11-kernel --testbench $(TB_KB11_MCA) --disk $(KERNEL_DISK) --jobs $(KERNEL_JOBS) $(WORKLOADS)

# Faster functions for the C library of 2.11BSD (docs/pdp11/libc.md)
.PHONY: libc-pdp11
libc-pdp11: $(BSD_ROOT).stamp neokb11-exec ## Faster functions for libc of 2.11BSD: random tests, also of those of the system
	$(NICE) $(PYTHON) tests/pdp11/libc/libc.py --out $(OUT)/libc --exec $(BIN)/neokb11-exec --root $(BSD_ROOT)

# 2.11BSD with these functions and those of libfm in its libraries, in which it builds all its programs again. This takes
# about half an hour, one time. Then the programs must give the same output as those of the original system.
FAST_FILES = $(wildcard tests/pdp11/libc/*.[cs] tests/pdp11/libfm/*.s) tests/pdp11/libc/install.sh
.PHONY: bsd-world
$(BSD)/fast.dsk: tests/pdp11/211bsd/world.py $(FAST_FILES) $(BSD)/net.dsk | neokb11
	$(NICE) $(PYTHON) tests/pdp11/211bsd/world.py --neokb11 $(BIN)/neokb11 --disk $(BSD)/net.dsk --out $@
$(OUT)/211bsd-fast-root.stamp: $(BSD)/fast.dsk tests/pdp11/211bsd/guest.py | neokb11
	$(NICE) $(PYTHON) tests/pdp11/211bsd/guest.py root $(BIN)/neokb11 $< $(OUT)/211bsd-fast-root
	touch $@
bsd-world: $(OUT)/211bsd-fast-root.stamp neokb11 neokb11-exec ## 2.11BSD builds itself again with the faster functions: 211bsd-install/fast.dsk
	$(NICE) $(PYTHON) tests/pdp11/exec/exec.py --out $(OUT)/exec-fast --neokb11 $(BIN)/neokb11 --exec $(BIN)/neokb11-exec \
	    --disk $(BSD)/net.dsk --root $(OUT)/211bsd-fast-root --libraries

# The complete 2.11BSD from kb11cc, against that from the compiler of the system (docs/pdp11/exec.md, "The complete system")
.PHONY: system-pdp11
system-pdp11: $(OUT)/211bsd-fast-root.stamp neokb11 neokb11-exec ## All programs of 2.11BSD from kb11cc: the same output, and they build the same system
	$(MAKE) -C 3rdparty/kb11cc
	$(NICE) $(PYTHON) tests/pdp11/system/system.py --out $(OUT)/system --neokb11 $(BIN)/neokb11 --exec $(BIN)/neokb11-exec \
	    --disk $(BSD)/fast.dsk --root $(OUT)/211bsd-fast-root --kb11cc 3rdparty/kb11cc

# kb11cc in 2.11BSD, and a kernel from it (docs/pdp11/exec.md, "The compiler and the kernel")
.PHONY: native-pdp11
NATIVE = $(BSD)/native.dsk
$(NATIVE): tests/pdp11/211bsd/native.py $(wildcard 3rdparty/kb11cc/src/*) $(BSD)/fast.dsk | neokb11
	$(NICE) $(PYTHON) tests/pdp11/211bsd/native.py --neokb11 $(BIN)/neokb11 --disk $(BSD)/fast.dsk --kb11cc 3rdparty/kb11cc --out $@
native-pdp11: $(NATIVE) neokb11 ## kb11cc compiles itself and the kernel in 2.11BSD; then the network and the lines with it
	$(NICE) $(PYTHON) tests/pdp11/211bsd/net.py $(BIN)/neokb11 $< $(OUT)/native-slip slip
	$(NICE) $(PYTHON) tests/pdp11/211bsd/net.py $(BIN)/neokb11 $< $(OUT)/native-deuna deuna
	$(NICE) $(PYTHON) tests/pdp11/211bsd/lines.py $(BIN)/neokb11 $< $(OUT)/native-lines

# The faster mathematical functions for 2.11BSD (docs/pdp11/libfm.md)
.PHONY: libfm-pdp11 libfm-clocks-pdp11
LIBFM = $(OUT)/libfm
libfm-pdp11: $(BSD_ROOT).stamp neokb11-exec ## A faster libm for 2.11BSD: its tape, and its errors against those of libm
	$(NICE) $(PYTHON) tests/pdp11/libfm/libfm.py --out $(LIBFM) --exec $(BIN)/neokb11-exec --root $(BSD_ROOT)
libfm-clocks-pdp11: libfm-pdp11 $(TB_KB11_MCA) kb11-mca bench-disk-pdp11 ## The clocks of these functions on the core
	$(NICE) $(PYTHON) tests/pdp11/libfm/libfm.py --out $(LIBFM) --clocks $(BENCH)/library $(MCA_PDP11)

# The performance model of the core in the PL (docs/pdp11/perf-model.md): some minutes, less
# with -j.
perf-pdp11: perf-pdp11-unix perf-pdp11-bsd ## The instructions for each clock of the performance model
PERF_DISK_unix   = $(KB11_UNIX)
PERF_SCRIPT_unix = unix-v5/kernel.script
PERF_DISK_bsd    = $(BSD)/system.dsk
PERF_SCRIPT_bsd  = 211bsd/session.script
.PHONY: perf-pdp11-unix perf-pdp11-bsd
perf-pdp11-unix: need-KB11_UNIX
perf-pdp11-bsd: $(BSD)/system.dsk
perf-pdp11-unix perf-pdp11-bsd: perf-pdp11-%: kb11-perf
	mkdir -p $(OUT)/perf-pdp11/$*
	cat $(PERF_DISK_$*) >$(OUT)/perf-pdp11/$*/system.dsk
	$(NICE) $(BIN)/kb11-perf tests/pdp11/$(PERF_SCRIPT_$*) $(OUT)/perf-pdp11/$* >$(OUT)/perf-pdp11/$*/report.txt; \
	    rc=$$?; cat $(OUT)/perf-pdp11/$*/report.txt; exit $$rc

# The core itself on samples of the same workloads, each instruction against the emulator.
CORE_PARTS ?= 5
perf-core-pdp11: perf-core-pdp11-unix perf-core-pdp11-bsd ## The same on the Verilator model of the core
.PHONY: perf-core-pdp11-unix perf-core-pdp11-bsd
perf-core-pdp11-unix: need-KB11_UNIX
perf-core-pdp11-bsd: $(BSD)/system.dsk
perf-core-pdp11-unix perf-core-pdp11-bsd: perf-core-pdp11-%: $(TB_KB11) kb11-cosim
	$(NICE) sh tests/pdp11/core-samples.sh $(BIN)/kb11-cosim $(TB_KB11) tests/pdp11/$(PERF_SCRIPT_$*) \
	    $(PERF_DISK_$*) $(OUT)/perf-core-pdp11/$* $(CORE_PARTS) >$(OUT)/perf-core-pdp11-$*.txt
	head -n 25 $(OUT)/perf-core-pdp11-$*.txt
