# Comparisons without a sign: the branches need two flags.
body:	mov	$x,r1
	clr	r2
	mov	$16,r0
1:	cmp	(r1)+,$100
	bhi	2f
	inc	r2
2:	cmp	r2,r1
	blos	3f
	clr	r2
3:	sob	r0,1b
	.data
x:	.word	1,200,1,200,1,200,1,200,1,200,1,200,1,200,1,200
