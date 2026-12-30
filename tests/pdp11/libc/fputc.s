/ int fputc(int c, FILE *f): the macro __sputc of <stdio.h>.

	.globl	_fputc, ___swbuf
W	= 4			/ of FILE, as in sput.s
LBF	= 16
.text
_fputc:
	mov	4(sp),r1
	dec	W(r1)
	blt	2f
1:	mov	(r1),r0
	movb	2(sp),(r0)+
	mov	r0,(r1)
	clr	r0
	bisb	2(sp),r0
	rts	pc
2:	cmp	W(r1),LBF(r1)
	blt	3f
	cmpb	2(sp),$12
	bne	1b
3:	jmp	___swbuf	/ with the same arguments
