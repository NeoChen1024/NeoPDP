/ long alrem(long *a, long b): `*a %= b` of cc.

	.globl	alrem, lrem, lassign
.text
alrem:
	mov	$lrem,r0
	jmp	lassign
