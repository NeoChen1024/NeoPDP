/ pio2: r = x - n pi/2 for sin, cos and tan, with the n nearest to x / (pi/2). x is in fr0, and r also. n is added to r0:
/ its last two bits are right. r1 is the first word of x without its sign. fr1 to fr3 change.
/ pi/2 has parts whose product with n is exact, so that r has all its bits, also if it is small.
/ From 2^31 on, r is 0.

half	= 040000
one	= 040200
four	= 040600
fourth	= 037600
	.globl	pio2
	.text
pio2:
	cmp	r1,$043200		/ 2^12
	bhis	2f
	movf	fr0,fr1
	mulf	twopi,fr1
	addf	bias,fr1		/ a positive number for the conversion, which cuts the fraction
	movfi	fr1,r1
	add	r1,r0
	sub	$010000,r1
	movif	r1,fr3
	movf	fr3,fr1
	mulf	pi1,fr1
	movf	fr0,fr2
	subf	fr1,fr0
	movf	fr3,fr1
	mulf	pi2,fr1
	subf	fr1,fr0
	movei	fr0,r1
	cmp	r1,$-24.
	blt	1f
	rts	pc
1:					/ most bits of x went away: with more of pi/2
	movf	fr2,fr0
	movf	fr3,fr1
	mulf	pi1,fr1
	subf	fr1,fr0
	movf	fr3,fr1
	mulf	pi2a,fr1
	subf	fr1,fr0
	mulf	pi2b,fr3
	subf	fr3,fr0
	rts	pc
2:
	cmp	r1,$050000		/ 2^31
	bhis	3f
	movf	fr0,fr2
	mulf	twopi,fr2
	cfcc
	bmi	1f
	addf	$one,fr2
1:
	subf	$half,fr2
	modf	$one,fr2
	movf	fr3,fr1
	mulf	q1,fr1
	subf	fr1,fr0
	movf	fr3,fr1
	mulf	q2,fr1
	subf	fr1,fr0
	movf	fr3,fr1			/ up to here, r is exact
	mulf	q3,fr1
	movf	fr3,fr2
	mulf	q4,fr2
	addf	fr2,fr1
	subf	fr1,fr0
	movf	fr3,fr2
	mulf	$fourth,fr2
	modf	$one,fr2
	mulf	$four,fr2
	movfi	fr2,r1
	add	r1,r0
	rts	pc
3:
	clrf	fr0
	rts	pc

	.data
/ From constants.py:
bias:	043200; 02000; 0; 0	/ 4096.5
twopi:	040042; 0174603; 067116; 042025	/ 0.63661977236758138
pi1:	040311; 07732; 0121041; 0	/ 1.5707963267941523
pi2:	026121; 0102151; 0104614; 0142427	/ 7.4435474804866232e-13
pi2a:	026121; 0102151; 0104614; 0	/ 7.4435474804802548e-13
pi2b:	014105; 013401; 0134071; 0121122	/ 6.3683171635109499e-25
q1:	040311; 07732; 0; 0	/ 1.5707962512969971
q2:	032242; 020550; 0; 0	/ 7.5497894158615964e-08
q3:	024302; 032304; 0; 0	/ 5.3903025299577648e-15
q4:	016306; 061213; 0100334; 016321	/ 3.2820035428735005e-22
