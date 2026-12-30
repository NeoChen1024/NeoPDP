#include <stdio.h>

/* 2.11BSD gives a program its data in blocks of 64 bytes, and `malloc` gets them in parts */
char *malloc(), *sbrk();
int table[1000] = {1, 2, 3};

main()
{
	register char *p;
	register int i, n;
	long sum = 0;
	char *list[200];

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
	printf("%d\n", n > 10 && n < 60);
	exit(0);
}
