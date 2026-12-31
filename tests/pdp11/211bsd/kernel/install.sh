#!/bin/sh
# Runs in 2.11BSD, in a directory with the files of this directory: changes the sources of the kernel in /usr/src/sys. Each
# file NAME.sed gives the reason for its change. The old sources get the end `.dist`.
here=`pwd`
cd /usr/src/sys || exit 1
for i in xp:pdpuba/xp.c namei:sys/ufs_namei.c copy:pdp/mch_click.s cksum:conf/Make.pdpnet cc:conf/Make.nsunix; do
	patch=`expr $i : '\(.*\):'` file=`expr $i : '.*:\(.*\)'`
	if test -f $file.dist; then
		echo "$file.dist is there: nothing done"
		exit 1
	fi
	mv $file $file.dist && sed -f $here/$patch.sed $file.dist >$file || exit 1
	echo "$file:"
	if diff $file.dist $file; then
		echo "$patch.sed does not find its lines"
		exit 1
	fi
done
mv pdp/in_cksum.c pdp/in_cksum.c.dist && cp $here/in_cksum.s pdp || exit 1
cp $here/layout.sed conf || exit 1
echo "the sources are ready"
