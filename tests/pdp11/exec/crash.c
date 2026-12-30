/* each argument ends the program with another signal */
main(argc, argv)
	char **argv;
{
	int *p;

	switch (atoi(argv[1])) {
	case 1:
		p = (int *)0100000;
		*p = 1;
		break;
	case 2:
		p = (int *)1;
		*p = 1;
		break;
	case 3:
		abort();
	}
	exit(0);
}
