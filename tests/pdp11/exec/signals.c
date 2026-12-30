#include <stdio.h>
#include <signal.h>
#include <setjmp.h>
#include <errno.h>

jmp_buf b;
int count, errno;

catch(n)
{
	printf("signal %d\n", n);
	fflush(stdout);
	if (n == SIGSEGV)
		longjmp(b, 1);
	count++;
}

main()
{
	int p[2], n, status;
	char c;
	register int keep = 12345;

	signal(SIGALRM, catch);
	signal(SIGSEGV, catch);
	signal(SIGINT, SIG_IGN);
	signal(SIGUSR1, catch);
	kill(getpid(), SIGINT);
	kill(getpid(), SIGUSR1);
	alarm(1);
	pause();
	printf("pause: errno %d, count %d, %d\n", errno, count, keep);
	/* the time of `sleep` is not that of `alarm` */
	sleep(1);
	printf("sleep: count %d\n", count);
	alarm(1);
	n = sleep(10);
	printf("sleep ends early: %d, count %d\n", n > 5, count);
	if (setjmp(b) == 0)
		*(int *)0100000 = 1;
	printf("after the wrong access: %d\n", keep);
	pipe(p);
	if (fork() == 0) {
		signal(SIGUSR1, SIG_DFL);
		close(p[1]);
		read(p[0], &c, 1);
		kill(getpid(), SIGUSR1);
		exit(1);
	}
	close(p[0]);
	write(p[1], "x", 1);
	n = wait(&status);
	printf("the child: %d %o\n", n > 0, status);
	signal(SIGPIPE, SIG_IGN);
	n = write(p[1], "x", 1);
	printf("no reader: %d, errno %d\n", n, errno);
	exit(0);
}
