#!/bin/sh
# Runs in 2.11BSD with kb11cc in /usr/local (native.py): it becomes the compiler of the system, with its preprocessor,
# its assembler and its linker. The old programs get the end `.orig`. The compiler of 2.11BSD is then `/bin/cc.orig`.
lib=/usr/local/lib/kb11cc
if test -f /bin/cc.orig; then
	echo "/bin/cc.orig is there: nothing done"
	exit 1
fi
for i in /bin/cc:/usr/local/bin/kb11cc /lib/cpp:$lib/kcpp /bin/as:$lib/kas /bin/ld:$lib/kld; do
	old=`expr $i : '\(.*\):'` new=`expr $i : '.*:\(.*\)'`
	mv $old $old.orig && cp $new $old && chmod 755 $old || exit 1
done

# The Makefiles of /usr/src would install the old programs again. ccom and c2 stay as they are, for cc.orig.
cd /usr/src || exit 1
for i in Makefile bin/Makefile; do
	test -f $i.dist || cp $i $i.dist || exit 1
done
sed -e '/make ccom cpp c2/d' -e '/cd lib\/ccom/d' -e '/cd lib\/cpp/d' -e '/cd lib\/c2/d' Makefile.dist >Makefile
sed -e 's/^STD=	cat cc /STD=	cat /' -e '/^SUBDIR=/s/ as / /' -e '/^SUBDIR=/s/ ld / /' bin/Makefile.dist >bin/Makefile
for i in Makefile bin/Makefile; do
	if cmp -s $i $i.dist; then
		echo "$i has no line for the compiler"
		exit 1
	fi
done
echo "the compiler is ready"
