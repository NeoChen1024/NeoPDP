# A load of a word after a store of one of its bytes.
body:	mov	$16,r0
1:	movb	r0,x
	add	x,r2
	sob	r0,1b
	.data
x:	.word	0
