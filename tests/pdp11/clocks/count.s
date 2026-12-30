# A variable in the memory: each load takes the word of a store that waits.
body:	mov	$32,r0
1:	inc	x
	add	$3,y
	sob	r0,1b
	.data
x:	.word	0
y:	.word	0
