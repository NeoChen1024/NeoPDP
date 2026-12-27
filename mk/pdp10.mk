# NeoKS10. KS10_ITS_DISK names rp0.dsk of the ITS build; its tapes are in the same
# directory. It is a third-party file: each target works on a copy in the build output.

##@ NeoKS10 (KS10_ITS_DISK=<rp0.dsk> or local.mk)

ITS_DISK = $(abspath $(KS10_ITS_DISK))
NEOKS10  = $(BIN)/neoks10
ITS_TEST = tests/pdp10/its-boot

ITS_BOOT_PARTS = its-boot-soft its-boot-neoks10 its-checkpoint its-chaosnet its-tcp its-boot-core its-boot-pl
.PHONY: its-boot $(ITS_BOOT_PARTS)
its-boot: $(ITS_BOOT_PARTS) ## ITS on each processor: all its-* below, without its-build
$(ITS_BOOT_PARTS): need-KS10_ITS_DISK
its-boot-neoks10 its-checkpoint its-chaosnet its-tcp its-boot-pl: neoks10

its-boot-soft: ## The tests of ks10-core-soft that need the disk image
	cd emu && KS10_ITS_DISK="$(ITS_DISK)" $(TEST) -p ks10-core-soft --test idle --test next_event --test tape

its-boot-neoks10: ## A boot on soft and uop, and the replay of its record
	$(NICE) sh $(ITS_TEST)/boot.sh $(NEOKS10) "$(ITS_DISK)" $(OUT)/its-boot

its-checkpoint: ## Checkpoints of soft and uop, each loaded on both
	$(NICE) sh $(ITS_TEST)/checkpoint.sh $(NEOKS10) "$(ITS_DISK)" $(OUT)/its-checkpoint

its-chaosnet: ## Two machines on one Chaosnet
	$(NICE) sh $(ITS_TEST)/chaosnet.sh $(NEOKS10) "$(ITS_DISK)" $(OUT)/its-chaosnet

its-tcp: ## TCP/IP between ITS and programs of this computer
	$(NICE) $(PYTHON) $(ITS_TEST)/tcp.py $(NEOKS10) "$(ITS_DISK)" $(OUT)/its-tcp

# The boot, a login and MIDAS on the pipelined core in simulation, against
# ks10-core-soft (docs/pdp10/core.md, "The comparison"). The parts run in parallel.
ITS_CORE_PARTS ?= 8
its-boot-core: need-KS10_ITS_DISK $(TB_PDP10) ks10-cosim ## The core in simulation, against soft
	rm -rf $(OUT)/its-core && mkdir -p $(OUT)/its-core
	$(COSIM) $(TB_PDP10) --its "$(ITS_DISK)" $(OUT)/its-core $(ITS_CORE_PARTS)

# The same work on the core with its registers, with the driver of the PS. Then neoks10
# runs the start of the boot on it.
ITS_PL_PARTS ?= 8
its-boot-pl: need-KS10_ITS_DISK $(TB_PDP10_PL) ## The core with the driver of the PS, and neoks10 --cpu pl
	cd emu && KS10_PL_MODEL=$(abspath $(TB_PDP10_PL)) KS10_ITS_DISK="$(ITS_DISK)" KS10_PL_PARTS=$(ITS_PL_PARTS) \
	    $(TEST) -p ks10-core-pl --test its_boot -- --nocapture
	$(NICE) sh $(ITS_TEST)/pl.sh $(NEOKS10) $(abspath $(TB_PDP10_PL)) "$(ITS_DISK)" $(OUT)/its-pl

.PHONY: its-build
its-build: need-KS10_ITS_DISK neoks10 ## The ITS build on neoks10 (options: tests/pdp10/its-build/build.sh)
	$(NICE) sh tests/pdp10/its-build/build.sh $(NEOKS10) "$(ITS_DISK)" $(ITS_TREE) $(OUT)/its-build

# No nice: the times are the result.
MIPS_CPU ?= soft
.PHONY: mips
mips: need-KS10_ITS_DISK neoks10 ## The rate of a processor (MIPS_CPU=soft or uop)
	sh tests/pdp10/mips/mips.sh $(NEOKS10) "$(ITS_DISK)" $(OUT)/mips $(MIPS_CPU)

# The performance model of the pipelined core (docs/pdp10/perf-model.md). It fails if the
# decoder of the model does not agree with the processor.
.PHONY: perf
perf: need-KS10_ITS_DISK ks10-perf ## The clocks for each instruction of the performance model
	mkdir -p $(OUT)/perf
	$(NICE) $(BIN)/ks10-perf "$(ITS_DISK)" $(OUT)/perf/rp0.dsk > $(OUT)/perf/report.txt; \
	    rc=$$?; cat $(OUT)/perf/report.txt; exit $$rc

# Part A of docs/pdp10/mem-path-experiment.md: the cache model, and the trace of the ITS
# boot on the microcode-level model.
CACHESIM = $(BUILD_DIR)/tb/cachesim/cachesim
$(CACHESIM): tb/pdp10/cachesim/cachesim.cpp
	mkdir -p $(dir $@)
	$(CXX) -std=c++17 -O2 -Wall -Wextra -Werror -o $@ $<

.PHONY: check-cachesim mem-trace
check-cachesim: $(CACHESIM)
	$(CACHESIM) --test

mem-trace: need-KS10_ITS_DISK $(CACHESIM) ## The memory cycles of the ITS boot on the cache model
	cd emu && $(BUILD) -p ks10-core-uop --example mem_trace
	mkdir -p $(OUT)/mem-trace
	$(NICE) $(BIN)/examples/mem_trace "$(ITS_DISK)" $(OUT)/mem-trace/rp0.dsk $(OUT)/mem-trace/its-boot.trace
	$(NICE) $(CACHESIM) $(OUT)/mem-trace/its-boot.trace

# The listing KSHACK; MCR 262 from output.tape, the dump tape of the ITS build. itstar
# extracts it, again only if the tape is newer.
MICROCODE_DIR     = $(OUT)/microcode
MICROCODE_LISTING = $(MICROCODE_DIR)/mcr.262
ITSTAR            = $(ITS_TREE)/tools/itstar
$(MICROCODE_LISTING): $(dir $(ITS_DISK))output.tape | need-KS10_ITS_DISK $(ITSTAR)/itstar.c
	rm -rf $(MICROCODE_DIR)/tape && mkdir -p $(MICROCODE_DIR)/tape
	$(CC) -O2 -o $(MICROCODE_DIR)/itstar $(addprefix $(ITSTAR)/,itstar.c dirlst.c pack.c tapeio.c tm03.c unpack.c zopen.c)
	cd $(MICROCODE_DIR)/tape && $(NICE) ../itstar -xf "$<" > ../itstar.log
	cp $(MICROCODE_DIR)/tape/kshack/mcr.262 $@.new && mv $@.new $@
	rm -rf $(MICROCODE_DIR)/tape

.PHONY: microcode
microcode: need-KS10_ITS_DISK $(MICROCODE_LISTING) ## The assembly against the listing, and the tests of uop that need the disk
	$(PYTHON) spec/pdp10/micro.py --its $(ITS_TREE) --compare $(MICROCODE_LISTING)
	cd emu && KS10_ITS_DISK="$(ITS_DISK)" $(NICE) $(CARGO) test --locked -p ks10-core-uop \
	    --test ram_file --test its_boot --test resume -- --nocapture

# The DEC KS10 diagnostics (docs/pdp10/verification.md, "Diagnostics") and other tapes from
# `make references`. t10backup extracts the files, again only if the tape is newer than
# the stamp. V130 is a listing in the submodule 3rdparty/KS10FPGA; its test says SKIPPED
# without it.
DIAG_DIR        = $(OUT)/diag
DIAG_STAMP      = $(DIAG_DIR)/extracted
UCODE_V123_DIR  = $(DIAG_DIR)/v123
TOPS10_TAPE     = $(DIAG_DIR)/tops10/t704.tap
UCODE_V130     ?= $(abspath 3rdparty/KS10FPGA/microcode/V130/ks10.mcr)
TAPES           = references/trailing-edge/tapes
TAPEUTILS       = $(ITS_TREE)/tools/tapeutils
T10BACKUP       = $(DIAG_DIR)/t10backup

$(DIAG_STAMP): $(TAPES)/ks_diag_gs.tap.bz2 | $(TAPEUTILS)/t10backup.c
	rm -rf $(DIAG_DIR) && mkdir -p $(DIAG_DIR)/files
	$(CC) -O2 -o $(T10BACKUP) $(TAPEUTILS)/t10backup.c $(TAPEUTILS)/tapeio.c
	bunzip2 -c $< > $(DIAG_DIR)/ks_diag_gs.tap
	cd $(DIAG_DIR)/files && $(T10BACKUP) -x -f ../ks_diag_gs.tap '*' > ../t10backup.log
	touch $@

$(UCODE_V123_DIR)/extracted: $(TAPES)/bb-m917a-bk_t1020_ks_mcrd_v123.tap.bz2 $(DIAG_STAMP)
	rm -rf $(UCODE_V123_DIR) && mkdir -p $(UCODE_V123_DIR)/files
	bunzip2 -c $< > $(UCODE_V123_DIR)/v123.tap
	cd $(UCODE_V123_DIR)/files && $(T10BACKUP) -x -f ../v123.tap '*' > ../t10backup.log
	touch $@

$(TOPS10_TAPE): $(TAPES)/tops10_ks_bootable_bb-x138c-bb_704.tap.bz2 $(DIAG_STAMP)
	mkdir -p $(dir $@)
	bunzip2 -c $< > $@

.PHONY: diag-pdp10 diag-soft diag-uop diag-core
diag-pdp10: diag-soft diag-uop diag-core ## The DEC diagnostics on each processor

diag-soft: $(DIAG_STAMP)
	cd emu && KS10_DIAG_DIR=$(DIAG_DIR)/files $(TEST) -p ks10-core-soft --test diag -- --nocapture

# With the ITS microcode and the DEC microcodes, and the start of TOPS-10 from its tape.
diag-uop: $(DIAG_STAMP) $(UCODE_V123_DIR)/extracted $(TOPS10_TAPE)
	cd emu && KS10_DIAG_DIR=$(DIAG_DIR)/files KS10_UCODE_V130=$(UCODE_V130) \
	    KS10_UCODE_V123=$(UCODE_V123_DIR)/files/ks10.ram KS10_TOPS10_TAPE=$(TOPS10_TAPE) \
	    $(TEST) -p ks10-core-uop --test diag --test tops10_tape --test dsxla -- --nocapture

# Without paging, up to DIAG_PASSES passes of each program.
DIAG_PASSES ?= 2
diag-core: $(TB_PDP10) ks10-cosim $(DIAG_STAMP)
	KS10_DIAG_DIR=$(DIAG_DIR)/files $(COSIM) $(TB_PDP10) --diag $(DIAG_PASSES)

# The DEC 8080 console program (docs/pdp10/csl-model.md, "The program"): the ROM images
# of version 5.2, and the tape with its listing and sources.
CSL_DIR = $(OUT)/csl
$(CSL_DIR)/extracted: references/bitsavers/pdf/dec/pdp10/KS10/firmware/KS10_CSL_V5.2.zip \
                      $(TAPES)/ks10_8080_microcode.tap.bz2 $(DIAG_STAMP)
	rm -rf $(CSL_DIR) && mkdir -p $(CSL_DIR)/rom $(CSL_DIR)/tape
	$(PYTHON) -m zipfile -e $(word 1,$^) $(CSL_DIR)/rom
	bunzip2 -c $(word 2,$^) > $(CSL_DIR)/ks10_8080_microcode.tap
	cd $(CSL_DIR)/tape && $(T10BACKUP) -x -f ../ks10_8080_microcode.tap '*' > ../t10backup.log
	touch $@

# Without KS10_ITS_DISK, the test that boots ITS says SKIPPED.
.PHONY: csl
csl: $(CSL_DIR)/extracted ## The model of the CSL board with the DEC 8080 console program
	cd emu && KS10_CSL_DIR=$(CSL_DIR) KS10_ITS_DISK="$(ITS_DISK)" $(TEST) -p ks10-csl -- --nocapture
