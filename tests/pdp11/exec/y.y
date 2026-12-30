%token N
%left '+'
%left '*'
%%
s: e '\n' { printf("%d\n", $1); };
e: e '+' e { $$ = $1 + $3; } | e '*' e { $$ = $1 * $3; } | N;
%%
#include <stdio.h>
yylex() { int c = getchar(); if (c >= 48 && c <= 57) { yylval = c - 48; return N; } return c < 0 ? 0 : c; }
yyerror(s) char *s; { printf("%s\n", s); }
main() { exit(yyparse()); }
