# Divisions in a chain.
	setd
	ldd	$040300,ac1
body:	ldd	$040200,ac0
	mov	$8,r0
1:	divd	ac1,ac0
	sob	r0,1b
