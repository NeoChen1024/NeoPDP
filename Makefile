# The commands of this repository. `make` without a target lists them.
# AGENTS.md, "Build and verification", tells which ones a change needs.
#
# This file has what is for all machines. mk/ has the rest: rtl.mk (the logic),
# pdp10.mk, pdp11.mk, and oracle.mk (the reference emulators and the manuals).
# A test with more than some lines of shell is a script in tests/.

PYTHON    ?= python3
CARGO     ?= cargo
VERILATOR ?= verilator
# For all heavy jobs.
NICE      ?= nice -n 19
BUILD_DIR ?= build

# local.mk gives the paths of the local disk images, so that the command line
# does not need them. git ignores it. An example:
#   KS10_ITS_DISK = /path/to/its/out/pdp10-ks/rp0.dsk
#   KB11_XXDP     = /path/to/xxdp-rl01.dsk
#   KB11_RT11     = /path/to/rt11-rk05.dsk
#   KB11_UNIX     = /path/to/unix-v5-rk05.dsk
-include local.mk

# The recipes give these variables to the tests that need them. Without this line,
# a variable of the command line reaches every recipe, and `cargo test` of
# check-rust also runs the tests of the disk images.
unexport $(filter KS10_% KB11_%,$(.VARIABLES))

OUT      = $(abspath $(BUILD_DIR))
ITS_TREE = 3rdparty/its
BUILD    = $(NICE) $(CARGO) build --locked --release
TEST     = $(NICE) $(CARGO) test --locked --release
BIN      = $(CURDIR)/emu/target/release

.DEFAULT_GOAL := help
.PHONY: help
help: ## List the targets
	@awk -F ':.*## ' '/^##@ / { print "\n" substr($$0, 5) } \
	    /^[a-z0-9-]+:.*## / { printf "  %-20s %s\n", $$1, $$2 }' $(MAKEFILE_LIST)

##@ All machines

# The generators: $(1) is empty, or --check to compare only. The ITS sources of the
# submodule are compared with the tables in both cases.
define generators
	$(PYTHON) spec/common/gen_unibus.py $(1)
	$(PYTHON) spec/common/gen_regmap.py $(1) pdp10 ks10-core-pl
	$(PYTHON) spec/common/gen_regmap.py $(1) pdp11 kb11-core-pl
	$(PYTHON) spec/pdp10/gen_instructions.py $(1) --its $(ITS_TREE)
	$(PYTHON) spec/pdp10/gen_devices.py $(1) --its $(ITS_TREE)
	$(PYTHON) spec/pdp10/gen_microcode.py $(1) --its $(ITS_TREE)
	$(PYTHON) spec/pdp10/gen_impldef.py $(1)
	$(PYTHON) spec/pdp10/gen_state.py $(1)
	$(PYTHON) spec/pdp10/gen_ecc.py $(1) --its $(ITS_TREE)
	$(PYTHON) spec/common/gen_panel.py $(1) spec/pdp10/panel.toml emu/pdp10/ks10-panel/src/table.rs rtl/pdp10/gen
	$(PYTHON) spec/pdp11/gen_pdp11.py $(1)
	$(PYTHON) spec/common/gen_panel.py $(1) spec/pdp11/panel.toml emu/pdp11/kb11-panel/src/table.rs rtl/pdp11/gen
endef
CONSOLE_MD = cd emu && $(CARGO) run -q --locked -p $(1) -- help --markdown

.PHONY: gen check check-gen check-py check-rust
gen: ## Write the files that come from spec/
	$(call generators,)
	$(call CONSOLE_MD,neoks10) > ../docs/pdp10/console.md
	$(call CONSOLE_MD,neokb11) > ../docs/pdp11/console.md
	$(call CONSOLE_MD,kdb) > ../docs/pdp11/kdb.md

check: check-gen check-py check-rust check-rtl check-cachesim check-oracle-pdp10 check-oracle-pdp11 ## Format, lint, unit tests, generated files, short random runs

check-gen:
	$(call generators,--check)
	$(call CONSOLE_MD,neoks10) | diff -u ../docs/pdp10/console.md -
	$(call CONSOLE_MD,neokb11) | diff -u ../docs/pdp11/console.md -
	$(call CONSOLE_MD,kdb) | diff -u ../docs/pdp11/kdb.md -

check-py:
	for d in common pdp10 pdp11; do $(PYTHON) -m unittest discover -s spec/$$d || exit 1; done

check-rust:
	cd emu && $(CARGO) fmt --check
	cd emu && $(NICE) $(CARGO) clippy --locked --all-targets -- -D warnings
	cd emu && $(NICE) $(CARGO) test --locked

# verify runs the rows of AGENTS.md that need no choice, as parallel jobs with
# `make -j`. verify-build compiles the programs first, so that the jobs do not wait
# for the build lock of cargo. -k runs the other jobs after a failure; -Otarget keeps
# the output of each job together.
BSD_TAPE = references/tuhs/Archive/Distributions/UCB/2BSD/2.11BSD-PL500/PL500.tap.bz2
# local.mk can name a newer tape that is not released yet.
NEOKB11_TAPE ?= references/github/NeoChen1024/2.11BSD/releases/download/pl500-neokb11-3/2.11BSD-NeoKB11.tap.bz2
ROWS_PDP10 = microcode diag-pdp10 its-boot
ROWS_PDP11 = diag-pdp11 rt11-boot unix-boot bsd-boot bsd-ra92 bsd-net bsd-lines bsd-inodes exec-pdp11
NEED_PDP10 = need-KS10_ITS_DISK
NEED_PDP11 = need-KB11_XXDP need-KB11_RT11 need-KB11_UNIX $(BSD_TAPE) $(NEOKB11_TAPE)
.PHONY: verify verify-pdp10 verify-pdp11 verify-build
verify: $(NEED_PDP10) $(NEED_PDP11) verify-build ## check and the rows of both machines (use make -j)
	+$(MAKE) -k -Otarget check $(ROWS_PDP10) $(ROWS_PDP11)

verify-pdp10: $(NEED_PDP10) verify-build ## check, microcode, diag-pdp10 and its-boot
	+$(MAKE) -k -Otarget check $(ROWS_PDP10)

verify-pdp11: $(NEED_PDP11) verify-build ## check, diag-pdp11, rt11-boot, unix-boot, bsd-boot, bsd-ra92, bsd-net, bsd-lines, bsd-inodes and exec-pdp11
	+$(MAKE) -k -Otarget check $(ROWS_PDP11)

verify-build:
	cd emu && $(NICE) $(CARGO) test --locked --no-run
	cd emu && $(TEST) --no-run -p ks10-core-soft -p ks10-core-uop -p ks10-core-pl -p kb11-core-soft -p kb11-machine
	cd emu && $(BUILD) -p neoks10 -p ks10-cosim -p neokb11 -p neokb11-exec -p kdb

# The programs of emu/ for the board: static armv7 musl binaries in
# emu/target/armv7-unknown-linux-musleabihf/release/. emu/.cargo/config.toml has the
# linker. The tests run under qemu-arm (32-bit ABI, code only for ARM). The board has
# no window system, so it does not get the programs with a window.
CROSS_TARGET = armv7-unknown-linux-musleabihf
QEMU_ARM ?= qemu-arm
CROSS_PACKAGES = --workspace --exclude neoks10-panel --exclude neokb11-panel --exclude front-panel-window
.PHONY: cross
cross: ## The programs for the board, with their lint and unit tests
	cd emu && $(NICE) $(CARGO) clippy --locked $(CROSS_PACKAGES) --all-targets --target $(CROSS_TARGET) -- -D warnings
	cd emu && CARGO_TARGET_ARMV7_UNKNOWN_LINUX_MUSLEABIHF_RUNNER=$(QEMU_ARM) \
	    $(NICE) $(CARGO) test --locked $(CROSS_PACKAGES) --target $(CROSS_TARGET)
	cd emu && $(BUILD) $(CROSS_PACKAGES) --target $(CROSS_TARGET)

# The programs of emu/ for this computer. cargo knows if there is something to build.
PROGRAMS = neoks10 neokb11 ks10-cosim ks10-perf kb11-perf kb11-cosim kb11-mca neokb11-exec kdb
.PHONY: $(PROGRAMS)
$(PROGRAMS):
	cd emu && $(BUILD) -p $@

# A target that needs a local file has the prerequisite need-<variable>. The
# prerequisite of a file must be order-only (after |).
WHAT_KS10_ITS_DISK = rp0.dsk of the ITS build (pdp10-ks)
WHAT_KB11_XXDP     = an RL01 image of XXDP+
WHAT_KB11_RT11     = an RK05 image of RT-11
WHAT_KB11_UNIX     = an RK05 image of Unix V5
need-%:
	@test -f "$($*)" || { echo "$* must name $(WHAT_$*), on the command line or in local.mk" >&2; exit 2; }

# What to do if a third-party file is missing.
references/%:
	@test -f $@ || { echo "$@ is missing: run make references" >&2; exit 2; }
$(ITS_TREE)/tools/%:
	@test -f $@ || { echo "$@ is missing: run git -C $(ITS_TREE) submodule update --init tools/$(firstword $(subst /, ,$*))" >&2; exit 2; }

# rtl.mk is first: the prerequisites of the others use its variables.
include mk/rtl.mk mk/pdp10.mk mk/pdp11.mk mk/oracle.mk
