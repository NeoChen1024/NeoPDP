/ The digits of a number of 32 bits, for vfprintf.c. They go before `end`, which is even. The result is the first digit.
/ 0 has one digit.
/
/ char *__sdec(int high, int low, char *end): in decimal.
/ char *__sbits(int high, int low, char *end, int mask, int shift, char *digits): in base 8 or 16. `mask` has the bits that
/ are not of the last digit, and -`shift` is the number of the bits of a digit, less 1.
/
/ DIV gives two decimal digits at a time, and is right for a number below 32768 times the divisor.

	.globl	___sdec, ___sbits

.text
___sdec:
	mov	r2,-(sp)
	mov	r3,-(sp)
	mov	12(sp),r2
	mov	10(sp),r1
	mov	6(sp),r0
	beq	3f

	/ more than 16 bits: the last four digits. The rest of the number goes to r3 and the stack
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
	clr	r0
	div	$100.,r0
	asl	r1
	mov	pairs(r1),-(r2)
	asl	r0
	mov	pairs(r0),-(r2)
	mov	(sp)+,r1
	mov	r3,r0
	bne	1b

	/ r1 has 16 bits, r0 is 0
3:	cmp	r1,$100.
	blo	4f
	div	$100.,r0
	asl	r1
	mov	pairs(r1),-(r2)
	mov	r0,r1
	clr	r0
	br	3b
4:	asl	r1
	mov	pairs(r1),-(r2)
	cmp	r1,$20.
	bhis	5f
	inc	r2
5:	mov	r2,r0
	mov	(sp)+,r3
	mov	(sp)+,r2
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
	add	22(sp),r3
	movb	(r3),-(r2)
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

.data
.even
pairs:	<00010203040506070809>
	<10111213141516171819>
	<20212223242526272829>
	<30313233343536373839>
	<40414243444546474849>
	<50515253545556575859>
	<60616263646566676869>
	<70717273747576777879>
	<80818283848586878889>
	<90919293949596979899>
