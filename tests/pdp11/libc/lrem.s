/ long lrem(long a, long b): `a % b` of cc. It works as ldiv.s.

	.globl	lrem
one	= 40200
.text
lrem:
	mov	10(sp),r1
	sxt	r0
	cmp	r0,6(sp)
	bne	1f
	mov	2(sp),r0
	mov	4(sp),r1
	div	10(sp),r0
	bvs	1f
	tst	r1
	sxt	r0
	rts	pc
1:	setl
	movif	2(sp),fr0
	movf	fr0,fr2
	movif	6(sp),fr3
	cfcc
	beq	2f
	divf	fr3,fr0
	modf	$one,fr0	/ fr1 is the integer part
	mulf	fr3,fr1
	subf	fr1,fr2
2:	movfi	fr2,-(sp)
	seti
	mov	(sp)+,r0
	mov	(sp)+,r1
	rts	pc
