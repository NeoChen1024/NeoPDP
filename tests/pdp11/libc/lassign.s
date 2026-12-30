/ `a /= b` and the like: r0 is the function for `/`. The arguments are the address of a, and b.

	.globl	lassign
.text
lassign:
	mov	r2,-(sp)
	mov	10(sp),-(sp)
	mov	10(sp),-(sp)
	mov	10(sp),r2
	mov	2(r2),-(sp)
	mov	(r2),-(sp)
	jsr	pc,(r0)
	add	$10,sp
	mov	r0,(r2)+
	mov	r1,(r2)
	mov	(sp)+,r2
	rts	pc
