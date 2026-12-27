# NeoKB11. The disk images are not in the repository; each target works on a copy.

##@ NeoKB11 (KB11_XXDP=, KB11_RT11=, KB11_UNIX=, KB11_BSD= or local.mk)

.PHONY: diag-pdp11 rt11-boot unix-boot bsd-boot
diag-pdp11: need-KB11_XXDP ## The DEC diagnostics, from XXDP+
	cd emu && KB11_XXDP=$(abspath $(KB11_XXDP)) $(TEST) -p kb11-machine --test diag -- --nocapture

# $(call sessions,IMAGE,DIRECTORY,SCRIPT...)
sessions = $(NICE) sh tests/pdp11/sessions.sh $(BIN)/neokb11 $(abspath $(1)) $(2) $(3)

# RT-11SJ V04.00C. The disk after files.script has the hash of the same work on SIMH,
# without the blocks 38 to 62. These are SWAP.SYS: it keeps the address at which the end
# of a disk transfer interrupted a wait loop, and that depends on the time of the disk.
rt11-boot: need-KB11_RT11 neokb11 ## RT-11: Dungeon, and work with files
	$(call sessions,$(KB11_RT11),$(OUT)/rt11,$(addprefix tests/pdp11/rt11/,dungeon.script files.script))
	cd $(OUT)/rt11 && { head -c 19456 files/system.dsk; tail -c +32257 files/system.dsk; } > files.part && \
	    sha256sum -c $(CURDIR)/tests/pdp11/rt11/files.sha256

# The scripts have the numbers that the same work gives on SIMH.
unix-boot: need-KB11_UNIX neokb11 ## Unix V5: a session, BASIC, and a new kernel
	$(call sessions,$(KB11_UNIX),$(OUT)/unix-v5,$(addprefix tests/pdp11/unix-v5/,session.script basic.script kernel.script))

bsd-boot: need-KB11_BSD neokb11 ## 2.11BSD from an RP06: a compiler, and a new RP07
	$(call sessions,$(KB11_BSD),$(OUT)/211bsd,tests/pdp11/211bsd/session.script)
