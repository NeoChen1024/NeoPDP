# A vector: multiplications that need no other result, with a load and a store.
	setd
	ldd	$040100,ac1
body:	mov	$x,r1
	mov	$y,r2
	mov	$8,r0
1:	ldd	(r1)+,ac0
	muld	ac1,ac0
	std	ac0,(r2)+
	sob	r0,1b
	.data
x:	.rept	8
	.word	040200,0,0,0
	.endr
y:	.space	64
