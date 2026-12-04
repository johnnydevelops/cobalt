#ifndef _CTYPE_H
#define _CTYPE_H
#include <_cobalt_defs.h>
_COBALT_BEGIN
int isalnum(int); int isalpha(int); int isblank(int); int iscntrl(int); int isdigit(int); int isgraph(int);
int islower(int); int isprint(int); int ispunct(int); int isspace(int); int isupper(int); int isxdigit(int);
int isascii(int); int tolower(int); int toupper(int); int toascii(int);
typedef struct __cobalt_locale *locale_t;
#define _COBALT_CTYPE_L(f) static inline int f##_l(int c, locale_t l) { (void)l; return f(c); }
_COBALT_CTYPE_L(isalnum) _COBALT_CTYPE_L(isalpha) _COBALT_CTYPE_L(isblank) _COBALT_CTYPE_L(iscntrl)
_COBALT_CTYPE_L(isdigit) _COBALT_CTYPE_L(isgraph) _COBALT_CTYPE_L(islower) _COBALT_CTYPE_L(isprint)
_COBALT_CTYPE_L(ispunct) _COBALT_CTYPE_L(isspace) _COBALT_CTYPE_L(isupper) _COBALT_CTYPE_L(isxdigit)
_COBALT_CTYPE_L(tolower) _COBALT_CTYPE_L(toupper)
_COBALT_END
#endif
