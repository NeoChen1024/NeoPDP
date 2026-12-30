# A polynomial: each multiplication and addition needs the result before it.
	setd
	ldd	$040100,ac1
body:	mov	$x,r1
	mov	$8,r0
	clrd	ac0
1:	muld	ac1,ac0
	addd	(r1)+,ac0
	sob	r0,1b
	std	ac0,y
	.data
x:	.rept	8
	.word	040200,0,0,0
	.endr
y:	.space	8
