# `make CC=...` in the directory of a kernel gives its compiler to the other Makefiles too.
s/make -f Make.$@ /&CC="${CC}" /
