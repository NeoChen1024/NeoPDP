/* the code and the data have one space: without -i */
int value = 5, more[40] = { 1, 2, 3 };

main()
{
	more[4] = value * 2;
	return *(int *)1;
}
