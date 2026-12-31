/*
 * in_cksum(m, len): the checksum of the Internet protocols, over the first len bytes of a chain of mbufs.
 *
 * It takes the place of in_cksum.c, which needs the registers that the cc of 2.11BSD gives to its variables.
 *
 * r0: the mbuf, r1: the bytes that are not done, r2: the sum, r3: the bytes of this mbuf, r4: their address
 */
#include "DEFS.h"

#define	M_NEXT	0
#define	M_OFF	2
#define	M_LEN	4

ENTRY(in_cksum)
	mov	r2,-(sp)
	mov	r3,-(sp)
	mov	r4,-(sp)
	mov	r5,-(sp)
	clr	-(sp)			/ bit 0: the number of bytes until now is odd
	clr	-(sp)			/ bit 0: the two bytes of the sum are exchanged
	mov	14.(sp),r0
	mov	16.(sp),r1
	clr	r2
1:
	tst	r1
	beq	8f
	tst	r0
	beq	7f
	mov	M_LEN(r0),r3
	cmp	r3,r1
	blos	2f
	mov	r1,r3
2:
	sub	r3,r1
	mov	r0,r4
	add	M_OFF(r0),r4
	mov	M_NEXT(r0),r0
	tst	r3
	beq	1b
	/ A byte at an even address goes to the low byte of the sum. So the bytes of the sum change their places if the
	/ first byte is at an odd address, or has an odd number of bytes before it, but not both.
	mov	r4,r5
	add	(sp),r5
	add	2(sp),r5
	asr	r5
	bcc	3f
	swab	r2
	inc	(sp)
3:
	add	r3,2(sp)
	bit	$1,r4
	beq	4f
	clr	r5
	bisb	(r4)+,r5
	swab	r5
	add	r5,r2
	adc	r2
	dec	r3
4:
	clr	r5
	asr	r3
	adc	r5			/ 1: one more byte behind the words
	tst	r3
	beq	6f
5:
	add	(r4)+,r2
	adc	r2
	sob	r3,5b
6:
	tst	r5
	beq	1b
	clr	r5
	bisb	(r4)+,r5
	add	r5,r2
	adc	r2
	br	1b
7:
	mov	$9f,-(sp)
	jsr	pc,_printf
	tst	(sp)+
8:
	asr	(sp)+
	bcc	1f
	swab	r2
1:
	tst	(sp)+
	mov	r2,r0
	com	r0
	mov	(sp)+,r5
	mov	(sp)+,r4
	mov	(sp)+,r3
	mov	(sp)+,r2
	rts	pc

	.data
9:	<cksum: out of data\n\0>
	.even
	.text
