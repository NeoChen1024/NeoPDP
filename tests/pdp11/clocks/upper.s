# A string that changes in place: each load of a byte comes after a store of the other byte of its word.
body:	mov	$x,r1
	mov	$64,r0
1:	movb	(r1),r2
	bic	$040,r2
	movb	r2,(r1)+
	sob	r0,1b
	.data
x:	.space	64
