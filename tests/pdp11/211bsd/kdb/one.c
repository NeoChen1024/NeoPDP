int first(n)
{
	int k;

	for (k = 0; k < 3; k++)
		n += second(k, 0);
	return n;
}
