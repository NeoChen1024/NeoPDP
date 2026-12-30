/*
 * Prints the results of the divisions of 32 bits: the standard input has the pairs of the operands, in binary.
 */
#include <stdio.h>

main()
{
	long v[2], a;
	unsigned long u, w, x;
	register int n;
	long out[8];

	while (fread(v, sizeof v, 1, stdin) == 1) {
		out[0] = v[0] / v[1];
		out[1] = v[0] % v[1];
		a = v[0];
		a /= v[1];
		out[2] = a;
		a = v[0];
		a %= v[1];
		out[3] = a;
		u = v[0];
		w = v[1];
		out[4] = u / w;
		out[5] = u % w;
		x = u;
		x /= w;
		out[6] = x;
		x = u;
		x %= w;
		out[7] = x;
		fwrite(out, sizeof out, 1, stdout);
	}
	exit(ferror(stdout));
}
