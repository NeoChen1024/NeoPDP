# Two chains with a multiplication and a division: both units.
body:	mov	$16,r0
	mov	$1234,r1
	mov	$2345,r3
1:	mul	$7,r1
	mul	$5,r3
	clr	r2
	bic	$0100000,r3
	div	$9,r2
	mov	r2,r3
	sob	r0,1b
