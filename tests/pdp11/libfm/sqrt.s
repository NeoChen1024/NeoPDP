/ double sqrt(x): Heron's method. The first value has half of the exponent and 5 good bits. Two steps with single
/ precision and two with double precision follow.

EDOM	= 33.
half	= 040000
	.globl	_sqrt, _errno
	.text
_sqrt:
	mov	2(sp),r0
	ble	1f
	asr	r0
	add	$020075,r0
	clr	-(sp)
	mov	r0,-(sp)
	setf
	movf	(sp)+,fr1
	movof	2(sp),fr0
	movf	fr0,fr2
	divf	fr1,fr2
	addf	fr2,fr1
	mulf	$half,fr1
	divf	fr1,fr0
	addf	fr0,fr1
	mulf	$half,fr1
	setd
	movf	2(sp),fr0
	movf	fr0,fr2
	divf	fr1,fr2
	addf	fr2,fr1
	mulf	$half,fr1
	divf	fr1,fr0
	addf	fr1,fr0
	mulf	$half,fr0
	rts	pc
1:
	clrf	fr0
	tst	r0
	beq	1f
	mov	$EDOM,_errno
1:
	rts	pc
