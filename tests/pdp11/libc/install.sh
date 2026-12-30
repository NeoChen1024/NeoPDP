#!/bin/sh
# Runs in 2.11BSD, in a directory with the files of this directory and those of libfm: puts them into /usr/src in place of
# those of the system. `make build` in /usr/src then makes the libraries and all programs again. The old files of the
# sources go to directories with the name `orig`, and the old libraries get the same end of the name.
#
# This shell ends at the first error of any command with `set -e`, also at one in an `if`. So the steps have `||`.
here=`pwd`
libc=/usr/src/lib/libc
stdio=$libc/stdio crt=$libc/pdp/crt libm=/usr/src/usr.lib/libom libkern=/usr/src/lib/libkern
for i in $libc $stdio $crt $libm $libkern; do
	if test -d $i/orig; then
		echo "$i/orig is there: nothing done"
		exit 1
	fi
	mkdir $i/orig && cp $i/Makefile $i/orig || exit 1
done

cd $stdio && mv vfprintf.c fgets.c fputc.c putc.c orig || exit 1
cp $here/vfprintf.c $here/fgets.c . || exit 1
sed -e 's/ fputc\.[co]//' -e 's/ putc\.[co]//' orig/Makefile >Makefile

cd $crt && mv aldiv.s alrem.s ldiv.s lrem.s uldiv.s ulrem.s orig || exit 1
for i in aldiv alrem ldiv lrem uldiv ulrem ftoul lassign digits sput fputc putc; do
	cp $here/$i.s . || exit 1
done
sed -e 's/ ultof\.s$/ ultof.s ftoul.s lassign.s digits.s sput.s fputc.s putc.s/' \
	-e 's/ ultof\.o$/ ultof.o ftoul.o lassign.o digits.o sput.o fputc.o putc.o/' orig/Makefile >Makefile

# `ld` reads the table of contents of a library until it finds nothing new. Its time is lower if the members that a function
# needs are behind it. The Makefile puts pfcom.o, vfprintf.o and fpfcom.o together, and here they also go before digits.o.
cd $libc || exit 1
sed -e '/ma vfprintf\.o/p' -e 's/ma vfprintf\.o \(.*\.a\)/mb digits.o \1 pfcom.o vfprintf.o/' orig/Makefile >Makefile

# The kernel cannot use floating point: its library keeps the old divisions, which have code for it.
cd $libkern || exit 1
sed -e 's;/crt/\(u*l[dr][ie][vm]\)\.s;/crt/orig/\1.s;' orig/Makefile >Makefile

cd $libm && mv asin.c atan.c exp.c floor.c hypot.c log.c pow.c sin.c sinh.c sqrt.c tan.c tanh.c orig || exit 1
for i in asin atan exp floor hypot log pio2 pow sin sinh sqrt tan; do
	cp $here/$i.s . || exit 1
done
sed -e 's/ tanh\.o//' -e 's/ sqrt\.o/ sqrt.o pio2.o/' -e '/^SRCS=/,/^$/d' orig/Makefile >Makefile
cat >>Makefile <<'E'

.s.o:
	as -o $*.o $*.s
	ld -x -r $*.o
	mv a.out $*.o
	cp $*.o profiled/$*.o
E

for i in /lib/libc.a /usr/lib/libc_p.a /usr/lib/libom.a /usr/lib/libom_p.a /usr/lib/libkern.a; do
	test -f $i.orig || cp $i $i.orig || exit 1
done
echo "the sources are ready"
