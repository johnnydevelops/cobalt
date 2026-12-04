#ifndef _STDLIB_H
#define _STDLIB_H
#include <_cobalt_defs.h>
#define __need_size_t
#define __need_wchar_t
#define __need_NULL
#include <stddef.h>
_COBALT_BEGIN
#define EXIT_SUCCESS 0
#define EXIT_FAILURE 1
#define RAND_MAX 0x7fffffff
#define MB_CUR_MAX 1
typedef struct { int quot, rem; } div_t;
typedef struct { long quot, rem; } ldiv_t;
typedef struct { long long quot, rem; } lldiv_t;
void *malloc(size_t);
void *calloc(size_t, size_t);
void *realloc(void *, size_t);
void *reallocarray(void *, size_t, size_t);
void free(void *);
void *aligned_alloc(size_t, size_t);
size_t malloc_usable_size(void *);
#ifndef alloca
#define alloca(n) __builtin_alloca(n)
#endif
int posix_memalign(void **, size_t, size_t);
_COBALT_NORETURN void abort(void) _COBALT_NOEXCEPT;
_COBALT_NORETURN void exit(int);
_COBALT_NORETURN void _Exit(int);
_COBALT_NORETURN void quick_exit(int);
int atexit(void (*)(void));
int at_quick_exit(void (*)(void));
char *getenv(const char *);
int setenv(const char *, const char *, int);
int unsetenv(const char *);
int system(const char *);
int atoi(const char *);
long atol(const char *);
long long atoll(const char *);
double atof(const char *);
long strtol(const char *__restrict, char **__restrict, int);
unsigned long strtoul(const char *__restrict, char **__restrict, int);
long long strtoll(const char *__restrict, char **__restrict, int);
unsigned long long strtoull(const char *__restrict, char **__restrict, int);
double strtod(const char *__restrict, char **__restrict);
float strtof(const char *__restrict, char **__restrict);
long double strtold(const char *__restrict, char **__restrict);
int abs(int);
long labs(long);
long long llabs(long long);
div_t div(int, int);
ldiv_t ldiv(long, long);
lldiv_t lldiv(long long, long long);
int rand(void);
void srand(unsigned);
long random(void);
void srandom(unsigned);
void qsort(void *, size_t, size_t, int (*)(const void *, const void *));
void *bsearch(const void *, const void *, size_t, size_t, int (*)(const void *, const void *));
int mblen(const char *, size_t);
int mbtowc(wchar_t *__restrict, const char *__restrict, size_t);
int wctomb(char *, wchar_t);
size_t mbstowcs(wchar_t *__restrict, const char *__restrict, size_t);
size_t wcstombs(char *__restrict, const wchar_t *__restrict, size_t);
char *realpath(const char *__restrict, char *__restrict);
typedef struct __cobalt_locale *locale_t;
static inline double strtod_l(const char *__restrict s, char **__restrict e, locale_t l) { (void)l; return strtod(s, e); }
static inline float strtof_l(const char *__restrict s, char **__restrict e, locale_t l) { (void)l; return strtof(s, e); }
static inline long double strtold_l(const char *__restrict s, char **__restrict e, locale_t l) { (void)l; return strtold(s, e); }
static inline long long strtoll_l(const char *__restrict s, char **__restrict e, int b, locale_t l) { (void)l; return strtoll(s, e, b); }
static inline unsigned long long strtoull_l(const char *__restrict s, char **__restrict e, int b, locale_t l) { (void)l; return strtoull(s, e, b); }
int mkstemp(char *);
_COBALT_END
#endif
