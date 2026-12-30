# The address of a store comes from a load that starts again. The loads after it need the same byte. They have their
# address at different times, also in the clock of the store.
	clr	r3
body:
	.irp	n,0,1,2,3,4,5,6,7,8,9,10,11,12,13,14,15
	mov	$x,r5
	mov	$x,r1
	mul	$1,r1
	mov	r1,p
	mov	p,r1
	movb	r0,(r1)
	.rept	\n
	add	r3,r5
	.endr
	movb	(r5),r2
	add	r2,r4
	inc	r0
	.endr
	.data
p:	.word	0
x:	.word	0
