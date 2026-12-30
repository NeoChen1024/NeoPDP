/ long ldiv(long a, long b): `a / b` of cc.
/
/ If the divisor and the result have 16 bits, DIV does it. Else it is done in floating point, where a long is exact. The
/ dividend is the result of a division by 0.

	.globl	ldiv
.text
ldiv:
	mov	10(sp),r1
	sxt	r0
	cmp	r0,6(sp)
	bne	1f
	mov	2(sp),r0
	mov	4(sp),r1
	div	10(sp),r0
	bvs	1f
	mov	r0,r1
	sxt	r0
	rts	pc
1:	setl
	movif	2(sp),fr0
	movif	6(sp),fr1
	cfcc
	beq	2f
	divf	fr1,fr0
2:	movfi	fr0,-(sp)
	seti
	mov	(sp)+,r0
	mov	(sp)+,r1
	rts	pc
