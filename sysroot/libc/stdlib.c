#include "internal.h"
#include <stdlib.h>
#include <string.h>
#include <ctype.h>
#include <errno.h>
#include <limits.h>
#include <stdint.h>
#include <inttypes.h>
#include <math.h>
#include <wchar.h>

/* ---- integer parsing ---- */
static unsigned long long parse_ull(const char *s, char **end, int base, int *neg, int *overflow) {
    const char *p = s;
    while (isspace((unsigned char)*p)) p++;
    *neg = 0;
    if (*p == '+' || *p == '-') *neg = *p++ == '-';
    if ((base == 0 || base == 16) && p[0] == '0' && (p[1] | 32) == 'x' && isxdigit((unsigned char)p[2])) { p += 2; base = 16; }
    else if (base == 0 && p[0] == '0') base = 8;
    else if (base == 0) base = 10;
    unsigned long long v = 0;
    int any = 0;
    *overflow = 0;
    for (;; p++) {
        int c = (unsigned char)*p, d;
        if (isdigit(c)) d = c - '0';
        else if (isalpha(c)) d = (c | 32) - 'a' + 10;
        else break;
        if (d >= base) break;
        any = 1;
        if (v > (ULLONG_MAX - (unsigned)d) / (unsigned)base) *overflow = 1;
        else v = v * (unsigned)base + (unsigned)d;
    }
    if (end) *end = (char *)(any ? p : s);
    return v;
}
static long long to_signed(const char *s, char **end, int base, long long lo, long long hi) {
    int neg, of;
    unsigned long long v = parse_ull(s, end, base, &neg, &of);
    if (of || (!neg && v > (unsigned long long)hi) || (neg && v > (unsigned long long)hi + 1)) { errno = ERANGE; return neg ? lo : hi; }
    return neg ? (long long)(0ull - v) : (long long)v;
}
static unsigned long long to_unsigned(const char *s, char **end, int base, unsigned long long hi) {
    int neg, of;
    unsigned long long v = parse_ull(s, end, base, &neg, &of);
    if (of || v > hi) { errno = ERANGE; return hi; }
    return neg ? (hi & (0ull - v)) : v;
}
long strtol(const char *restrict s, char **restrict e, int b) { return (long)to_signed(s, e, b, LONG_MIN, LONG_MAX); }
long long strtoll(const char *restrict s, char **restrict e, int b) { return to_signed(s, e, b, LLONG_MIN, LLONG_MAX); }
unsigned long strtoul(const char *restrict s, char **restrict e, int b) { return (unsigned long)to_unsigned(s, e, b, ULONG_MAX); }
unsigned long long strtoull(const char *restrict s, char **restrict e, int b) { return to_unsigned(s, e, b, ULLONG_MAX); }
intmax_t strtoimax(const char *restrict s, char **restrict e, int b) { return strtoll(s, e, b); }
uintmax_t strtoumax(const char *restrict s, char **restrict e, int b) { return strtoull(s, e, b); }
int atoi(const char *s) { return (int)strtol(s, 0, 10); }
long atol(const char *s) { return strtol(s, 0, 10); }
long long atoll(const char *s) { return strtoll(s, 0, 10); }

/* ---- floating-point parsing ---- */
double strtod(const char *restrict s, char **restrict end) {
    const char *p = s;
    while (isspace((unsigned char)*p)) p++;
    const char *start = p;
    int neg = 0;
    if (*p == '+' || *p == '-') neg = *p++ == '-';
    if (!strncasecmp(p, "inf", 3)) {
        p += 3;
        if (!strncasecmp(p, "inity", 5)) p += 5;
        if (end) *end = (char *)p;
        return neg ? -HUGE_VAL : HUGE_VAL;
    }
    if (!strncasecmp(p, "nan", 3)) {
        p += 3;
        if (*p == '(') { const char *q = p + 1; while (isalnum((unsigned char)*q) || *q == '_') q++; if (*q == ')') p = q + 1; }
        if (end) *end = (char *)p;
        return neg ? -NAN : NAN;
    }
    if (p[0] == '0' && (p[1] | 32) == 'x') {
        /* hexadecimal float: mantissa digits, optional binary exponent */
        const char *q = p + 2;
        double m = 0; int exp = 0, any = 0, dot = 0;
        for (;; q++) {
            int c = (unsigned char)*q;
            if (c == '.' && !dot) { dot = 1; continue; }
            if (!isxdigit(c)) break;
            int d = isdigit(c) ? c - '0' : (c | 32) - 'a' + 10;
            m = m * 16 + d; any = 1;
            if (dot) exp -= 4;
        }
        if (!any) { if (end) *end = (char *)(p + 1); return neg ? -0.0 : 0.0; }
        if ((*q | 32) == 'p') {
            const char *r = q + 1; int eneg = 0, e = 0, eany = 0;
            if (*r == '+' || *r == '-') eneg = *r++ == '-';
            while (isdigit((unsigned char)*r)) { if (e < 100000) e = e * 10 + (*r - '0'); r++; eany = 1; }
            if (eany) { q = r; exp += eneg ? -e : e; }
        }
        if (end) *end = (char *)q;
        double v = ldexp(m, exp);
        return neg ? -v : v;
    }
    const char *q = p;
    int digits = 0;
    while (isdigit((unsigned char)*q)) { q++; digits++; }
    if (*q == '.') { q++; while (isdigit((unsigned char)*q)) { q++; digits++; } }
    if (!digits) { if (end) *end = (char *)s; return 0; }
    if ((*q | 32) == 'e') {
        const char *r = q + 1;
        if (*r == '+' || *r == '-') r++;
        if (isdigit((unsigned char)*r)) { while (isdigit((unsigned char)*r)) r++; q = r; }
    }
    if (end) *end = (char *)q;
    double v = __cobalt_parse_double(start, (int)(q - start));
    if (v == HUGE_VAL || v == -HUGE_VAL) errno = ERANGE;
    return v;
}
float strtof(const char *restrict s, char **restrict e) { return (float)strtod(s, e); }
long double strtold(const char *restrict s, char **restrict e) { return strtod(s, e); }
double atof(const char *s) { return strtod(s, 0); }

/* ---- arithmetic ---- */
int abs(int x) { return x < 0 ? -x : x; }
long labs(long x) { return x < 0 ? -x : x; }
long long llabs(long long x) { return x < 0 ? -x : x; }
intmax_t imaxabs(intmax_t x) { return x < 0 ? -x : x; }
div_t div(int a, int b) { return (div_t){a / b, a % b}; }
ldiv_t ldiv(long a, long b) { return (ldiv_t){a / b, a % b}; }
lldiv_t lldiv(long long a, long long b) { return (lldiv_t){a / b, a % b}; }
imaxdiv_t imaxdiv(intmax_t a, intmax_t b) { return (imaxdiv_t){a / b, a % b}; }

/* ---- random numbers: the same sequence as glibc's rand() (TYPE_3 additive generator) ---- */
static int32_t rtab[34];
static int rpos = -1;
static void rand_seed(unsigned seed) {
    if (seed == 0) seed = 1;
    int32_t r[344];
    r[0] = (int32_t)seed;
    for (int i = 1; i < 31; i++) {
        long long w = (16807LL * r[i - 1]) % 2147483647;
        if (w < 0) w += 2147483647;
        r[i] = (int32_t)w;
    }
    for (int i = 31; i < 34; i++) r[i] = r[i - 31];
    for (int i = 34; i < 344; i++) r[i] = (int32_t)((uint32_t)r[i - 31] + (uint32_t)r[i - 3]);
    for (int i = 0; i < 34; i++) rtab[i] = r[310 + i];
    rpos = 0;
}
void srand(unsigned seed) { rand_seed(seed); }
int rand(void) {
    if (rpos < 0) rand_seed(1);
    int32_t v = (int32_t)((uint32_t)rtab[(rpos + 34 - 31) % 34] + (uint32_t)rtab[(rpos + 34 - 3) % 34]);
    rtab[rpos] = v;
    rpos = (rpos + 1) % 34;
    return (int)((uint32_t)v >> 1);
}
long random(void) { return rand(); }
void srandom(unsigned s) { srand(s); }

/* ---- sorting: stable merge sort, like glibc's qsort ----
 * Element moves are plain loads and stores for 4- and 8-byte elements (the common cases):
 * the halves are sorted from `d` into `s` and merged back into `d` (both start out holding
 * the same elements), so no merge needs a copy back. Runs of up to 12 elements use
 * insertion sort, and already ordered halves skip the merge. */
typedef int (*cmp_fn)(const void *, const void *);
#define MSORT_TYPED(T, NAME)                                                                   \
    static void NAME##_rec(T *d, T *s, size_t n, cmp_fn cmp) {                                 \
        if (n <= 12) {                                                                         \
            for (T *p = d + 1; p < d + n; p++) {                                               \
                T x = *p, *q = p;                                                              \
                while (q > d && cmp(q - 1, &x) > 0) { *q = q[-1]; q--; }                       \
                *q = x;                                                                        \
            }                                                                                  \
            return;                                                                            \
        }                                                                                      \
        size_t n1 = n / 2;                                                                     \
        NAME##_rec(s, d, n1, cmp);                                                             \
        NAME##_rec(s + n1, d + n1, n - n1, cmp);                                               \
        size_t i = 0, j = n1, k = 0;                                                           \
        if (cmp(&s[n1 - 1], &s[n1]) <= 0) {                                                    \
            for (; k < n; k++) d[k] = s[k];                                                    \
            return;                                                                            \
        }                                                                                      \
        for (;;) {                                                                             \
            if (cmp(&s[i], &s[j]) <= 0) {                                                      \
                d[k++] = s[i++];                                                               \
                if (i == n1) break;                                                            \
            } else {                                                                           \
                d[k++] = s[j++];                                                               \
                if (j == n) break;                                                             \
            }                                                                                  \
        }                                                                                      \
        while (i < n1) d[k++] = s[i++];                                                        \
        while (j < n) d[k++] = s[j++];                                                         \
    }                                                                                          \
    static void NAME(T *b, size_t n, cmp_fn cmp, T *t) {                                       \
        for (size_t k = 0; k < n; k++) t[k] = b[k];                                            \
        NAME##_rec(b, t, n, cmp);                                                              \
    }
MSORT_TYPED(uint32_t, msort4)
MSORT_TYPED(uint64_t, msort8)
static void msort(char *b, size_t n, size_t sz, cmp_fn cmp, char *tmp) {
    if (n <= 1) return;
    size_t n1 = n / 2, n2 = n - n1;
    char *b2 = b + n1 * sz;
    msort(b, n1, sz, cmp, tmp);
    msort(b2, n2, sz, cmp, tmp);
    if (cmp(b2 - sz, b2) <= 0) return;
    char *t = tmp, *p1 = b, *p2 = b2;
    while (n1 && n2) {
        if (cmp(p1, p2) <= 0) { memcpy(t, p1, sz); p1 += sz; n1--; }
        else { memcpy(t, p2, sz); p2 += sz; n2--; }
        t += sz;
    }
    if (n1) memcpy(t, p1, n1 * sz);
    memcpy(b, tmp, (n - n2) * sz);
}
void qsort(void *base, size_t n, size_t sz, int (*cmp)(const void *, const void *)) {
    if (n <= 1 || !sz) return;
    char *tmp = malloc(n * sz);
    if (tmp) {
        if (sz == 4 && ((uintptr_t)base & 3) == 0) msort4(base, n, cmp, (uint32_t *)tmp);
        else if (sz == 8 && ((uintptr_t)base & 7) == 0) msort8(base, n, cmp, (uint64_t *)tmp);
        else msort(base, n, sz, cmp, tmp);
        free(tmp);
        return;
    }
    /* out of memory: insertion sort */
    char *b = base;
    char t[256];
    for (size_t i = 1; i < n; i++)
        for (size_t j = i; j > 0 && cmp(b + (j - 1) * sz, b + j * sz) > 0; j--)
            for (size_t k = 0; k < sz; k += sizeof t) {
                size_t m = sz - k < sizeof t ? sz - k : sizeof t;
                memcpy(t, b + (j - 1) * sz + k, m);
                memcpy(b + (j - 1) * sz + k, b + j * sz + k, m);
                memcpy(b + j * sz + k, t, m);
            }
}
void *bsearch(const void *key, const void *base, size_t n, size_t sz, int (*cmp)(const void *, const void *)) {
    const char *b = base;
    while (n) {
        const char *mid = b + (n / 2) * sz;
        int c = cmp(key, mid);
        if (!c) return (void *)mid;
        if (c > 0) { b = mid + sz; n -= n / 2 + 1; } else n /= 2;
    }
    return 0;
}
void *reallocarray(void *p, size_t n, size_t sz) {
    if (sz && n > (size_t)-1 / sz) { errno = ENOMEM; return 0; }
    return realloc(p, n * sz);
}

/* ---- process ---- */
static void (*handlers[32])(void);
static int nhandlers;
int atexit(void (*f)(void)) {
    if (nhandlers == 32) return -1;
    handlers[nhandlers++] = f;
    return 0;
}
int at_quick_exit(void (*f)(void)) { return atexit(f); }
void __cxa_finalize(void *dso);
void __cobalt_run_atexit(void) {
    while (nhandlers) handlers[--nhandlers]();
    __cxa_finalize(0);
}
_Noreturn void __cobalt_exit(int code) LUAU_IMPORT("rt_exit");
_Noreturn void exit(int code) {
    __cobalt_run_atexit();
    __cobalt_exit(code);
}
_Noreturn void quick_exit(int code) { exit(code); }
_Noreturn void _Exit(int code) { __cobalt_exit(code); }
char *getenv(const char *n) { (void)n; return 0; }
int setenv(const char *n, const char *v, int o) { (void)n; (void)v; (void)o; errno = ENOSYS; return -1; }
int unsetenv(const char *n) { (void)n; return 0; }
int system(const char *c) { return c ? -1 : 0; }
char *realpath(const char *restrict p, char *restrict r) {
    if (!r) return strdup(p);
    return strcpy(r, p);
}

/* ---- multibyte: UTF-8 ---- */
int mbtowc(wchar_t *restrict w, const char *restrict s, size_t n) {
    if (!s) return 0;
    if (!n) return -1;
    unsigned char c = (unsigned char)*s;
    if (c < 0x80) { if (w) *w = c; return c ? 1 : 0; }
    int len = c >= 0xf0 ? 4 : c >= 0xe0 ? 3 : c >= 0xc0 ? 2 : 0;
    if (!len || (size_t)len > n) { errno = EILSEQ; return -1; }
    wchar_t v = c & (0x3f >> (len - 1));
    for (int i = 1; i < len; i++) {
        unsigned char d = (unsigned char)s[i];
        if ((d & 0xc0) != 0x80) { errno = EILSEQ; return -1; }
        v = (v << 6) | (d & 0x3f);
    }
    if (w) *w = v;
    return len;
}
int mblen(const char *s, size_t n) { return mbtowc(0, s, n); }
int wctomb(char *s, wchar_t w) {
    if (!s) return 0;
    unsigned u = (unsigned)w;
    if (u < 0x80) { s[0] = (char)u; return 1; }
    if (u < 0x800) { s[0] = (char)(0xc0 | (u >> 6)); s[1] = (char)(0x80 | (u & 0x3f)); return 2; }
    if (u < 0x10000) { s[0] = (char)(0xe0 | (u >> 12)); s[1] = (char)(0x80 | ((u >> 6) & 0x3f)); s[2] = (char)(0x80 | (u & 0x3f)); return 3; }
    if (u < 0x110000) { s[0] = (char)(0xf0 | (u >> 18)); s[1] = (char)(0x80 | ((u >> 12) & 0x3f)); s[2] = (char)(0x80 | ((u >> 6) & 0x3f)); s[3] = (char)(0x80 | (u & 0x3f)); return 4; }
    errno = EILSEQ;
    return -1;
}
size_t mbstowcs(wchar_t *restrict d, const char *restrict s, size_t n) {
    size_t i = 0;
    while (!d || i < n) {
        wchar_t w;
        int k = mbtowc(&w, s, 4);
        if (k < 0) return (size_t)-1;
        if (d) d[i] = w;
        if (!k) return i;
        s += k; i++;
    }
    return i;
}
size_t wcstombs(char *restrict d, const wchar_t *restrict s, size_t n) {
    size_t i = 0;
    char buf[4];
    for (;; s++) {
        int k = wctomb(buf, *s);
        if (k < 0) return (size_t)-1;
        if (d && i + (size_t)k > n) return i;
        if (d) memcpy(d + i, buf, (size_t)k);
        if (!*s) return i;
        i += (size_t)k;
    }
}
size_t mbrtowc(wchar_t *restrict w, const char *restrict s, size_t n, mbstate_t *restrict st) {
    (void)st;
    if (!s) return 0;
    int k = mbtowc(w, s, n);
    return k < 0 ? (size_t)-1 : (size_t)k;
}
size_t wcrtomb(char *restrict s, wchar_t w, mbstate_t *restrict st) {
    (void)st;
    char buf[4];
    int k = wctomb(s ? s : buf, w);
    return k < 0 ? (size_t)-1 : (size_t)k;
}
int mbsinit(const mbstate_t *s) { (void)s; return 1; }
size_t wcslen(const wchar_t *s) { size_t n = 0; while (s[n]) n++; return n; }
int wcscmp(const wchar_t *a, const wchar_t *b) { while (*a && *a == *b) { a++; b++; } return *a < *b ? -1 : *a > *b; }
wchar_t *wcscpy(wchar_t *restrict d, const wchar_t *restrict s) { wchar_t *r = d; while ((*d++ = *s++)); return r; }

/* ---- C++ ABI support: static destructors, pure virtual calls ---- */
void *__dso_handle = &__dso_handle;
struct dtor { void (*f)(void *); void *arg; };
static struct dtor *dtors;
static int ndtors, capdtors;
int __cxa_atexit(void (*f)(void *), void *arg, void *dso) {
    (void)dso;
    if (ndtors == capdtors) {
        int nc = capdtors ? capdtors * 2 : 16;
        struct dtor *n = realloc(dtors, (size_t)nc * sizeof *n);
        if (!n) return -1;
        dtors = n; capdtors = nc;
    }
    dtors[ndtors].f = f;
    dtors[ndtors].arg = arg;
    ndtors++;
    return 0;
}
void __cxa_finalize(void *dso) {
    (void)dso;
    while (ndtors) { ndtors--; dtors[ndtors].f(dtors[ndtors].arg); }
}
_Noreturn void __cxa_pure_virtual(void) {
    __cobalt_write(2, "pure virtual method called\n", 27);
    abort();
}

/* usable size of a heap block: the runtime keeps (alignment, total size) just below it */
size_t __cobalt_usable(void *p) LUAU_IMPORT("function(p) return buffer.readu32(MEM, p - 4) - buffer.readu32(MEM, p - 8) end");
size_t malloc_usable_size(void *p) { return p ? __cobalt_usable(p) : 0; }
