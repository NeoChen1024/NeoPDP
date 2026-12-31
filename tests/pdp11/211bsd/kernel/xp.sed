# The driver of the RP06. In a kernel for more than one drive, it first searches for the sector, and an interrupt starts the
# transfer. This helps only a disk that turns. Without it, a transfer has one interrupt. Then these writes also have no use:
# IE before and after a transfer, because the command sets it, and the reset of an attention that is not there.
s/^#if NXPD > 1/#if 0/
/^xpustart/,/^xpstart/{
/hpcs1.c.0. = HP_IE;/d
/hpas = 1 <</d
}
/iodone(bp);/{
n
/hpcs1.w = HP_IE;/d
}
s/as = xpaddr->hpas & 0377;/&  if (as) xpaddr->hpas = as;/
# A write of the drive number or of the high address bits waits for the device on a core with a copy of the registers
# (docs/pdp11/core.md, "The core and the PS"), and a read does not. So the driver writes only a new value.
/^xpustart/,/^#define.*exadr/{
s/^\(	*\)\(xpaddr->hpcs2.w = xd->xp_unit;\)/\1if ((xpaddr->hpcs2.w \& 7) != xd->xp_unit)\
\1	\2/
s/^\(	*\)\(xpaddr->hpcs2.c.0. = xd->xp_unit;\)/\1if ((xpaddr->hpcs2.w \& 7) != xd->xp_unit)\
\1	\2/
s/^\(	*\)\(xpaddr->hpbae = bp->b_xmem;\)/\1if (xpaddr->hpbae != bp->b_xmem)\
\1	\2/
}
