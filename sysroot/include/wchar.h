#ifndef _WCHAR_H
#define _WCHAR_H
#include <_cobalt_defs.h>
#define __need_size_t
#define __need_wchar_t
#define __need_wint_t
#define __need_NULL
#include <stddef.h>
_COBALT_BEGIN
typedef struct { unsigned state; } mbstate_t;
#define WEOF ((wint_t)-1)
size_t wcslen(const wchar_t *);
int wcscmp(const wchar_t *, const wchar_t *);
wchar_t *wcscpy(wchar_t *__restrict, const wchar_t *__restrict);
size_t mbrtowc(wchar_t *__restrict, const char *__restrict, size_t, mbstate_t *__restrict);
size_t wcrtomb(char *__restrict, wchar_t, mbstate_t *__restrict);
int mbsinit(const mbstate_t *);
_COBALT_END
#endif
