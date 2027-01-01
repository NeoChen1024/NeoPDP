/*
 * inodes FILES OPENS ROUNDS SEED: opens files at random and compares the contents of each one with its name.
 *
 * The name cache of the kernel knows an inode in memory by a number of 16 bits, `nextinodeid`. Each round sets this counter
 * a little below its end, and the opens of the round must take it past the end exactly once. So no number comes twice
 * before the kernel clears its cache, and a wrong file is an error of the kernel. FILES must be more than the inodes that
 * the kernel keeps in memory.
 */
#include <nlist.h>
#include <stdio.h>

struct nlist nl[] = { { "_nextinodeid" }, { "" } };
int	kmem;

fatal(what)
	char	*what;
{
	perror(what);
	exit(1);
}

unsigned short
counter()
{
	unsigned short v;

	lseek(kmem, (long)nl[0].n_value, 0);
	if (read(kmem, &v, sizeof(v)) != sizeof(v))
		fatal("read /dev/kmem");
	return (v);
}

main(argc, argv)
	char	**argv;
{
	int	files = atoi(argv[1]), opens = atoi(argv[2]), rounds = atoi(argv[3]), seed = atoi(argv[4]);
	int	i, f, round, wrong, bad = 0, passed = 0;
	unsigned short start, end;
	char	name[8], text[8];

	nlist("/unix", nl);
	if (nl[0].n_value == 0 || (kmem = open("/dev/kmem", 2)) < 0)
		fatal("nextinodeid");
	for (i = 0; i < files; i++) {
		sprintf(name, "f%05d", i);
		if ((f = creat(name, 0644)) < 0 || write(f, name, 6) != 6)
			fatal(name);
		close(f);
	}
	for (round = 0; round < rounds; round++) {
		srandom(seed + round);
		start = 65535 - 20 - round % 50;
		lseek(kmem, (long)nl[0].n_value, 0);
		if (write(kmem, &start, sizeof(start)) != sizeof(start))
			fatal("write /dev/kmem");
		for (i = wrong = 0; i < opens; i++) {
			sprintf(name, "f%05d", (int)(random() % files));
			if ((f = open(name, 0)) < 0 || read(f, text, 6) != 6)
				fatal(name);
			close(f);
			if (strncmp(name, text, 6) && wrong++ == 0 && bad++ < 3)
				printf("round %d, open %d: %s has %.6s\n", round, i, name, text);
		}
		end = counter();
		if (end != 0 && end < start)
			passed++;
	}
	printf("%d of %d rounds passed the end, %d with a wrong file\n", passed, rounds, bad);
	exit(0);
}
