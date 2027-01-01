/*
 * Does the allocations of the standard input, and looks at the contents of each
 * block.  A record has three words: what to do, the number of the block and
 * the size.  The output has two words for each one: the result and the break.
 */
#define	BLOCKS	64
#define	GOOD	1	/* the program has the memory */
#define	NONE	0	/* there is no memory */
#define	DAMAGED	2	/* a block has lost its contents */

char	*malloc(), *realloc(), *sbrk();
char	*block[BLOCKS];
unsigned size[BLOCKS];
int	mark[BLOCKS];
int	in[3 * 128], out[2 * 128];

fill(n)
	register int n;
{
	register char *p = block[n];
	register unsigned k;

	mark[n] += 7;
	for (k = 0; k < size[n]; k++)
		*p++ = mark[n] + n * 31 + k;
}

same(n, p, bytes)
	register char *p;
	register unsigned bytes;
{
	register char c = mark[n] + n * 31;

	for (; bytes; bytes--)
		if (*p++ != c++)
			return(0);
	return(1);
}

work(what, n, bytes)
	register int n;
	unsigned bytes;
{
	register char *p;
	unsigned old = size[n];

	if (block[n] && !same(n, block[n], old))
		return(DAMAGED);
	if (block[n] == 0) {
		/* An earlier request for it had no memory. */
		old = 0;
		if (what == 'f')
			return(GOOD);
		if (what != 'z')
			what = 'm';
	}
	switch (what) {
	case 'z':	/* NULL is a block of no bytes */
		free((char *)0);
		p = realloc((char *)0, bytes);
		break;
	case 'm':
		p = malloc(bytes);
		break;
	case 'f':
		free(block[n]);
		block[n] = 0;
		return(GOOD);
	case 'r':
		p = realloc(block[n], bytes);
		if (p == 0)
			return(same(n, block[n], old) ? NONE : DAMAGED);
		break;
	case 'p':	/* as 'o', and the search starts at another block */
	case 'o':	/* the old way: free() comes first */
		free(block[n]);
		if (what == 'p' && block[n ^ 1]) {
			free(block[n ^ 1]);
			block[n ^ 1] = 0;
		}
		p = realloc(block[n], bytes);
		break;
	}
	block[n] = p;
	if (p == 0)
		return(NONE);
	if ((int)p & 1 || !same(n, p, old < bytes ? old : bytes))
		return(DAMAGED);
	size[n] = bytes;
	fill(n);
	return(GOOD);
}

main()
{
	register int k, n;

	do {
		/* A read() of a pipe can end inside of a record. */
		for (n = 0; n < sizeof in; n += k)
			if ((k = read(0, (char *)in + n, sizeof in - n)) <= 0)
				break;
		for (k = 0; k < n / 6; k++) {
			out[2 * k] = work(in[3 * k], in[3 * k + 1], in[3 * k + 2]);
			out[2 * k + 1] = (int)sbrk(0);
		}
		write(1, out, 4 * k);
	} while (n == sizeof in);
	exit(0);
}
