/ Text for a file of stdio, for vfprintf.c.
/
/ __sput(char *text, int count, struct prinfo *p)
/ __spad(int c, int count, struct prinfo *p): the same character again and again
/
/ They add the count to p->nwrtn. If the rest is not longer than the free part of the buffer, it goes there in one loop.
/ Else a character does what the macro __sputc of <stdio.h> does.

	.globl	___sput, ___spad, ___swbuf

IOB	= 0			/ of struct prinfo in local.h: the file
NWRTN	= 12			/ the number of the characters
W	= 4			/ of FILE: the free characters, 0 or less if the buffer has lines
LBF	= 16			/ the least W for a character that is not the end of a line

.text
___spad:
	mov	sp,r1
	tst	(r1)+		/ the address of c
	clr	r0
	br	1f
___sput:
	mov	2(sp),r1
	mov	$1,r0
1:	mov	r2,-(sp)
	mov	r3,-(sp)
	mov	r4,-(sp)
	mov	r0,r4		/ the step in the text
	mov	12(sp),r3	/ the count
	ble	4f
	mov	14(sp),r2
	add	r3,NWRTN(r2)
	mov	(r2),r2		/ the file. Its first word is the place in the buffer
2:	cmp	r3,W(r2)
	bgt	5f
	sub	r3,W(r2)
	mov	(r2),r0
	add	r3,(r2)
3:	movb	(r1),(r0)+
	add	r4,r1
	sob	r3,3b
4:	mov	(sp)+,r4
	mov	(sp)+,r3
	mov	(sp)+,r2
	rts	pc

5:	movb	(r1),r0
	add	r4,r1
	dec	W(r2)
	bge	6f
	cmp	W(r2),LBF(r2)
	blt	7f
	cmpb	r0,$12
	beq	7f
6:	movb	r0,*(r2)
	inc	(r2)
	br	8f
7:	mov	r1,-(sp)
	mov	r2,-(sp)
	mov	r0,-(sp)
	jsr	pc,___swbuf
	cmp	(sp)+,(sp)+
	mov	(sp)+,r1
8:	sob	r3,2b
	br	4b
