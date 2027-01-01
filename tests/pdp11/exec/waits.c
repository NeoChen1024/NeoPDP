/* A traced process that waits in a system call, and one that gets a signal while it is stopped. */
#include <signal.h>
#include <stdio.h>

int ends[2];

hand(s)
{
	printf("the function for signal %d\n", s);
	fflush(stdout);
	signal(s, hand);
}

stops(pid)
{
	int status;

	wait(&status);
	if ((status & 0377) == 0177)
		printf("stopped by %d\n", status >> 8 & 0377);
	else
		printf("end %o\n", status);
	fflush(stdout);
	return (status & 0377) == 0177;
}

main()
{
	int pid;
	char c;

	/* what it waits for comes while it is stopped */
	pipe(ends);
	fflush(stdout);
	pid = fork();
	if (pid == 0) {
		ptrace(0, 0, 0, 0);
		read(ends[0], &c, 1);
		printf("it read %c\n", c);
		exit(3);
	}
	sleep(1);
	kill(pid, SIGINT);
	stops(pid);
	write(ends[1], "x", 1);
	ptrace(7, pid, 1, 0);
	stops(pid);

	/* the signal from the parent comes before one with a smaller number, and does not stop it again */
	fflush(stdout);
	pid = fork();
	if (pid == 0) {
		signal(SIGINT, hand);
		signal(SIGTERM, hand);
		ptrace(0, 0, 0, 0);
		kill(getpid(), SIGALRM);
		printf("it goes on\n");
		exit(4);
	}
	stops(pid);
	kill(pid, SIGINT);
	ptrace(7, pid, 1, SIGTERM);
	while (stops(pid))
		ptrace(7, pid, 1, SIGINT);
	return 0;
}
