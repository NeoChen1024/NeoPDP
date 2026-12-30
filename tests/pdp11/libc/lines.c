/*
 * Reads the standard input with fgets and buffers of different sizes, and writes each part with fputc, and its length.
 */
#include <stdio.h>

int sizes[] = {80, 2, 11, 500};

main()
{
	static char line[500];
	register char *p;
	register int k;

	for (k = 0; fgets(line, sizes[k % 4], stdin) == line; k++) {
		for (p = line; *p; p++)
			if (fputc(*p, stdout) == EOF)
				exit(2);
		printf("|%d\n", p - line);
	}
	exit(!feof(stdin));
}
