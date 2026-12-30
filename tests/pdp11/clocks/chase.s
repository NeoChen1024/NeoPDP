# Each load needs the word of the one before it: the clocks from a load to its use.
body:	mov	$x,r1
	mov	$32,r0
1:	mov	(r1),r1
	sob	r0,1b
	.data
x:	.word	x
