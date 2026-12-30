# Calls of code that is not in the instruction cache. The run has 151 iterations, so that no line comes again.
	mov	$x,r1
body:	mov	$8,r0
1:	jsr	pc,(r1)
	add	$32,r1
	sob	r0,1b
	jmp	body
x:	.rept	1280
	rts	pc
	.space	30
	.endr
