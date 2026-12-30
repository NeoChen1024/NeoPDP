/*
 * The work of printf for 2.11BSD (docs/pdp11/libc.md). It has the interface of the file of the system with this name: __pfcom
 * is there if a program uses floating point. The size counts: a program can be
 * near the limit of its code or of its data.
 */
#include <stdarg.h>
#include <stdio.h>

#include "local.h"

#define SIZE	84		/* of a number, as __pfcom needs it */

/* digits.s: they write before `end` and return the first character */
extern char *__sdec(int high, int low, char *end);
extern char *__sbits(int high, int low, char *end, int mask, int shift, int small);
/* sput.s */
extern void __sput(char *text, int count, struct prinfo *p);
extern void __spad(int c, int count, struct prinfo *p);

/* What a character of a conversion is: a flag of local.h with FLAG, or one of these. */
#define FLAG	0100
#define IGNORE	FLAG
#define OTHER	0
#define ZERO	1
#define DIGIT	2
#define STAR	3
#define POINT	4
#define CHAR	5
#define STRING	6
#define COUNT	7
#define FLOAT	8
#define SIGNED	9	/* from here on an integer */
#define UNSIGNED 10
#define OCTAL	11
#define HEX	12
#define POINTER	13

/* the hexadecimal digits, also for acvt.c */
char _hextab[] = "0123456789ABCDEF";

/* a capital letter is as the small one */
static char kind[] = {
	/* ` a to o */
	0, FLOAT, 0, CHAR, SIGNED, FLOAT, FLOAT, FLOAT,
	IGNORE, SIGNED, FLAG|MLONG, 0, FLAG|MLONG, 0, COUNT, OCTAL,
	/* p to DEL */
	POINTER, 0, 0, STRING, IGNORE, UNSIGNED, 0, 0, HEX, 0, IGNORE, 0, 0, 0, 0, 0,
	/* the space to ? */
	FLAG|FSPC, 0, 0, FLAG|FALT, 0, 0, 0, 0, 0, 0, STAR, FLAG|FPLUS, 0, FLAG|FLADJ, POINT, 0,
	ZERO, DIGIT, DIGIT, DIGIT, DIGIT, DIGIT, DIGIT, DIGIT, DIGIT, DIGIT, 0, 0, 0, 0, 0, 0
};

int
__svfprintf(FILE *iob, const char *fmt, va_list ap)
{
	register char *p;	/* the format, then the text of a conversion */
	register char *end;	/* the end of the text */
	register int c;
	struct prinfo pri;
	int width, zeros, signs, what;
	union {
		long l;
		struct {
			int high, low;
		} w;
	} value;
	char sign[2];
	char number[SIZE];

	pri.nwrtn = 0;
	pri.iob = iob;
	pri.app = &ap;
	pri.nallo = SIZE;
	pri.bend = number + SIZE;
again:
	end = p = (char *)fmt;
	do
		c = *end++;
	while (c && c != '%');
	__sput(p, end - p - 1, &pri);
	if (c == 0)
		return (pri.nwrtn);
	p = end;
	pri.flags = 0;
	width = 0;
	zeros = 0;
	signs = 0;
	pri.ndigit = 1;
next:
	c = *p++;
	fmt = p;
	if (c < ' ') {
		if (c == 0)
			return (pri.nwrtn);
		what = OTHER;
	} else
		what = kind[c & 0100 ? c & 037 : c];
	if (what & FLAG) {
		pri.flags |= what & ~FLAG;
		goto next;
	}
	switch (what) {
	case POINT:
		pri.flags |= NDFND;
		pri.ndigit = 0;
		goto next;
	case ZERO:
		if ((pri.flags & NDFND) == 0) {
			pri.flags |= FZERO;
			goto next;
		}
	case DIGIT:
		c -= '0';
		while (*p >= '0' && *p <= '9')
			c = c * 10 + *p++ - '0';
		goto size;
	case STAR:
		c = va_arg(ap, int);
size:
		if (pri.flags & NDFND) {
			if ((pri.ndigit = c) < 0) {
				/* a negative precision is none */
				pri.ndigit = 1;
				pri.flags &= ~NDFND;
			}
		} else {
			if (c < 0) {
				c = -c;
				pri.flags |= FLADJ;
			}
			width = c;
		}
		goto next;
	case STRING:
		end = p = va_arg(ap, char *);
		if (pri.flags & NDFND) {
			c = pri.ndigit;
			while (--c >= 0 && *end)
				end++;
		} else {
			while (*end++)
				;
			end--;
		}
		goto text;
	case COUNT:
		*va_arg(ap, int *) = pri.nwrtn;
		goto again;
	case FLOAT:
		p = __pfcom(c, &pri);
		end = pri.bend;
		goto prefix;
	case CHAR:
		c = va_arg(ap, int);
		goto one;
	case OTHER:
		/* also %% */
		width = 0;
one:
		p = number;
		*p = c;
		end = p + 1;
		goto text;
	}

	/* an integer. D, O and U are for a long */
	if (c < 'X')
		pri.flags |= MLONG;
	value.w.low = va_arg(ap, int);
	value.w.high = what == SIGNED && value.w.low < 0 ? -1 : 0;
	if (pri.flags & MLONG) {
		value.w.high = value.w.low;
		value.w.low = va_arg(ap, int);
	}
	if (what == POINTER)
		pri.flags |= FALT;
	if (what != SIGNED)
		pri.flags &= ~(FPLUS|FSPC);
	else if (value.w.high < 0) {
		value.l = -value.l;
		pri.flags |= ISNEG;
	}
	end = pri.bend;
	if (what <= UNSIGNED) {
		pri.flags &= ~FALT;
		p = __sdec(value.w.high, value.w.low, end);
	} else if (what == HEX) {
		if ((value.w.high | value.w.low) == 0)
			pri.flags &= ~FALT;
		else if (pri.flags & FALT) {
			pri.flags ^= FALT|CHEX;
			sign[1] = c;
		}
		p = __sbits(value.w.high, value.w.low, end, ~15, -3, c & 040);
	} else
		p = __sbits(value.w.high, value.w.low, end, ~7, -2, 0);
	if (pri.flags & NDFND) {
		pri.flags &= ~FZERO;
		/* 0 with the precision 0 has no digit */
		if (pri.ndigit == 0 && (value.w.high | value.w.low) == 0)
			p = end;
		zeros = pri.ndigit - (end - p);
	}
	if (pri.flags & FALT && zeros <= 0 && (p == end || *p != '0'))
		zeros = 1;
	if (zeros < 0)
		zeros = 0;

prefix:
	c = 0;
	if (pri.flags & CHEX) {
		signs++;
		c = '0';
	} else if (pri.flags & ISNEG)
		c = '-';
	else if (pri.flags & FPLUS)
		c = '+';
	else if (pri.flags & FSPC)
		c = ' ';
	if (c) {
		signs++;
		*sign = c;
	}

text:
	c = end - p;
	if ((width -= c + signs + zeros) > 0 && (pri.flags & FLADJ) == 0) {
		if (pri.flags & FZERO)
			zeros += width;
		else
			__spad(' ', width, &pri);
		width = 0;
	}
	if (signs)
		__sput(sign, signs, &pri);
	if (zeros)
		__spad('0', zeros, &pri);
	__sput(p, c, &pri);
	if (width > 0)
		__spad(' ', width, &pri);
	goto again;
}
