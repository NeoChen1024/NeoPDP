# `namei` gives the buffer of the directory back after each entry and maps it again for the next one. These are 4 writes of
# page registers and 2 calls for each entry. The buffer stays mapped, so its address is enough: that is the offset in its
# click, in the page SEG5.
/mapout(bp);.*avoid double mapin/d
s/^\(.*\)((caddr_t)mapin(bp)+ entryoffsetinblock);/\1((caddr_t)SEG5 +/
/(caddr_t)SEG5 +$/a\
\		    ((u_int)bp->b_un.b_addr \& 077) + entryoffsetinblock);
