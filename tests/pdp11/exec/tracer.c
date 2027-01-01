/*
 * The calls of ptrace, without the limits of adb: it does not go on after a signal. Usage: tracer HOW PROGRAM [ARGUMENT...]
 * HOW: p: the program gets its signals, i: it does not, s: each instruction alone, k: it ends at the first signal, e: errors.
 */
#include <stdio.h>
#include <errno.h>
#include <signal.h>

extern int errno;

say(what, result)
char *what;
{
	printf("%s: %d", what, result);
	if (result == -1)
		printf(", error %d", errno);
	printf("\n");
	errno = 0;
}

main(argc, argv)
char **argv;
{
	int pid, how = argv[1][0], status, signal, first = 1;
	long steps = 0;

	setlinebuf(stdout);
	if (how == 'e') {
		say("no child", ptrace(7, getpid(), 1, 0));
		say("no process", ptrace(1, 30001, 0, 0));
	}
	pid = fork();
	if (pid == 0) {
		ptrace(0, 0, 0, 0);
		execv(argv[2], argv + 2);
		exit(1);
	}
	while (wait(&status) == pid && (status & 0377) == 0177) {
		signal = status >> 8 & 0377;
		if (signal != SIGTRAP || how != 's' || first)
			printf("signal %d\n", signal);
		if (first) {
			first = 0;
			signal = 0;
		}
		if (how == 'e') {
			say("read the code", ptrace(1, pid, 0, 0));
			say("read past the code", ptrace(1, pid, 0140000, 0));
			say("read past the data", ptrace(2, pid, 0140000, 0));
			say("write past the data", ptrace(5, pid, 0140000, 1));
			say("read past the user structure", ptrace(3, pid, 3968, 0));
			say("write the signals", ptrace(6, pid, 348, 1));
			say("write the overlay", ptrace(6, pid, 308, 1));
			say("signal 100", ptrace(7, pid, 1, 100));
			say("request 12", ptrace(12, pid, 1, 0));
			say("write R2", ptrace(6, pid, 3940, 12));
			say("read R2", ptrace(3, pid, 3940, 0));
			how = 'p';
		}
		if (how == 'k' && signal)
			say("kill", ptrace(8, pid, 1, 0));
		else
			ptrace(how == 's' ? 9 : 7, pid, 1, how == 'i' || signal == SIGTRAP ? 0 : signal);
		steps++;
	}
	printf("end %o", status);
	if (how == 's')
		printf(" after %ld steps", steps);
	printf("\n");
	return 0;
}
