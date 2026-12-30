/ double tan(x). r = x - n pi/2, h = r / 2, z = h h, w = z T(z), and u = h / tan(h) = 1 - w. Then
/ tan(r) = 2 h u / (u u - z) = r + r (u w + z) / (u u - z). For an odd n, tan(x) = -1 / tan(r).
/ With z = -h h, the same T gives u = h / tanh(h), tanh(r) = r + r (u w + z) / (u u - z), and
/ sinh(r) = r + r (u w - z) / (u u + z).

half	= 040000
one	= 040200
	.globl	_tan, tanhalf, pio2
	.text
_tan:
	clr	r0
	movf	2(sp),fr0
	mov	2(sp),r1
	bic	$0100000,r1
	cmp	r1,$040111		/ pi/4
	blo	1f
	jsr	pc,pio2
1:
	mulf	$half,fr0
	movf	fr0,fr1
	mulf	fr0,fr1
	jsr	pc,tanhalf
	addf	fr1,fr2
	subf	fr1,fr3
	bit	$1,r0
	bne	1f
	divf	fr3,fr2
	mulf	fr0,fr2
	addf	fr2,fr0
	rts	pc
1:					/ this sum is u, but its error is that of the other term too
	addf	fr3,fr2
	mulf	fr2,fr0
	divf	fr0,fr3
	movf	fr3,fr0
	negf	fr0
	rts	pc

/ With h in fr0 and z in fr1: r = 2 h in fr0, u w in fr2, and u u in fr3. |h| <= pi/8.
tanhalf:
	movf	t8,fr2
	mulf	fr1,fr2
	addf	t7,fr2
	mulf	fr1,fr2
	addf	t6,fr2
	mulf	fr1,fr2
	addf	t5,fr2
	mulf	fr1,fr2
	addf	t4,fr2
	mulf	fr1,fr2
	addf	t3,fr2
	mulf	fr1,fr2
	addf	t2,fr2
	mulf	fr1,fr2
	addf	t1,fr2
	mulf	fr1,fr2
	movf	$one,fr3
	subf	fr2,fr3			/ u
	mulf	fr3,fr2
	mulf	fr3,fr3
	addf	fr0,fr0
	rts	pc

	.data
/ From constants.py:
/ 8 terms, error 2^-61.0
t8:	031676; 0171377; 050133; 0110377	/ 2.2229413534619611e-08
t7:	032553; 0107321; 027003; 0131246	/ 2.1938037064819476e-07
t6:	033421; 040055; 032452; 0173517	/ 2.1644039424442917e-06
t5:	034263; 052170; 027511; 044443	/ 2.137779699244129e-05
t4:	035135; 0165674; 0114665; 0120722	/ 0.00021164021164335624
t3:	036012; 0131525; 0160014; 0131517	/ 0.0021164021164164397
t2:	036666; 05540; 0133013; 060240	/ 0.022222222222222213
t1:	037652; 0125252; 0125252; 0125247	/ 0.33333333333333331
