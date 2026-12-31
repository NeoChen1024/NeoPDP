# The reference emulators with their trace hooks (oracle/), the random programs on them,
# and the manuals. The builds work on copies in the build output.

##@ References

ORACLE_DIR   = $(OUT)/oracle
ORACLE_SIMH  = $(ORACLE_DIR)/sims/BIN/pdp10-ks
ORACLE_KLH10 = $(ORACLE_DIR)/klh10/tmp/bld-ks-its/kn10-ks-its
ORACLE_PDP11 = $(ORACLE_DIR)/simh-pdp11/BIN/pdp11
# A field of a pin file, for example $(call pin,sims,commit).
pin = $(shell sed -n 's/^$(2) //p' oracle/$(1).pin)

# Random programs. A missing emulator gives SKIPPED and no failure.
ORACLE_CASES ?= 2000
.PHONY: check-oracle-pdp10 check-oracle-pdp11
check-oracle-pdp10:
	@vars=""; \
	if [ -x $(ORACLE_SIMH) ]; then vars="$$vars KS10_ORACLE=$(ORACLE_SIMH)"; \
	else echo "$@: SIMH SKIPPED, $(ORACLE_SIMH) is missing (make oracle-pdp10)"; fi; \
	if [ -x $(ORACLE_KLH10) ]; then vars="$$vars KS10_ORACLE_KLH10=$(ORACLE_KLH10)"; \
	else echo "$@: KLH10 SKIPPED, $(ORACLE_KLH10) is missing (make oracle-pdp10)"; fi; \
	if [ -n "$$vars" ]; then \
	    cd emu && env $$vars KS10_ORACLE_CASES=$(ORACLE_CASES) $(TEST) -q -p ks10-core-soft --test oracle -- --nocapture; \
	fi

# PDP11_CASES programs for each seed. The seeds run at the same time.
PDP11_SEEDS ?= 1 2 3 4
PDP11_CASES ?= 5000
check-oracle-pdp11:
	@if [ ! -x $(ORACLE_PDP11) ]; then echo "$@: SKIPPED, $(ORACLE_PDP11) is missing (make oracle-pdp11)"; exit 0; fi; \
	cd emu && $(TEST) -q --no-run -p kb11-core-soft --test oracle --test disasm || exit 1; \
	env KB11_ORACLE=$(ORACLE_PDP11) $(TEST) -q -p kb11-core-soft --test disasm -- --nocapture & pids=$$!; \
	for seed in $(PDP11_SEEDS); do \
	    env KB11_ORACLE=$(ORACLE_PDP11) KB11_SEED=$$seed KB11_CASES=$(PDP11_CASES) \
	        $(TEST) -q -p kb11-core-soft --test oracle -- --nocapture & pids="$$pids $$!"; \
	done; \
	fail=0; for p in $$pids; do wait $$p || fail=1; done; exit $$fail

# Those of the KS10 are submodules of 3rdparty/its. $(call copy,NAME,DIRECTORY) copies
# tools/NAME to DIRECTORY and applies the trace hook. The submodule must be at the commit
# of its pin file.
define copy
	@test "$$(git -C $(ITS_TREE)/tools/$(1) rev-parse HEAD)" = "$(call pin,$(1),commit)" || \
	    { echo "$@: tools/$(1) is not at the commit of oracle/$(1).pin" >&2; exit 2; }
	rm -rf $(2) && mkdir -p $(2)
	git -C $(ITS_TREE)/tools/$(1) archive HEAD | tar -x -C $(2)
	cd $(2) && patch -p1 < $(CURDIR)/oracle/$(1)-trace.patch
endef

.PHONY: oracle-pdp10 oracle-sims oracle-klh10 oracle-pdp11
oracle-pdp10: oracle-sims oracle-klh10 ## Build SIMH pdp10-ks and KLH10 with the trace hooks

oracle-sims: $(ITS_TREE)/tools/sims/makefile
	$(call copy,sims,$(ORACLE_DIR)/sims)
	$(NICE) $(MAKE) -C $(ORACLE_DIR)/sims pdp10-ks

# The configuration of the ITS tree (its Makefile, target $(KLH10)).
oracle-klh10: $(ITS_TREE)/tools/klh10/configure.ac
	$(call copy,klh10,$(ORACLE_DIR)/klh10)
	cd $(ORACLE_DIR)/klh10 && ./autogen.sh
	mkdir -p $(ORACLE_DIR)/klh10/tmp
	cd $(ORACLE_DIR)/klh10/tmp && CONFFLAGS_USR="-DKLH10_DEV_DPTM03=0" ../configure
	$(NICE) $(MAKE) -C $(ORACLE_DIR)/klh10/tmp/bld-ks-its

# The PDP-11 of SIMH is not in a submodule.
oracle-pdp11: ## Get SIMH from the network and build its PDP-11 with the trace hook
	rm -rf $(ORACLE_DIR)/simh-pdp11 && git init -q $(ORACLE_DIR)/simh-pdp11
	git -C $(ORACLE_DIR)/simh-pdp11 fetch -q --depth 1 $(call pin,simh-pdp11,url) $(call pin,simh-pdp11,commit)
	git -C $(ORACLE_DIR)/simh-pdp11 checkout -q FETCH_HEAD
	cd $(ORACLE_DIR)/simh-pdp11 && patch -p1 --binary < $(CURDIR)/oracle/simh-pdp11-trace.patch
	$(NICE) $(MAKE) -C $(ORACLE_DIR)/simh-pdp11 pdp11 TESTS=0 NONETWORK=1 NOVIDEO=1

# bitsavers.org has an rsync server; the other sites are read with curl. The files keep
# their path of the site.
TRAILING_EDGE = https://pdp-10.trailing-edge.com/
TUHS          = https://www.tuhs.org/
GITHUB        = https://github.com/
# $(call curl-site,DIRECTORY,URL)
define curl-site
	@for p in $$(grep -v '^#' third-party.lock | sed -n 's|^[0-9a-f]*  $(2)||p'); do \
	    f=references/$(1)/$$p; \
	    test -f $$f && continue; \
	    mkdir -p $$(dirname $$f) && echo "curl $$p" \
	        && curl -s -f -L -A "Mozilla/5.0" -o $$f $(2)$$p || exit 1; \
	done
endef
.PHONY: references
references: ## Get the files of third-party.lock from the network, and check them
	@mkdir -p references
	@grep -v '^#' third-party.lock | sed -n 's|^[0-9a-f]*  https://bitsavers.org/||p' \
	    > references/.bitsavers-files
	rsync -a --files-from=references/.bitsavers-files rsync://bitsavers.org/bitsavers/ \
	    references/bitsavers/
	$(call curl-site,trailing-edge,$(TRAILING_EDGE))
	$(call curl-site,tuhs,$(TUHS))
	$(call curl-site,github,$(GITHUB))
	@grep -v '^#' third-party.lock \
	    | sed -e 's|https://bitsavers.org/|references/bitsavers/|' \
	          -e 's|$(TRAILING_EDGE)|references/trailing-edge/|' \
	          -e 's|$(TUHS)|references/tuhs/|' \
	          -e 's|$(GITHUB)|references/github/|' \
	    | sha256sum --quiet -c -
	@echo "references: all files match third-party.lock"
