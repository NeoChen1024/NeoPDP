/ unsigned long ulrem(unsigned long a, unsigned long b): `a % b` of cc, and ualrem(&a, b): `a %= b`. It works as uldiv.s.

	.globl	ulrem, _ulrem, ualrem, _ualrem, l2f, l6f, ftoul, lassign
one	= 40200
.text
ulrem:
_ulrem:
	mov	2(sp),r0
	blt	1f
	mov	4(sp),r1
	tst	6(sp)
	bne	1f
	div	10(sp),r0
	bvs	1f
	bmi	1f
	clr	r0
	rts	pc
1:	jsr	pc,l2f		/ the dividend to fr0
	movf	fr0,fr2
	jsr	pc,l6f		/ the divisor to fr3
	cfcc
	beq	2f
	divf	fr3,fr0
2:	modf	$one,fr0	/ fr1 is the integer part
	mulf	fr3,fr1
	subf	fr2,fr1
	negf	fr1
	jmp	ftoul

ualrem:
_ualrem:
	mov	$ulrem,r0
	jmp	lassign
