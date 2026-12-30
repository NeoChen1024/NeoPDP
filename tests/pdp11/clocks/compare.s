# A comparison of floating point, and a branch on its flags.
	setd
	ldd	$040200,ac0
body:	mov	$x,r1
	mov	$8,r0
1:	cmpd	(r1)+,ac0
	cfcc
	bgt	2f
	inc	r2
2:	sob	r0,1b
	.data
x:	.rept	4
	.word	040400,0,0,0
	.word	040000,0,0,0
	.endr
