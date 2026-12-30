#include <stdio.h>
#define SQUARE(x) ((x) * (x))

struct node {
	int value;
	struct node *next;
};
char *malloc();
double sqrt();

long
sum(p)
	register struct node *p;
{
	register long s;

	for (s = 0; p; p = p->next)
		s += SQUARE((long)p->value);
	return (s);
}

main(argc, argv)
	char **argv;
{
	register struct node *p, *list = 0;
	register int i;
	int n = atoi(argv[1]);
	float f = n;

	for (i = 0; i < n; i++) {
		p = (struct node *)malloc(sizeof *p);
		p->value = i * 100;
		p->next = list;
		list = p;
	}
	printf("%ld %d %.3f\n", sum(list), n % 7, f / 3);
	exit(0);
}
