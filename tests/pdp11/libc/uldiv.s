/ unsigned long uldiv(unsigned long a, unsigned long b): `a / b` of cc, and ualdiv(&a, b): `a /= b`.
/
/ If the divisor has 16 bits and the result 15 bits, DIV does it. A divisor from 32768 on is a negative number for DIV: a
/ result of 0 is right then too, and all others are negative. Else it is done in floating point, as in the system. The
/ dividend is the result of a division by 0.

	.globl	uldiv, _uldiv, ualdiv, _ualdiv, l2f, l6f, ftoul, lassign
one	= 40200
.text
uldiv:
_uldiv:
	mov	2(sp),r0
	blt	1f
	mov	4(sp),r1
	tst	6(sp)
	bne	1f
	div	10(sp),r0
	bvs	1f
	bmi	1f
	mov	r0,r1
	clr	r0
	rts	pc
1:	jsr	pc,l2f		/ the dividend to fr0
	jsr	pc,l6f		/ the divisor to fr3
	cfcc
	beq	2f
	divf	fr3,fr0
2:	modf	$one,fr0	/ fr1 is the integer part
	jmp	ftoul

ualdiv:
_ualdiv:
	mov	$uldiv,r0
	jmp	lassign
