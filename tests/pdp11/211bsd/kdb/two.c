struct node { int n; struct node *next; };

int second(n, p)
struct node *p;
{
	if (n == 12)
		return *(int *)1;
	return n + 1;
}
