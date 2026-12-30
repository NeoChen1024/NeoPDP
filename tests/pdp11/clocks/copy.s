# A copy of words: a load and a store in each clock.
body:	mov	$x,r1
	mov	$y,r2
	mov	$32,r0
1:	mov	(r1)+,(r2)+
	sob	r0,1b
	.data
x:	.space	64
y:	.space	64
