/ double pow(x, y) = exp(y log(x)). exp makes the error of y log(x) up to 88 times larger, so log(x) has two parts here:
/ high (24 bits) + low. The terms are those of log.s, but the quotient s also has two parts:
/ sh (24 bits) + sl, with sl = (m - c - sh (m + c)) / (m + c).

EDOM	= 33.
ERANGE	= 34.
one	= 040200
two	= 040400
half	= 040000
	.globl	_pow, expsum, logc, m1, m2, m3, m4, ln2hi, ln2lo, _errno
	.text
_pow:
	mov	2(sp),r0
	ble	5f
	cmp	10.(sp),$two		/ x^2
	bne	power
	mov	12.(sp),r1
	bis	14.(sp),r1
	bis	16.(sp),r1
	bne	power
	movf	2(sp),fr0
	mulf	fr0,fr0
	cfcc
	bvs	8f
	rts	pc
5:					/ x <= 0
	movf	10.(sp),fr2
	cfcc
	bne	1f
	movf	$one,fr0
	rts	pc
1:
	tst	r0
	bne	1f
	clrf	fr0
	tst	10.(sp)
	bpl	2f
3:
	mov	$EDOM,_errno
2:
	rts	pc
1:					/ x < 0: y must be an integer
	modf	$one,fr2
	cfcc
	beq	1f
	clrf	fr0
	br	3b
1:
	movf	$half,fr2
	mulf	fr3,fr2
	modf	$one,fr2
	stfps	-(sp)			/ Z: y is even
	movf	12.(sp),fr0
	movf	fr0,-(sp)
	movf	12.(sp),fr0
	absf	fr0
	movf	fr0,-(sp)
	mov	(sp),r0
	jsr	pc,power
	add	$16.,sp
	bit	$4,(sp)+
	bne	2b
	negf	fr0
	rts	pc
8:
	movf	huge,fr0
	mov	$ERANGE,_errno
	rts	pc

/ x > 0, and its first word is in r0. The arguments are at 2(sp) and 10.(sp).
power:
	movf	2(sp),fr0
	clr	r1
	cmp	r0,$040160		/ 1 - 1/16
	blo	1f
	cmp	r0,$040210		/ 1 + 1/16
	bhis	1f
	mov	$unit,r0
	br	2f
1:
	movei	fr0,r1
	movie	$1,fr0
	dec	r1
	bic	$0177607,r0
	asl	r0
	add	$logc,r0
2:
	sub	$8.,sp
	movof	(r0)+,fr1		/ c
	movf	fr0,fr2
	subf	fr1,fr2			/ m - c
	movf	fr0,fr3
	addf	fr1,fr3			/ m + c
	movf	fr2,fr4
	divf	fr3,fr2			/ s
	movf	fr3,fr5
	movfo	fr2,(sp)
	movfo	fr3,4(sp)
	movof	4(sp),fr3		/ th: 24 bits of m + c
	movf	fr3,fr2
	subf	fr1,fr2
	subf	fr2,fr0			/ tl = m - (th - c)
	movof	(sp),fr1		/ sh
	mulf	fr1,fr0			/ sh tl
	mulf	fr1,fr3			/ sh th
	movf	fr4,fr2
	subf	fr3,fr2
	subf	fr0,fr2
	divf	fr5,fr2			/ sl
	movf	fr1,fr0
	addf	fr2,fr0			/ s
	movf	fr0,fr3
	mulf	fr3,fr3
	movf	fr2,fr4			/ sl
	movf	m4,fr2
	mulf	fr3,fr2
	addf	m3,fr2
	mulf	fr3,fr2
	addf	m2,fr2
	mulf	fr3,fr2
	addf	m1,fr2
	mulf	fr3,fr2
	mulf	fr0,fr2			/ s z M(z)
	addf	fr1,fr1			/ B = 2 sh
	movf	fr4,fr0
	addf	fr0,fr0
	addf	fr0,fr2
	movif	r1,fr3
	movf	fr3,fr0
	mulf	ln2hi,fr0
	addf	(r0)+,fr0		/ A = k log(2) + log(c): exact
	mulf	ln2lo,fr3
	addf	fr3,fr2
	movof	(r0),fr3
	addf	fr3,fr2			/ C: all that is missing in A + B
	movf	fr0,fr3
	addf	fr1,fr3
	addf	fr2,fr3
	movfo	fr3,(sp)
	movof	(sp),fr3		/ high
	movf	fr3,fr4
	subf	fr0,fr3
	subf	fr1,fr3
	subf	fr3,fr2			/ low
	movf	18.(sp),fr1		/ y
	mulf	fr1,fr2
	movfo	fr1,(sp)
	cfcc
	bvs	6f			/ y is too large for its float
	movof	(sp),fr0		/ yh
	subf	fr0,fr1
	mulf	fr4,fr1
	addf	fr1,fr2			/ what is missing in yh high
	mulf	fr4,fr0			/ exact
	add	$8.,sp
	cfcc
	bvs	7f
	movfo	fr0,-(sp)
	mov	(sp),r0
	cmp	(sp)+,(sp)+
	bic	$0100000,r0
	cmp	r0,$041662		/ 89
	bhis	7f
	jsr	pc,expsum
	cfcc
	bvs	8f
	rts	pc
6:
	add	$8.,sp
7:					/ y log(x) is too large: its sign
	movf	fr4,fr0
	cfcc
	beq	2f
	mov	10.(sp),r0
	cfcc
	bpl	1f
	com	r0
1:
	tst	r0
	bmi	1f
8:
	movf	huge,fr0
	mov	$ERANGE,_errno
	rts	pc
1:
	clrf	fr0
	rts	pc
2:
	movf	$one,fr0
	rts	pc

	.data
huge:	077777; 0177777; 0177777; 0177777
unit:	040200; 0; 0; 0; 0; 0; 0; 0	/ c = 1
