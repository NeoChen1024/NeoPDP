/ double sinh(x), cosh(x), tanh(x). Up to pi/4, sinh and tanh come from the polynomial of tan.s, because e^x - e^-x would
/ lose its first bits.

half	= 040000
one	= 040200
two	= 040400
	.globl	_sinh, _cosh, _tanh, _exp, tanhalf
	.text
_sinh:
	mov	2(sp),r0
	bic	$0100000,r0
	cmp	r0,$040111		/ pi/4
	bhis	1f
	jsr	pc,small
	subf	fr1,fr2
	addf	fr1,fr3
	br	2f
1:
	jsr	pc,power		/ e^|x| / 2
	movf	$fourth,fr1
	divf	fr0,fr1
	subf	fr1,fr0
	br	sign

_cosh:
	mov	2(sp),r0
	bic	$0100000,r0
	jsr	pc,power
	movf	$fourth,fr1
	divf	fr0,fr1
	addf	fr1,fr0
	rts	pc

_tanh:
	mov	2(sp),r0
	bic	$0100000,r0
	cmp	r0,$040111
	bhis	1f
	jsr	pc,small
	addf	fr1,fr2
	subf	fr1,fr3
2:
	divf	fr3,fr2
	mulf	fr0,fr2
	addf	fr2,fr0
	rts	pc
1:					/ 1 - 2 / (e^(2 |x|) + 1)
	cmp	r0,$041250		/ 21: the result is 1
	bhis	1f
	movf	2(sp),fr0
	absf	fr0
	addf	fr0,fr0
	movf	fr0,-(sp)
	jsr	pc,_exp
	add	$8.,sp
	addf	$one,fr0
	movf	$two,fr1
	divf	fr0,fr1
	movf	$one,fr0
	subf	fr1,fr0
	br	sign
1:
	movf	$one,fr0
sign:
	tst	2(sp)
	bpl	1f
	negf	fr0
1:
	rts	pc

/ h = x / 2 and z = -h h for tanhalf
small:
	movf	4(sp),fr0
	mulf	$half,fr0
	movf	fr0,fr1
	mulf	fr0,fr1
	negf	fr1
	jmp	tanhalf

/ e^|x| / 2. Near the largest number, e^(|x| - 1) e / 2.
power:
	movf	4(sp),fr0
	absf	fr0
	cmp	r0,$041660		/ 88
	bhis	1f
	movf	fr0,-(sp)
	jsr	pc,_exp
	add	$8.,sp
	mulf	$half,fr0
	rts	pc
1:
	subf	$one,fr0
	movf	fr0,-(sp)
	jsr	pc,_exp
	add	$8.,sp
	mulf	ehalf,fr0
	cfcc
	bvs	1f
	rts	pc
1:
	movf	huge,fr0
	mov	$ERANGE,_errno
	rts	pc

ERANGE	= 34.
fourth	= 037600
	.globl	_errno
	.data
huge:	077777; 0177777; 0177777; 0177777
/ From constants.py:
ehalf:	040255; 0174124; 054242; 0135513	/ 1.3591409142295225
