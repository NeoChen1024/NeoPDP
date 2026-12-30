/*
 * Prints the cases of libc.py: a line for each result. The standard input has for each case the kind of the argument, the
 * two values before it for `*`, the argument, and the format, with a tab between them.
 */
#include <stdio.h>

char line[400], out[900];
double atof();
long atol();

char *
next(p)
	register char *p;
{
	while (*p && *p != '\t')
		p++;
	if (*p)
		*p++ = 0;
	return (p);
}

main()
{
	char *kind, *a, *b, *value, *format;
	register int n;
	int count, seen;

	while (fgets(line, sizeof line, stdin)) {
		kind = line;
		a = next(kind);
		b = next(a);
		value = next(b);
		format = next(value);
		format[strlen(format) - 1] = 0;
		seen = -1;
		switch (*kind) {
		case 'i':
#define	CALL(x) \
	(*a ? *b ? sprintf(out, format, atoi(a), atoi(b), x) : sprintf(out, format, atoi(a), x) : sprintf(out, format, x))
			n = CALL((int)atol(value));
			break;
		case 'l':
			n = CALL(atol(value));
			break;
		case 's':
			n = CALL(value);
			break;
		case 'f':
			n = CALL(atof(value));
			break;
		case 'n':
			n = sprintf(out, format, &seen);
			break;
		}
		printf("%d %d %s|\n", n, seen, out);
	}
	/* the text goes over the end of a buffer, and to files without one or with lines */
	for (n = 0; n < 700; n++)
		if (fprintf(stdout, "%*s%05d%c", n % 23, "x", n, n % 7 ? ' ' : '\n') < 0)
			exit(1);
	for (count = 0; count < 3; count++) {
		fflush(stdout);
		setvbuf(stdout, 0, count == 0 ? _IONBF : count == 1 ? _IOLBF : _IOFBF, count == 2 ? 7 : 64);
		for (n = 0; n < 60; n++)
			printf("%-9.4sline %d of %-3ld\n%s", "textual", n, (long)n * 40000, n % 5 ? "" : "more\nlines ");
	}
	n = snprintf(out, 10, "%s-%d-%08ld", "abc", 1234, 5678L);
	printf("%d %s\n", n, out);
	exit(0);
}
