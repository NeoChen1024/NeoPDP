# in_cksum.s takes the place of in_cksum.c. The Makefile compiles in_cksum.c and then changes its output with `ed`, and both
# need the registers that `cc` gives to the variables. So another compiler cannot have the right result.
/^CFILES=/s# ${M}/in_cksum.c##
/^COBJS=/s/ in_cksum.o//
/^SFILES=/s#=	#=	${M}/in_cksum.s #
/^SOBJS=/s/=	/=	in_cksum.o /
/^in_cksum.o:/,/^$/d
