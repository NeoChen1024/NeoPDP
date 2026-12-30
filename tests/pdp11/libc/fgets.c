/*
 * fgets for 2.11BSD (docs/pdp11/libc.md). It looks for the end of the line in the buffer.
 */
#include <stdio.h>

#include "local.h"

char *
fgets(char *s, int n, FILE *f)
{
	register char *to, *from;
	register int count;
	int part;

	to = s;
	while (--n > 0) {
		if (f->_r <= 0 && __srefill(f)) {
			if (to == s)
				return (NULL);
			break;
		}
		if ((count = f->_r) > n)
			count = n;
		part = count;
		from = (char *)f->_p;
		do
			if ((*to++ = *from++) == '\n') {
				n = count = 1;
			}
		while (--count);
		f->_r -= from - (char *)f->_p;
		f->_p = (unsigned char *)from;
		n -= part - 1;
	}
	*to = 0;
	return (s);
}
