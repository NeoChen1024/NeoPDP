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
