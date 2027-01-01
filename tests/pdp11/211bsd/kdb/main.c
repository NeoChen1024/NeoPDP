#include <signal.h>
extern int first(), second();
int got, sum;
struct node { int n; struct node *next; } last = { 7 }, node = { 5, &last };

hand(s)
{
	got += s;
}

main()
{
	signal(SIGINT, hand);
	sum = first(1);
	kill(getpid(), SIGINT);
	return second(sum + 5, &node);
}
