/ double log(x), log10(x). x = 2^k m, with m from 1 to 2, and c is the middle of one of 16 parts of this interval. With
/ s = (m - c) / (m + c) and z = s s, log(x) = k log(2) + log(c) + 2 s + s z L(z).
/ Near 1, this sum loses its first bits. There, f = x - 1, s = f / (2 + f), h = f f / 2, and
/ log(x) = f - (h - s (h + z M(z))).

EDOM	= 33.
half	= 040000
one	= 040200
two	= 040400
	.globl	_log, _log10, _errno
	.globl	logc, m1, m2, m3, m4, ln2hi, ln2lo	/ for pow
	.text
_log10:
	movf	2(sp),fr0
	mov	2(sp),r0
	jsr	pc,1f
	mulf	lge,fr0
	rts	pc
_log:
	movf	2(sp),fr0
	mov	2(sp),r0
1:
	ble	4f
	cmp	r0,$040160		/ 1 - 1/16
	blo	2f
	cmp	r0,$040210		/ 1 + 1/16
	blo	3f
2:
	movei	fr0,r1
	movie	$1,fr0
	dec	r1
	bic	$0177607,r0
	asl	r0
	add	$logc,r0
	movof	(r0)+,fr1
	movf	fr0,fr2
	subf	fr1,fr2
	addf	fr0,fr1
	divf	fr1,fr2
	movf	fr2,fr1
	mulf	fr2,fr1
	movf	l3,fr3
	mulf	fr1,fr3
	addf	l2,fr3
	mulf	fr1,fr3
	addf	l1,fr3
	mulf	fr1,fr3
	mulf	fr2,fr3
	movif	r1,fr1
	movf	fr1,fr0
	mulf	ln2hi,fr0
	addf	(r0)+,fr0
	mulf	ln2lo,fr1
	addf	fr1,fr3
	movof	(r0),fr1
	addf	fr1,fr3
	addf	fr2,fr2
	addf	fr2,fr3
	addf	fr3,fr0
	rts	pc
3:
	subf	$one,fr0
	movf	$two,fr1
	addf	fr0,fr1
	movf	fr0,fr2
	divf	fr1,fr2
	movf	fr2,fr1
	mulf	fr2,fr1
	movf	m4,fr3
	mulf	fr1,fr3
	addf	m3,fr3
	mulf	fr1,fr3
	addf	m2,fr3
	mulf	fr1,fr3
	addf	m1,fr3
	mulf	fr1,fr3
	movf	fr0,fr1
	mulf	fr0,fr1
	mulf	$half,fr1
	addf	fr1,fr3
	mulf	fr2,fr3
	subf	fr3,fr1
	subf	fr1,fr0
	rts	pc
4:
	movf	mhuge,fr0
	mov	$EDOM,_errno
	rts	pc

	.data
mhuge:	0177777; 0177777; 0177777; 0177777
/ From constants.py:
/ c = 1 + (2 i + 1) / 32 as a float, 40 bits of log(c) as a double, and as a float what is missing
logc:	040204; 0; 036774; 012330; 071700; 0; 025114; 0464
	040214; 0; 037267; 0103224; 053454; 0; 0125245; 0121441
	040224; 0; 037424; 0125227; 0140400; 0; 0125255; 0145500
	040234; 0; 037512; 0111324; 0163643; 0; 0125224; 0134234
	040244; 0; 037575; 0144303; 065362; 0; 0124552; 0134525
	040254; 0; 037627; 043425; 0153411; 0; 0125063; 0154365
	040264; 0; 037656; 0106755; 0175300; 0100000; 0125306; 0132756
	040274; 0; 037704; 0150634; 033012; 0; 025026; 0126552
	040304; 0; 037732; 023673; 0157144; 0100000; 0124435; 071501
	040314; 0; 037756; 0121520; 023016; 0; 025224; 013735
	040324; 0; 040001; 025225; 026456; 0100000; 024776; 0143234
	040334; 0; 040012; 0123036; 0113646; 0140000; 0125205; 0112634
	040344; 0; 040023; 0145360; 0112115; 0100000; 025015; 072674
	040354; 0; 040034; 0117406; 0115261; 040000; 025206; 065161
	040364; 0; 040045; 023702; 0166602; 0; 0125042; 077354
	040374; 0; 040055; 065002; 060655; 0; 0124723; 02326
ln2hi:	040061; 071027; 0173721; 0140000	/ 0.69314718055989033
ln2lo:	025167; 0115274; 0117073; 034600	/ 5.4979230187083712e-14
lge:	037736; 055730; 0124467; 024162	/ 0.43429448190325182
/ 3 terms, error 2^-57.9
l3:	037622; 053316; 055345; 061145	/ 0.28581852778979028
l2:	037714; 0146314; 047020; 0132572	/ 0.3999999852461355
l1:	040052; 0125252; 0125253; 050677	/ 0.66666666666726027
/ 4 terms, error 2^-61.8
m4:	037544; 03507; 053271; 0150515	/ 0.22268401591141301
m3:	037622; 044427; 02170; 0150563	/ 0.28571388177479917
m2:	037714; 0146314; 0146776; 0171146	/ 0.40000000013921949
m1:	040052; 0125252; 0125252; 0123170	/ 0.66666666666665175
