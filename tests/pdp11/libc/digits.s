/ The digits of a number of 32 bits, for vfprintf.c. They go before `end`. The result is the first digit.
/ 0 has one digit.
/
/ char *__sdec(int high, int low, char *end): in decimal.
/ char *__sbits(int high, int low, char *end, int mask, int shift, int small): in base 8 or 16. `mask` has the bits that are
/ not of the last digit, and -`shift` is the number of the bits of a digit, less 1. `small` is 040 for small letters.
/
/ These functions have no tables: the data of a program can be near its limit.

	.globl	___sdec, ___sbits, __hextab

.text
___sdec:
	mov	r2,-(sp)
	mov	r3,-(sp)
	mov	12(sp),r2
	mov	10(sp),r1
	mov	6(sp),r0
	beq	3f

	/ More than 16 bits: the last four digits. The rest of the number goes to r3 and the stack. DIV is right for a number
	/ below 32768 times the divisor
1:	mov	r1,-(sp)
	mov	r0,r1
	clr	r0
	div	$10000.,r0
	mov	r0,r3
	mov	r1,r0
	mov	(sp),r1
	clr	(sp)
	cmp	r0,$5000.	/ 5000 times 65536 is 10000 times 32768
	blo	2f
	sub	$5000.,r0
	mov	$100000,(sp)
2:	div	$10000.,r0
	add	r0,(sp)
	jsr	pc,four
	mov	(sp)+,r1
	mov	r3,r0
	bne	1b

	/ r1 has 16 bits
3:	jsr	pc,digit
	bne	3b
	mov	r2,r0
	mov	(sp)+,r3
	mov	(sp)+,r2
	rts	pc

	/ the last four digits of r1, and the last one. The rest of the number stays in r1
four:	jsr	pc,two
two:	jsr	pc,digit
digit:	clr	r0
	div	$10.,r0
	add	$60,r1
	movb	r1,-(r2)
	mov	r0,r1
	rts	pc

___sbits:
	mov	r2,-(sp)
	mov	r3,-(sp)
	mov	r4,-(sp)
	mov	10(sp),r0
	mov	12(sp),r1
	mov	14(sp),r2
	mov	16(sp),r4
1:	mov	r1,r3
	bic	r4,r3
	add	$__hextab,r3
	movb	(r3),-(r2)
	bisb	22(sp),(r2)
	clc
	ror	r0
	ror	r1
	ashc	20(sp),r0
	bne	1b
	mov	r2,r0
	mov	(sp)+,r4
	mov	(sp)+,r3
	mov	(sp)+,r2
	rts	pc
