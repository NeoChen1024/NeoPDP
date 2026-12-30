# A recursion of 24 calls: the stack of the return addresses.
body:	mov	$24,r0
	jsr	pc,1f
	jmp	body
1:	dec	r0
	beq	2f
	jsr	pc,1b
	inc	r1
2:	rts	pc
