# `copy` moves its two pages forward after each click of 64 bytes, with two writes of page registers. Now a page has up to
# 8 KiB, and `copy` moves them after 128 clicks. Both pages still end with the last click of the copy.
/^ENTRY(copy)/,/^	jmp	cret/{
/mov	$RO,KDSD5/d
/mov	$RW,KDSD6/d
s/seg5 = (src, 1 click read only)/seg5 = src/
s/seg6 = (dst, 1 click read./seg6 = dst/
/mov	.5\*8192.,r0/,/sob	r3,1b/c\
\	mov	r3,r2			/ r2 = min(count, 128)\
\	cmp	r2,$128.\
\	blos	2f\
\	mov	$128.,r2\
2:\
\	mov	r2,r0			/ both pages have r2 clicks:\
\	dec	r0			/   seg5 is read only,\
\	swab	r0			/   seg6 read/write\
\	bis	$RO,r0\
\	mov	r0,KDSD5\
\	bis	$RW,r0\
\	mov	r0,KDSD6\
\	mov	$5*8192.,r0		/ r0 = SEG5 { src }\
\	mov	$6*8192.,r1		/ r1 = SEG6 { dst }\
\	sub	r2,r3\
\	mov	r2,-(sp)\
4:\
\	mov	(r0)+,(r1)+\
\	mov	(r0)+,(r1)+\
\	mov	(r0)+,(r1)+\
\	mov	(r0)+,(r1)+\
\	mov	(r0)+,(r1)+\
\	mov	(r0)+,(r1)+\
\	mov	(r0)+,(r1)+\
\	mov	(r0)+,(r1)+\
\	mov	(r0)+,(r1)+\
\	mov	(r0)+,(r1)+\
\	mov	(r0)+,(r1)+\
\	mov	(r0)+,(r1)+\
\	mov	(r0)+,(r1)+\
\	mov	(r0)+,(r1)+\
\	mov	(r0)+,(r1)+\
\	mov	(r0)+,(r1)+\
\	mov	(r0)+,(r1)+\
\	mov	(r0)+,(r1)+\
\	mov	(r0)+,(r1)+\
\	mov	(r0)+,(r1)+\
\	mov	(r0)+,(r1)+\
\	mov	(r0)+,(r1)+\
\	mov	(r0)+,(r1)+\
\	mov	(r0)+,(r1)+\
\	mov	(r0)+,(r1)+\
\	mov	(r0)+,(r1)+\
\	mov	(r0)+,(r1)+\
\	mov	(r0)+,(r1)+\
\	mov	(r0)+,(r1)+\
\	mov	(r0)+,(r1)+\
\	mov	(r0)+,(r1)+\
\	mov	(r0)+,(r1)+\
\	sob	r2,4b\
\	add	(sp),KDSA5		/ the next pages\
\	add	(sp)+,KDSA6\
\	tst	r3\
\	bne	1b
}
