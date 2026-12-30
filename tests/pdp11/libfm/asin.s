/ double asin(x) = atan2(x, q) and acos(x) = atan2(q, x), with q = sqrt((1 - x) (1 + x)). Both terms are right in their
/ last bit, also near 1.

EDOM	= 33.
one	= 040200
	.globl	_asin, _acos, _sqrt, _atan2, _errno
	.text
_asin:
	movf	2(sp),fr0
	jsr	pc,side
	movf	fr0,-(sp)
	movf	10.(sp),fr0
	br	1f
_acos:
	movf	2(sp),fr0
	jsr	pc,side
	movf	2(sp),fr1
	movf	fr1,-(sp)
1:
	movf	fr0,-(sp)
	jsr	pc,_atan2
	add	$16.,sp
	rts	pc

/ q. If |x| > 1, the function that called it returns 0.
side:
	movf	$one,fr1
	subf	fr0,fr1
	addf	$one,fr0
	mulf	fr1,fr0
	cfcc
	bmi	1f
	movf	fr0,-(sp)
	jsr	pc,_sqrt
	add	$8.,sp
	rts	pc
1:
	mov	$EDOM,_errno
	clrf	fr0
	tst	(sp)+
	rts	pc
