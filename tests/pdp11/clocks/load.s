# Two loads in each round: one load in each clock.
body:	mov	$x,r1
	mov	$32,r0
1:	add	(r1)+,r2
	add	(r1)+,r3
	sob	r0,1b
	.data
x:	.space	128
