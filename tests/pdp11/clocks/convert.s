# Integers to floating point and back.
	setd
	seti
body:	mov	$x,r1
	mov	$8,r0
1:	ldcid	(r1),ac0
	addd	ac0,ac0
	stcdi	ac0,r2
	mov	r2,(r1)
	asr	(r1)+
	sob	r0,1b
	.data
x:	.word	1,2,3,4,5,6,7,8
