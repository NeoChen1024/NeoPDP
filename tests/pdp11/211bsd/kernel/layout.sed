# For the Makefile that `config` makes. The base has at most 56 KiB and an overlay 8 KiB. With the devices of this machine, the
# base and the overlay 3 are too large, and with kb11cc also the overlays 1 and 5.
s/ sys_process.o//
s/ vfs_vnops.o//
s/ quota_sys.o//
s/ vm_sched.o//
s/rk.o rl.o rx.o si.o //
s/tm.o ts.o //
/^OV7=/s/=/= vfs_vnops.o/
/^OV8=/s/=/= sys_process.o/
/^OV9=/s/=/= rk.o rl.o rx.o si.o tm.o ts.o quota_sys.o vm_sched.o /
