# The logic: lint, simulation, proofs, mutation and synthesis.

##@ Logic

# The pipelined core (docs/pdp10/core.md).
CORE_RTL = $(addprefix rtl/pdp10/, core/pdp10_pkg.sv gen/pdp10_ops_pkg.sv core/pdp10_decode.sv \
             core/pdp10_alu.sv core/pdp10_divide.sv core/pdp10_long.sv core/pdp10_float.sv core/pdp10_sys.sv \
             core/pdp10_page.sv core/pdp10_core.sv gen/ks10_ecc_pkg.sv core/pdp10_ram.sv core/pdp10_mem.sv \
             core/pdp10_cpu.sv)
# The parts of the registers of a core that know no machine. They need the regmap_pkg.sv of one.
PL_RTL = $(addprefix rtl/common/, pl/pl_port.sv pl/pl_link.sv pl/pl_trace.sv unibus/unibus_cells.sv panel/panel_lamps.sv)
# Its registers and the lamps, for the PS.
CORE_PL_RTL = rtl/pdp10/gen/regmap_pkg.sv rtl/pdp10/gen/panel_pkg.sv $(PL_RTL) rtl/pdp10/core/pdp10_panel.sv \
              rtl/pdp10/core/pdp10_cells.sv rtl/pdp10/core/pdp10_regs.sv rtl/pdp10/core/pdp10_pl.sv
# The picture of a front panel, without the cells of the FPGA. It also needs the
# panel_pkg.sv of a machine.
PANEL_RTL = $(addprefix rtl/common/panel/, panel_video.sv panel_tmds.sv panel_dvi.sv)
# The core of the PDP-11 (docs/pdp11/core.md).
KB11_RTL = $(addprefix rtl/pdp11/core/, kb11_pkg.sv kb11_decode.sv kb11_split.sv kb11_alu.sv kb11_queue.sv kb11_eis.sv kb11_fpu.sv kb11_fetch.sv kb11_dcache.sv kb11_banks.sv \
             kb11_core.sv)
# Its registers, its memory and the lamps, for the PS.
KB11_PL_RTL = rtl/pdp11/gen/regmap_pkg.sv rtl/pdp11/gen/panel_pkg.sv $(PL_RTL) \
              $(addprefix rtl/pdp11/core/, kb11_panel.sv kb11_mem.sv kb11_forget.sv kb11_regs.sv kb11_pl.sv)

.PHONY: check-rtl
check-rtl:
	$(VERILATOR) --lint-only -Wall rtl/pdp10/gen/regmap_pkg.sv
	$(VERILATOR) --lint-only -Wall rtl/pdp10/gen/ks10_ecc_pkg.sv
	$(VERILATOR) --lint-only -Wall -Wno-UNUSEDSIGNAL -Wno-PINMISSING --top-module pdp10_top \
	    tb/pdp10/core/lint_stubs.sv $(CORE_RTL) $(CORE_PL_RTL) \
	    $(PANEL_RTL) rtl/common/panel/panel_hdmi.sv rtl/pdp10/core/pdp10_top.sv
	$(VERILATOR) --lint-only -Wall -Wno-UNUSEDSIGNAL --top-module core_path rtl/pdp11/core-path/core_path.sv
	$(VERILATOR) --lint-only -Wall -Wno-UNUSEDSIGNAL -Wno-UNUSEDPARAM --top-module kb11_core $(KB11_RTL)
	$(VERILATOR) --lint-only -Wall -Wno-UNUSEDSIGNAL -Wno-UNUSEDPARAM -Wno-PINMISSING -Wno-PINCONNECTEMPTY --top-module kb11_top \
	    tb/pdp10/core/lint_stubs.sv $(KB11_RTL) $(KB11_PL_RTL) \
	    $(PANEL_RTL) rtl/common/panel/panel_hdmi.sv rtl/pdp11/core/kb11_top.sv

# A Verilator model. $(1) is the program, $(2) its sources, $(3) other files that it
# depends on, $(4) the options.
define verilate
$(1): $(2) $(3)
	mkdir -p $(1).obj
	$(NICE) $(VERILATOR) --cc --exe --build -j 0 -Wall $(4) -Mdir $(1).obj -o ../$(notdir $(1)) \
	    -CFLAGS -O2 -CFLAGS -std=c++17 $(2)
endef

# The core alone, for ks10-cosim. TB_PDP10_SMALL has a cache of 64 words, so that lines
# go and come often. TB_PDP10_FORM1 also has form 1 of the waits (docs/pdp10/core.md,
# "Waits and bypasses").
TB_PDP10       = $(BUILD_DIR)/tb/core/tb_core
TB_PDP10_SMALL = $(BUILD_DIR)/tb/core/tb_small
TB_PDP10_FORM1 = $(BUILD_DIR)/tb/core/tb_form1
TB_CORE_SOURCES = $(CORE_RTL) tb/pdp10/core/tb_core.cpp
TB_CORE_HEADERS = tb/common/pl/axi_memory.h
TB_CORE_OPTIONS = -Wno-UNUSEDSIGNAL --assert -CFLAGS -I$(CURDIR)/tb/common/pl
# The options of tb_pl.cpp: $(1) is the module, $(2) the machine, $(3) the words of 64 bits in a line.
tb_pl = --top-module $(1) --prefix Vpl -O3 -CFLAGS -I$(CURDIR)/tb/$(2)/gen -CFLAGS -DBEATS=$(3)
$(eval $(call verilate,$(TB_PDP10),$(TB_CORE_SOURCES),$(TB_CORE_HEADERS),$(TB_CORE_OPTIONS) --top-module pdp10_cpu))
$(eval $(call verilate,$(TB_PDP10_SMALL),$(TB_CORE_SOURCES),$(TB_CORE_HEADERS),$(TB_CORE_OPTIONS) --top-module pdp10_cpu -GSET_BITS=2))
$(eval $(call verilate,$(TB_PDP10_FORM1),$(TB_CORE_SOURCES),$(TB_CORE_HEADERS),$(TB_CORE_OPTIONS) --top-module pdp10_cpu -GSET_BITS=2 -GBYPASS=0 -GAHEAD=0))

# The core with its registers, for the program of the PS.
TB_PDP10_PL = $(BUILD_DIR)/tb/core/tb_pl
$(eval $(call verilate,$(TB_PDP10_PL),$(CORE_RTL) $(CORE_PL_RTL) tb/common/pl/tb_pl.cpp,$(TB_CORE_HEADERS) tb/pdp10/gen/regmap.h,$(TB_CORE_OPTIONS) $(call tb_pl,pdp10_pl,pdp10,8)))

# The picture of a front panel. $(1) is the program, $(2) the generated files of the
# machine. The second layout tests the parts that know no machine.
TB_PANEL_PDP10 = $(BUILD_DIR)/tb/panel/tb_pdp10
TB_PANEL_PDP11 = $(BUILD_DIR)/tb/panel/tb_pdp11
TB_PANEL_SOURCES = $(PANEL_RTL) rtl/common/panel/panel_lamps.sv tb/common/panel/panel_sim.sv tb/common/panel/tb_panel.cpp
tb_panel = $(call verilate,$(1),$(2)/panel_pkg.sv $(TB_PANEL_SOURCES),$(2)/panel_map.hex $(2)/panel_tiles.hex,-O3 --top-module panel_sim -GMAP_FILE='"$(CURDIR)/$(2)/panel_map.hex"' -GTILES_FILE='"$(CURDIR)/$(2)/panel_tiles.hex"')
$(eval $(call tb_panel,$(TB_PANEL_PDP10),rtl/pdp10/gen))
$(eval $(call tb_panel,$(TB_PANEL_PDP11),rtl/pdp11/gen))

.PHONY: cosim cosim-core cosim-pl cosim-panel cosim-pdp11 cosim-pl-pdp11 clocks-pdp11 clocks-pdp11-new
cosim: cosim-core cosim-pl cosim-panel cosim-pdp11 cosim-pl-pdp11 clocks-pdp11 cosim-exec-pdp11 ## The logic in simulation, against the emulator

COSIM_SEEDS  ?= 1 2 3 4
CORE_RECORDS ?= 300000
COSIM = $(NICE) $(BIN)/ks10-cosim
cosim-core: $(TB_PDP10) $(TB_PDP10_SMALL) $(TB_PDP10_FORM1) ks10-cosim ## Random programs on the core (COSIM_SEEDS, CORE_RECORDS)
	@pids=; for s in $(COSIM_SEEDS); do \
	    $(COSIM) $(TB_PDP10) --seed $$s --records $(CORE_RECORDS) & pids="$$pids $$!"; \
	    $(COSIM) $(TB_PDP10_SMALL) --no-clocks --seed 1$$s --records $(CORE_RECORDS) & pids="$$pids $$!"; \
	done; \
	$(COSIM) $(TB_PDP10_FORM1) --no-clocks --records $(CORE_RECORDS) & pids="$$pids $$!"; \
	fail=0; for p in $$pids; do wait $$p || fail=1; done; exit $$fail

cosim-pl: $(TB_PDP10_PL) ## Short programs through the registers, with the driver of the PS
	cd emu && KS10_PL_MODEL=$(abspath $(TB_PDP10_PL)) $(TEST) -q -p ks10-core-pl --test small

# The registers and the memories of the model start with random values. TB_KB11_SMALL has
# caches of 256 bytes, so that lines go and come often.
TB_KB11         = $(BUILD_DIR)/tb/kb11/tb_core
TB_KB11_SMALL   = $(BUILD_DIR)/tb/kb11/tb_small
TB_KB11_SOURCES = $(KB11_RTL) tb/pdp11/core/tb_core.cpp
TB_KB11_OPTIONS = -Wno-UNUSEDSIGNAL -Wno-UNUSEDPARAM --assert --x-initial unique --x-assign unique --top-module kb11_core
$(eval $(call verilate,$(TB_KB11),$(TB_KB11_SOURCES),,$(TB_KB11_OPTIONS)))
$(eval $(call verilate,$(TB_KB11_SMALL),$(TB_KB11_SOURCES),,$(TB_KB11_OPTIONS) -GSET_BITS=2))
# The same core as in TB_KB11, with a line for each clock, for kb11-mca (docs/pdp11/mca.md).
TB_KB11_MCA = $(BUILD_DIR)/tb/kb11/tb_mca
$(eval $(call verilate,$(TB_KB11_MCA),$(KB11_RTL) tb/pdp11/core/kb11_probe.sv tb/pdp11/core/tb_core.cpp,,$(TB_KB11_OPTIONS)))
# The core with its registers, for the program of the PS.
TB_KB11_PL = $(BUILD_DIR)/tb/kb11/tb_pl
$(eval $(call verilate,$(TB_KB11_PL),$(KB11_RTL) $(KB11_PL_RTL) tb/common/pl/tb_pl.cpp,$(TB_CORE_HEADERS) tb/pdp11/gen/regmap.h,$(TB_CORE_OPTIONS) -Wno-UNUSEDPARAM -Wno-PINCONNECTEMPTY $(call tb_pl,kb11_pl,pdp11,4)))
# From the seed 100 on, the programs have floating point, from the seed 200 on the work of a system, and from the
# seed 300 on writes into their own instructions.
cosim-pdp11: $(TB_KB11) $(TB_KB11_SMALL) kb11-cosim ## Random programs on the core of the PDP-11 (COSIM_SEEDS)
	@pids=; for s in $(COSIM_SEEDS); do \
	    $(NICE) $(BIN)/kb11-cosim $(TB_KB11) $$s & pids="$$pids $$!"; \
	    $(NICE) $(BIN)/kb11-cosim $(TB_KB11_SMALL) 1$$s & pids="$$pids $$!"; \
	    $(NICE) $(BIN)/kb11-cosim $(TB_KB11) 10$$s & pids="$$pids $$!"; \
	    $(NICE) $(BIN)/kb11-cosim $(TB_KB11_SMALL) 11$$s & pids="$$pids $$!"; \
	    $(NICE) $(BIN)/kb11-cosim $(TB_KB11) 20$$s & pids="$$pids $$!"; \
	    $(NICE) $(BIN)/kb11-cosim $(TB_KB11_SMALL) 21$$s & pids="$$pids $$!"; \
	    $(NICE) $(BIN)/kb11-cosim $(TB_KB11) 25$$s & pids="$$pids $$!"; \
	    $(NICE) $(BIN)/kb11-cosim $(TB_KB11) 30$$s & pids="$$pids $$!"; \
	    $(NICE) $(BIN)/kb11-cosim $(TB_KB11_SMALL) 31$$s & pids="$$pids $$!"; \
	    $(NICE) $(BIN)/kb11-cosim $(TB_KB11_SMALL) 35$$s & pids="$$pids $$!"; \
	    $(NICE) $(BIN)/kb11-cosim $(TB_KB11) 40$$s & pids="$$pids $$!"; \
	    $(NICE) $(BIN)/kb11-cosim $(TB_KB11_SMALL) 41$$s & pids="$$pids $$!"; \
	    $(NICE) $(BIN)/kb11-cosim $(TB_KB11) 50$$s & pids="$$pids $$!"; \
	    $(NICE) $(BIN)/kb11-cosim $(TB_KB11_SMALL) 51$$s & pids="$$pids $$!"; \
	done; \
	$(NICE) tests/pdp11/core-seeds.sh $(BIN)/kb11-cosim $(TB_KB11) $(TB_KB11_SMALL) & pids="$$pids $$!"; \
	fail=0; for p in $$pids; do wait $$p || fail=1; done; exit $$fail

MCA_PDP11 = $(BIN)/kb11-mca --tools $(GCC_PDP11)/bin --testbench $(TB_KB11_MCA)
# The clocks of the programs in tests/pdp11/clocks/ must be those of clocks.txt. `make clocks-pdp11-new` writes that file.
CLOCKS_PDP11 = $(BUILD_DIR)/tb/kb11/clocks.txt
clocks-pdp11 clocks-pdp11-new: $(TB_KB11_MCA) kb11-mca
clocks-pdp11: ## The clocks of small programs on the core of the PDP-11, against those in the repository
	@if [ ! -x $(GCC_PDP11)/bin/pdp11-aout-as ]; then echo "$@: SKIPPED, no assembler (make gcc-pdp11)"; exit 0; fi; \
	$(NICE) $(MCA_PDP11) --short tests/pdp11/clocks/*.s >$(CLOCKS_PDP11) && diff -u tests/pdp11/clocks.txt $(CLOCKS_PDP11)
clocks-pdp11-new: ## Write the clocks of the core as it is now into the repository
	$(NICE) $(MCA_PDP11) --short tests/pdp11/clocks/*.s >$(CLOCKS_PDP11) && cp $(CLOCKS_PDP11) tests/pdp11/clocks.txt

cosim-pl-pdp11: $(TB_KB11_PL) ## Random programs with devices, with the driver of the PS
	cd emu && KB11_PL_MODEL=$(abspath $(TB_KB11_PL)) $(TEST) -q -p kb11-core-pl --test small
	cd emu && PL_RANDOM=1 KB11_PL_MODEL=$(abspath $(TB_KB11_PL)) $(TEST) -q -p kb11-core-pl --test small
	cd emu && PL_ERRORS=1 KB11_PL_MODEL=$(abspath $(TB_KB11_PL)) $(TEST) -q -p kb11-core-pl --test small
	cd emu && KB11_PL_MODEL=$(abspath $(TB_KB11_PL)) $(TEST) -q -p neokb11 in_the_pl

# These programs take some minutes, so they are not a part of `cosim`.
.PHONY: diag-core-pdp11
diag-core-pdp11: need-KB11_XXDP $(TB_KB11) kb11-cosim ## The DEC diagnostics on the core of the PDP-11
	$(NICE) tests/pdp11/core-diag.sh $(BIN)/kb11-cosim $(TB_KB11) $(KB11_XXDP)

cosim-panel: $(TB_PANEL_PDP10) $(TB_PANEL_PDP11) ## The picture of the front panels
	cd emu && PANEL_MODEL=$(abspath $(TB_PANEL_PDP10)) $(TEST) -q -p ks10-panel --test pl
	cd emu && PANEL_MODEL=$(abspath $(TB_PANEL_PDP11)) $(TEST) -q -p front-panel --test pl

# SymbiYosys tasks, each with a limit of 600 s (the timeout option of the .sby file).
# A timeout is not a pass. All modules run; the exit status is 1 if a task of any
# module did not pass.
FORMAL_MODULES = pdp10_mem pdp10_regs unibus_cells pl_link kb11_forget
.PHONY: formal
formal: ## The proofs of the files <MODULE>.sby in tb/, or all
	@mkdir -p $(OUT)/formal
	@fail=0; for m in $(or $(MODULE),$(FORMAL_MODULES)); do \
	    log=$(OUT)/formal/$$m.log; \
	    (cd $$(dirname tb/*/*/$$m.sby) && $(NICE) sby -f --prefix $(OUT)/formal/$$m $$m.sby) > $$log 2>&1; rc=$$?; \
	    grep -E "DONE \(" $$log | sed "s/^/$$m: /"; \
	    if [ $$rc -ne 0 ]; then echo "$$m: sby exit status $$rc, see $$log"; fail=1; fi; \
	done; exit $$fail

# MATCH=<regex> mutates only the lines that match it (the code of a new behaviour).
MUTANTS ?= 20
.PHONY: mutate
mutate: ks10-cosim kb11-cosim kb11-mca ## Mutants of a module of rtl/: MODULE=pdp10_mem [MATCH=<regex>] [MUTANTS=20]
	$(PYTHON) tb/mutate.py --module $(MODULE) --count $(MUTANTS) $(if $(MATCH),--match '$(MATCH)')

# Only the period of 10 ns gives a bitstream. Another period is a measurement. Set
# VIVADO if vivado is not in PATH.
PERIODS ?= 10
.PHONY: synth synth-pdp11
synth: ## Vivado: the core for each of PERIODS in ns, in build/fpga/core-<period>/
	@for p in $(PERIODS); do \
	    PERIOD=$$p OUT=$(OUT)/fpga/core-$$p sh fpga/pdp10/core/build.sh || exit 1; \
	done

synth-pdp11: ## The same for the core of the PDP-11, in build/fpga/kb11-<period>/
	@for p in $(PERIODS); do \
	    PERIOD=$$p OUT=$(OUT)/fpga/kb11-$$p sh fpga/pdp11/core/build.sh || exit 1; \
	done
