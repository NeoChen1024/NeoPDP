# A jump through a table, to five places in a cycle.
body:	mov	$10,r0
1:	jmp	*t(r1)
2:	inc	r2
	br	4f
3:	inc	r3
4:	tst	(r1)+
	cmp	r1,$10
	bne	5f
	clr	r1
5:	sob	r0,1b
	.data
t:	.word	2b,3b,2b,3b,3b
