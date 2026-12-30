#include <stdio.h>
#include <sys/types.h>
#include <sys/times.h>

/* The time of a program goes on while it works, and its parent gets it. */
main()
{
	struct tms t;
	register int i;
	int status;

	do {
		for (i = 0; i < 30000; i++)
			;
		times(&t);
	} while (t.tms_utime < 6);
	printf("%d %d\n", t.tms_utime < 60, (int)t.tms_cutime);
	fflush(stdout);
	if (fork() == 0) {
		do
			times(&t);
		while (t.tms_utime < 6);
		exit(0);
	}
	wait(&status);
	times(&t);
	printf("%d\n", t.tms_cutime >= 6);
	exit(0);
}
