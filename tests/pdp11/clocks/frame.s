# Functions that save R2 to R4, with an argument on the stack, and a frame in R5.
body:	mov	$8,r3
1:	mov	r3,-(sp)
	jsr	pc,2f
	tst	(sp)+
	sob	r3,1b
	jmp	body
2:	mov	r5,-(sp)
	mov	sp,r5
	mov	r4,-(sp)
	mov	r3,-(sp)
	mov	r2,-(sp)
	mov	4(r5),r3
	asl	r3
	mov	r3,r0
	mov	(sp)+,r2
	mov	(sp)+,r3
	mov	(sp)+,r4
	mov	(sp)+,r5
	rts	pc
