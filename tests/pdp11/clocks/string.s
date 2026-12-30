# A copy of a string, which ends at the flags of the store.
body:	mov	$x,r1
	mov	$y,r2
1:	movb	(r1)+,(r2)+
	bne	1b
	.data
x:	.rept	40
	.byte	0141
	.endr
	.byte	0
	.even
y:	.space	42
