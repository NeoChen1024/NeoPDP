# A branch with a pattern of 12 rounds, which the history knows.
	mov	$x,r1
body:	mov	$24,r0
1:	tst	(r1)+
	beq	2f
	inc	r2
2:	cmp	r1,$x+24
	bne	3f
	mov	$x,r1
3:	sob	r0,1b
	.data
x:	.word	0,1,1,0,1,0,0,0,1,1,1,0
