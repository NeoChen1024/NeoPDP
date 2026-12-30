# Two chains of additions: both ALUs in each clock.
body:	mov	$50,r0
1:	add	$3,r1
	add	$5,r2
	xor	r1,r3
	sob	r0,1b
