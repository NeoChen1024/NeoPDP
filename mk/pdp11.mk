# NeoKB11. The disk images are not in the repository; each target works on a copy.

##@ NeoKB11 (KB11_XXDP=, KB11_RT11=, KB11_UNIX=, KB11_BSD= or local.mk)

.PHONY: diag-pdp11 rt11-boot unix-boot bsd-boot bsd-net bsd-net-slip bsd-net-deuna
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

bsd-boot: need-KB11_BSD neokb11 ## 2.11BSD from an RP06: a compiler, a new RP07, and tapes
	$(call sessions,$(KB11_BSD),$(OUT)/211bsd,$(addprefix tests/pdp11/211bsd/,session.script tape.script))
	$(call tape,$(OUT)/211bsd,211bsd)

bsd-net: bsd-net-slip bsd-net-deuna ## TCP/IP between 2.11BSD and programs of this computer: SLIP and DEUNA

# $(call bsd-net,INTERFACE,IMAGE)
bsd-net = $(NICE) $(PYTHON) tests/pdp11/211bsd/net.py $(BIN)/neokb11 $(abspath $(2)) $(OUT)/211bsd-net-$(1) $(1)
bsd-net-slip: need-KB11_BSD neokb11
	$(call bsd-net,slip,$(KB11_BSD))
bsd-net-deuna: need-KB11_BSD neokb11 $(OUT)/211bsd-kernel/system.dsk
	$(call bsd-net,deuna,$(OUT)/211bsd-kernel/system.dsk)

# The image with a kernel that has the driver of the DEUNA: some minutes, one time.
$(OUT)/211bsd-kernel/system.dsk: tests/pdp11/211bsd/deuna.script $(KB11_BSD) | neokb11
	rm -rf $(@D) && mkdir -p $(@D)
	cp $(KB11_BSD) $(@D)/new.dsk && chmod u+w $(@D)/new.dsk
	cd $(@D) && $(NICE) $(BIN)/neokb11 --no-control --script $(CURDIR)/$< </dev/null >out 2>&1
	rm $(@D)/empty.dsk && mv $(@D)/new.dsk $@
