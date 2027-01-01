/* A program for a debugger: calls, a system call, a signal and floating point. */
#include <signal.h>

int count;
double half;
char *name;

got(n)
{
	signal(n, got);
	count += 100 * n;
}

add(n)
{
	count += n;
	return n * 2;
}

main(argc, argv)
char **argv;
{
	register int i;

	half = argc / 2.;
	signal(SIGINT, got);
	for (i = 0; i < 3; i++)
		add(i + argc);
	kill(getpid(), SIGINT);
	name = argv[1];
	write(1, name, strlen(name));
	write(1, "\n", 1);
	return count;
}
