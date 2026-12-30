/*
 * The work of printf for 2.11BSD (docs/pdp11/libc.md). It has the interface of the file of the system with this name: __pfcom
 * is there if a program uses floating point. The size counts: the programs with overlays have few bytes left.
 */
#include <stdarg.h>
#include <stdio.h>

#include "local.h"

#define SIZE	84		/* of a number, as __pfcom needs it */

/* digits.s: they write before `end` and return the first character */
extern char *__sdec(int high, int low, char *end);
extern char *__sbits(int high, int low, char *end, int mask, int shift, char *digits);
/* sput.s */
extern void __sput(char *text, int count, struct prinfo *p);
extern void __spad(int c, int count, struct prinfo *p);

/* what a character of a conversion is */
#define OTHER	0
#define MINUS	1
#define PLUS	2
#define SPACE	3
#define SHARP	4
#define ZERO	5
#define DIGIT	6
#define STAR	7
#define POINT	8
#define LONG	9
#define IGNORE	10
#define CAPITAL	11	/* D, O and U: with a long */
#define SIGNED	12
#define UNSIGNED 13
#define OCTAL	14
#define HEX	15
#define POINTER	16
#define CHAR	17
#define STRING	18
#define COUNT	19
#define FLOAT	20
#define END	21

/* the hexadecimal digits, also for acvt.c */
char _hextab[] = "0123456789ABCDEF";

static char kind[] = {
	END, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0,
	0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0,
	SPACE, 0, 0, SHARP, 0, 0, 0, 0, 0, 0, STAR, PLUS, 0, MINUS, POINT, 0,
	ZERO, DIGIT, DIGIT, DIGIT, DIGIT, DIGIT, DIGIT, DIGIT,
	DIGIT, DIGIT, 0, 0, 0, 0, 0, 0,
	/* @ A to O */
	0, FLOAT, 0, 0, CAPITAL, FLOAT, FLOAT, FLOAT, 0, 0, 0, 0, IGNORE, 0, 0, CAPITAL,
	/* P to _ */
	0, 0, 0, 0, 0, CAPITAL, 0, 0, HEX, 0, 0, 0, 0, 0, 0, 0,
	/* ` a to o */
	0, FLOAT, 0, CHAR, SIGNED, FLOAT, FLOAT, FLOAT, IGNORE, SIGNED, LONG, 0, LONG, 0, COUNT, OCTAL,
	/* p to DEL */
	POINTER, 0, 0, STRING, IGNORE, UNSIGNED, 0, 0, HEX, 0, IGNORE, 0, 0, 0, 0, 0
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
	int number[SIZE / 2];	/* so that its end is even */

	pri.nwrtn = 0;
	pri.iob = iob;
	pri.app = &ap;
	pri.nallo = SIZE;
	pri.bend = (char *)number + SIZE;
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
small:
	what = c < 0 ? OTHER : kind[c];
	switch (what) {
	case MINUS:
		pri.flags |= FLADJ;
		goto next;
	case PLUS:
		pri.flags |= FPLUS;
		goto next;
	case SPACE:
		pri.flags |= FSPC;
		goto next;
	case SHARP:
		pri.flags |= FALT;
		goto next;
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
	case CAPITAL:
		pri.flags |= MLONG;
		c += 'a' - 'A';
		goto small;
	case LONG:
		pri.flags |= MLONG;
	case IGNORE:
		goto next;

	case POINTER:
		pri.flags |= FALT;
	case SIGNED:
	case UNSIGNED:
	case OCTAL:
	case HEX:
		break;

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
	case END:
		return (pri.nwrtn);
	case CHAR:
		c = va_arg(ap, int);
		goto one;
	default:
		/* also %% */
		width = 0;
one:
		p = (char *)number;
		*p = c;
		end = p + 1;
		goto text;
	}

	/* an integer */
	value.w.low = va_arg(ap, int);
	value.w.high = what == SIGNED && value.w.low < 0 ? -1 : 0;
	if (pri.flags & MLONG) {
		value.w.high = value.w.low;
		value.w.low = va_arg(ap, int);
	}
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
		p = __sbits(value.w.high, value.w.low, end, ~15, -3, c == 'x' ? "0123456789abcdef" : _hextab);
	} else
		p = __sbits(value.w.high, value.w.low, end, ~7, -2, _hextab);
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
