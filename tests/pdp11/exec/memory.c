#include <stdio.h>

/* 2.11BSD gives a program its data in blocks of 64 bytes, and `malloc` gets them in parts */
char *malloc(), *sbrk();
int table[1000] = {1, 2, 3};

/* The stack is then a little shorter than a page of 8 KB. */
large(k)
{
	char b[6900];

	b[0] = k;
	b[6899] = k;
	return b[0] + b[6899];
}

main()
{
	register char *p;
	register int i, n;
	long sum = 0;
	char *list[200];

	/* the child makes the stack longer, and the parent uses this part */
	if (vfork() == 0) {
		large(1);
		_exit(0);
	}
	wait((int *)0);
	printf("%d\n", large(2));
	for (n = 0; n < 200 && (p = malloc(100 + n)); n++) {
		for (i = 0; i < 100 + n; i++)
			p[i] = n;
		list[n] = p;
	}
	for (i = 0; i < n; i++)
		sum += list[i][i] + list[i][99];
	printf("%d %ld %d\n", n, sum, table[2]);
	for (n = 0; sbrk(1024) != (char *)-1; n++)
		;
	printf("%d %d\n", n > 0 && n < 60, (unsigned)sbrk(0) >> 13);
	exit(0);
}
