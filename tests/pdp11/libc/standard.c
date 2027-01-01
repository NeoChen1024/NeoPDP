/*
 * strtod, atof, memmove and bsearch for libc.py, and atexit. Without an argument, it reads commands:
 *	d LENGTH TEXT		the end of the number, errno, strtod, atof, and errno of strtod(text, 0)
 *	m FROM TO LENGTH	memmove in a buffer of 256 bytes, and its result
 *	b SIZE COUNT KEY	the object that bsearch finds in COUNT objects of SIZE bytes: 0, 2, 4 ...
 * With an argument, it is the test of atexit.
 */
#include <stddef.h>
#include <stdbool.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>
#include <errno.h>

struct two { char c; double d; int i[3]; };
int place = offsetof(struct two, i[1]);
ptrdiff_t distance;
bool yes = true;

char buffer[600];
char text[600];
int order;

word()
{
	int w;

	if (fread((char *)&w, sizeof w, 1, stdin) != 1)
		exit(0);
	return (w);
}

compare(a, b)
	char *a, *b;
{
	return ((*a & 0377) - (*b & 0377));
}

first() { printf("first %d\n", order++); }
second() { printf("second %d\n", order++); }
again() { printf("again %d\n", order++); atexit(second); exit(9); }

main(argc, argv)
	char **argv;
{
	int c, n, from, to, r[3], i;
	double d[2];
	char *end;

	if (argc > 1) {
		c = atexit(first) || atexit(second);
		if (argv[1][0] == 'f')
			for (n = 2; atexit(second) == 0; n++)
				;
		if (argv[1][0] == 'a')
			c |= atexit(again);
		printf("%d %d %d %d %d", c, n, place, sizeof(bool), yes == true && false == 0);
		if (argv[1][0] == 'r')
			return (4);
		exit(3);
	}
	while ((c = getchar()) != EOF) {
		switch (c) {
		case 'd':
			n = word();
			fread(text, 1, n, stdin);
			text[n] = 0;
			errno = 0;
			d[0] = strtod(text, &end);
			r[0] = distance = end - text;
			r[1] = errno;
			d[1] = atof(text);
			errno = 0;
			r[2] = strtod(text, (char **)0) != d[0] || errno != r[1];
			fwrite((char *)r, sizeof r, 1, stdout);
			fwrite((char *)d, sizeof d, 1, stdout);
			break;
		case 'm':
			from = word();
			to = word();
			n = word();
			for (i = 0; i < 256; i++)
				buffer[i] = i;
			r[0] = (char *)memmove(buffer + to, buffer + from, n) - buffer;
			fwrite((char *)r, sizeof r[0], 1, stdout);
			fwrite(buffer, 256, 1, stdout);
			break;
		case 'b':
			n = word();
			to = word();
			text[0] = word();
			for (i = 0; i < to; i++)
				buffer[i * n] = 2 * i;
			end = (char *)bsearch(text, buffer, to, n, compare);
			r[0] = end ? end - buffer : -1;
			fwrite((char *)r, sizeof r[0], 1, stdout);
			break;
		}
	}
	return (0);
}
