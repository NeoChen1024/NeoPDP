# units.sh NAME SEDFILE ARGUMENTS: the units of one half of the kernel as objects, for kernel_lto.py. kld -lto does the same, but
# it has no place for the sed script that turns the calls of splN() into instructions. NAME.l has the overlay and the name of each object.
K=/usr/local/lib/kb11cc n=$1 fix=$2; shift; shift
$K/klto $n. "$@" || { echo "klto: status $?"; exit 1; }
size=; case " $* " in *" -Z "*) size=-size;; esac
i=0
for o in `od -b $n.p | sed 's/^[0-9]*//'`; do
	for w in "" -mem -whole; do
		$K/k2 $w $size <$n.$i >$n.a; r=$?
		if test $r = 0; then $K/k4 -lto $size <$n.a >$n.b; r=$?; fi
		if test $r != 3; then break; fi
	done
	if test $r != 0; then echo "unit $i: status $r"; exit 1; fi
	$K/k3 <$n.b | sed -f $fix >$n.s && $K/kas -u -V -o $n$i.o $n.s || exit 1
	echo "$o $n$i.o" >>$n.l
	i=`expr $i + 1`
done
