# A load of a word after a store of the word and one of a byte, with other loads after it.
body:	mov	$16,r0
1:	mov	r0,x
	movb	r0,x
	add	x,r2
	add	y,r3
	add	y,r4
	add	y,r5
	sob	r0,1b
	.data
x:	.word	0
	.space	62
y:	.word	0
