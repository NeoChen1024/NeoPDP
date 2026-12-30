# Stores to other lines while a line comes from the memory. The run has 151 iterations, so that no line comes again.
	mov	$x,r1
body:	mov	$8,r0
1:	mov	(r1),r3
	mov	$y,r2
	.rept	14
	clr	(r2)+
	.endr
	add	$32,r1
	sob	r0,1b
	.data
y:	.space	64
x:	.space	40960
