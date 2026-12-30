/ long aldiv(long *a, long b): `*a /= b` of cc.

	.globl	aldiv, ldiv, lassign
.text
aldiv:
	mov	$ldiv,r0
	jmp	lassign
