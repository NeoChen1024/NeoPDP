/* A signal without an effect does not end pause(), also if the process has a tracer. */
#include <signal.h>

int alarms;

hand()
{
	alarms++;
}

main()
{
	signal(SIGALRM, hand);
	alarm(2);
	if (fork() == 0)
		_exit(0);
	pause();
	printf("after %d alarm\n", alarms);
	exit(5);
}
