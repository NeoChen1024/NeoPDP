# Shifts of words and of double words.
body:	mov	$16,r0
	mov	$12345,r3
1:	mov	r3,r1
	ash	$-3,r1
	clr	r2
	ashc	$5,r2
	add	r1,r3
	sob	r0,1b
