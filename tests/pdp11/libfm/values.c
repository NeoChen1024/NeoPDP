/*
 * values FUNCTION <arguments >results: doubles as they are in the memory. A function of two arguments takes pairs.
 * After each result comes errno.
 */
#include <stdio.h>
#include <errno.h>

extern double sqrt(), floor(), ceil(), exp(), log(), log10(), sin(), cos(), tan(), atan(), atan2(),
	asin(), acos(), sinh(), cosh(), tanh(), pow(), hypot();
extern int errno;

struct f {
	char *name;
	double (*f)();
	int n;
} fs[] = {
	{"sqrt", sqrt, 1}, {"floor", floor, 1}, {"ceil", ceil, 1}, {"exp", exp, 1}, {"log", log, 1},
	{"log10", log10, 1}, {"sin", sin, 1}, {"cos", cos, 1}, {"tan", tan, 1}, {"atan", atan, 1}, {"atan2", atan2, 2},
	{"asin", asin, 1}, {"acos", acos, 1}, {"sinh", sinh, 1}, {"cosh", cosh, 1}, {"tanh", tanh, 1},
	{"pow", pow, 2}, {"hypot", hypot, 2},
	{0, 0, 0}
};

main(argc, argv)
	char **argv;
{
	/* a function must keep the registers of these */
	register struct f *p;
	register int n, count;
	double x[2], y;
	int calls, e;

	for (p = fs; p->name; p++)
		if (argc > 1 && strcmp(p->name, argv[1]) == 0)
			break;
	if (p->name == 0)
		exit(1);
	n = p->n;
	calls = count = 0;
	while (fread((char *)x, sizeof(double), n, stdin) == n) {
		errno = 0;
		y = n == 1 ? (*p->f)(x[0]) : (*p->f)(x[0], x[1]);
		e = errno;		/* stdio changes it */
		fwrite((char *)&y, sizeof y, 1, stdout);
		fwrite((char *)&e, sizeof e, 1, stdout);
		count++;
		if (++calls != count || n != p->n) {
			fprintf(stderr, "%s: a register changed\n", p->name);
			exit(1);
		}
	}
	exit(0);
}
