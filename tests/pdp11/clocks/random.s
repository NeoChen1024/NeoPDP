# A branch on the high bit of random numbers: the clocks of a wrong guess.
	mov	$12345,r1
body:	mov	$64,r0
1:	mul	$25173,r1
	add	$13849,r1
	bpl	2f
	inc	r3
2:	sob	r0,1b
