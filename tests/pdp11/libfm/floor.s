/ double floor(x), ceil(x): MODF gives the fraction, and the integer part in the next accumulator.

one	= 040200
	.globl	_floor, _ceil
	.text
_floor:
	movf	2(sp),fr0
	modf	$one,fr0
	cfcc
	bge	1f
	subf	$one,fr1
1:
	movf	fr1,fr0
	rts	pc
_ceil:
	movf	2(sp),fr0
	modf	$one,fr0
	cfcc
	ble	1f
	addf	$one,fr1
1:
	movf	fr1,fr0
	rts	pc
