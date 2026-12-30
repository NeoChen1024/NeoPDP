/ double hypot(x, y), cabs(z): sqrt(x x + y y). If a square can be too large or too small, both exponents become
/ smaller by that of the larger number.

ERANGE	= 34.
	.globl	_hypot, _cabs, _sqrt, _errno
	.text
_cabs:
_hypot:
	movf	2(sp),fr0
	absf	fr0
	movf	10.(sp),fr1
	absf	fr1
	mov	2(sp),r0
	bic	$0100000,r0
	mov	10.(sp),r1
	bic	$0100000,r1
	cmp	r0,r1
	bhis	1f
	movf	fr0,fr2
	movf	fr1,fr0
	movf	fr2,fr1
	mov	r1,r0
1:					/ fr0 >= fr1, but for the last bits
	cmp	r0,$060000		/ 2^63
	bhis	2f
	cmp	r0,$030000		/ 2^-32
	blo	2f
	mulf	fr0,fr0
	mulf	fr1,fr1
	addf	fr1,fr0
	movf	fr0,-(sp)
	jsr	pc,_sqrt
	add	$8.,sp
	rts	pc
2:
	tst	r0
	beq	3f
	movei	fr0,r1
	movie	$0,fr0
	movei	fr1,r0
	sub	r1,r0
	movie	r0,fr1			/ 0 if it is too small
	mulf	fr0,fr0
	mulf	fr1,fr1
	addf	fr1,fr0
	movf	fr0,-(sp)
	jsr	pc,_sqrt
	add	$8.,sp
	movei	fr0,r0
	add	r1,r0
	movie	r0,fr0
	cfcc
	bvs	4f
	rts	pc
3:
	clrf	fr0
	rts	pc
4:
	movf	huge,fr0
	mov	$ERANGE,_errno
	rts	pc

	.data
huge:	077777; 0177777; 0177777; 0177777
