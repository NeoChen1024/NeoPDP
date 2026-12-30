# libfm.a in 2.11BSD: `make`, and `make install` for /usr/local/lib. Then `cc x.c -lfm -lm` takes these functions first.
OBJS=	sqrt.o floor.o exp.o log.o sin.o tan.o pio2.o atan.o \
	asin.o sinh.o pow.o hypot.o
LIB=	/usr/local/lib

libfm.a: ${OBJS}
	rm -f libfm.a
	ar cr libfm.a ${OBJS}
	ranlib libfm.a

.s.o:
	as -o $*.o $*.s
	ld -x -r $*.o
	mv a.out $*.o

install: libfm.a
	install -c -m 644 libfm.a ${LIB}
	ranlib ${LIB}/libfm.a

clean:
	rm -f *.o libfm.a
