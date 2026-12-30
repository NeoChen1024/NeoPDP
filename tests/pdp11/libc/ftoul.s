/ The end of uldiv.s and ulrem.s: the integer fr1 is the result, an unsigned long.

	.globl	ftoul
twogig	= 50000			/ 2147483648
.text
ftoul:
	subf	$twogig,fr1	/ so that it is a long
	movfi	fr1,-(sp)
	seti
	mov	(sp)+,r0
	mov	(sp)+,r1
	add	$100000,r0
	rts	pc
