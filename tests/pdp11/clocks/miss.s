# Loads that find no line in the data cache. The run has 151 iterations, so that no line comes again.
	mov	$x,r1
body:	mov	$8,r0
1:	add	(r1),r2
	add	$32,r1
	sob	r0,1b
	.data
x:	.space	40960
