/ double sin(x), cos(x): polynomials for r = x - n pi/2.

half	= 040000
one	= 040200
	.globl	_sin, _cos, pio2
	.text
_cos:
	mov	$1,r0
	br	1f
_sin:
	clr	r0
1:
	movf	2(sp),fr0
	mov	2(sp),r1
	bic	$0100000,r1
	cmp	r1,$040111		/ pi/4
	blo	1f
	jsr	pc,pio2
1:
	movf	fr0,fr1
	mulf	fr0,fr1
	bit	$1,r0
	bne	2f
	movf	s6,fr2
	mulf	fr1,fr2
	addf	s5,fr2
	mulf	fr1,fr2
	addf	s4,fr2
	mulf	fr1,fr2
	addf	s3,fr2
	mulf	fr1,fr2
	addf	s2,fr2
	mulf	fr1,fr2
	addf	s1,fr2
	mulf	fr1,fr2
	mulf	fr0,fr2
	addf	fr2,fr0
	br	3f
2:
	movf	c6,fr2
	mulf	fr1,fr2
	addf	c5,fr2
	mulf	fr1,fr2
	addf	c4,fr2
	mulf	fr1,fr2
	addf	c3,fr2
	mulf	fr1,fr2
	addf	c2,fr2
	mulf	fr1,fr2
	addf	c1,fr2
	mulf	fr1,fr2
	mulf	fr1,fr2
	mulf	$half,fr1
	subf	fr2,fr1
	movf	$one,fr0
	subf	fr1,fr0
3:
	bit	$2,r0
	beq	1f
	negf	fr0
1:
	rts	pc

	.data
/ From constants.py:
/ 6 terms, error 2^-58.0
s6:	030056; 0144257; 073056; 0145204	/ 1.5896505586381721e-10
s5:	0131727; 027460; 061646; 0153074	/ -2.505075327488356e-08
s4:	033470; 0167432; 0134200; 054342	/ 2.7557313662119719e-06
s3:	0135120; 06400; 0147005; 013053	/ -0.00019841269829725373
s2:	036410; 0104210; 0104207; 0141015	/ 0.008333333333322316
s1:	0137452; 0125252; 0125252; 0125106	/ -0.16666666666666632
/ 6 terms, error 2^-64.2
c6:	0127107; 0153151; 061447; 024574	/ -1.1359449307680592e-11
c5:	031017; 072364; 044673; 041057	/ 2.0875719570797787e-09
c4:	0132623; 0171174; 01233; 0161071	/ -2.7557314326120081e-07
c3:	034320; 06400; 0147125; 0136345	/ 2.4801587289395241e-05
c2:	0135666; 05540; 0133012; 0105003	/ -0.001388888888887399
c1:	037052; 0125252; 0125252; 0125134	/ 0.041666666666666602
