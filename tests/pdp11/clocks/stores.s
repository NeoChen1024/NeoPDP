# Stores to 40 lines, faster than the memory takes them: the ring of the stores.
body:	mov	$x,r1
	mov	$40,r0
1:	mov	r0,(r1)
	add	$32,r1
	sob	r0,1b
	.data
x:	.space	1280
