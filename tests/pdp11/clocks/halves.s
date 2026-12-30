# Two stores to one word. The load of the low byte needs the first one, and not the second one. It comes at different
# times, also after the second store looked for older ones.
	clr	r3
body:
	.irp	n,0,2,4,6,8,10
	mov	$x,r5
	mov	r0,x
	movb	r0,x+1
	.rept	\n
	add	r3,r5
	.endr
	movb	(r5),r2
	add	r2,r4
	inc	r0
	.endr
	.data
x:	.word	0
