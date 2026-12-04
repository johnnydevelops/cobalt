#include <string.h>
#include <strings.h>
#include <stdlib.h>
#include <ctype.h>
#include <errno.h>

void *memchr(const void *s, int c, size_t n) {
    const unsigned char *p = s;
    for (; n; n--, p++) if (*p == (unsigned char)c) return (void *)p;
    return 0;
}
void *memrchr(const void *s, int c, size_t n) {
    const unsigned char *p = (const unsigned char *)s + n;
    while (n--) if (*--p == (unsigned char)c) return (void *)p;
    return 0;
}
void *mempcpy(void *d, const void *s, size_t n) { return (char *)memcpy(d, s, n) + n; }
void *memccpy(void *restrict d, const void *restrict s, int c, size_t n) {
    unsigned char *dp = d; const unsigned char *sp = s;
    for (; n; n--) { if ((*dp++ = *sp++) == (unsigned char)c) return dp; }
    return 0;
}
void *memmem(const void *h, size_t hl, const void *n, size_t nl) {
    if (!nl) return (void *)h;
    const unsigned char *hp = h;
    for (size_t i = 0; i + nl <= hl; i++) if (hp[i] == *(const unsigned char *)n && !memcmp(hp + i, n, nl)) return (void *)(hp + i);
    return 0;
}
char *strcpy(char *restrict d, const char *restrict s) { char *r = d; while ((*d++ = *s++)); return r; }
char *stpcpy(char *restrict d, const char *restrict s) { while ((*d = *s++)) d++; return d; }
char *strncpy(char *restrict d, const char *restrict s, size_t n) {
    size_t i = 0;
    for (; i < n && s[i]; i++) d[i] = s[i];
    for (; i < n; i++) d[i] = 0;
    return d;
}
char *stpncpy(char *restrict d, const char *restrict s, size_t n) {
    size_t i = 0;
    for (; i < n && s[i]; i++) d[i] = s[i];
    char *r = d + i;
    for (; i < n; i++) d[i] = 0;
    return r;
}
char *strcat(char *restrict d, const char *restrict s) { strcpy(d + strlen(d), s); return d; }
char *strncat(char *restrict d, const char *restrict s, size_t n) {
    char *p = d + strlen(d);
    while (n-- && *s) *p++ = *s++;
    *p = 0;
    return d;
}
size_t strlcpy(char *d, const char *s, size_t n) {
    size_t l = strlen(s);
    if (n) { size_t k = l < n - 1 ? l : n - 1; memcpy(d, s, k); d[k] = 0; }
    return l;
}
size_t strlcat(char *d, const char *s, size_t n) {
    size_t dl = strnlen(d, n);
    if (dl == n) return n + strlen(s);
    return dl + strlcpy(d + dl, s, n - dl);
}
int strcmp(const char *a, const char *b) {
    while (*a && *a == *b) { a++; b++; }
    return *(const unsigned char *)a - *(const unsigned char *)b;
}
int strncmp(const char *a, const char *b, size_t n) {
    for (; n; n--, a++, b++) {
        if (*a != *b) return *(const unsigned char *)a - *(const unsigned char *)b;
        if (!*a) return 0;
    }
    return 0;
}
int strcasecmp(const char *a, const char *b) {
    for (;; a++, b++) {
        int x = tolower((unsigned char)*a), y = tolower((unsigned char)*b);
        if (x != y || !x) return x - y;
    }
}
int strncasecmp(const char *a, const char *b, size_t n) {
    for (; n; n--, a++, b++) {
        int x = tolower((unsigned char)*a), y = tolower((unsigned char)*b);
        if (x != y || !x) return x - y;
    }
    return 0;
}
int strcoll(const char *a, const char *b) { return strcmp(a, b); }
size_t strxfrm(char *restrict d, const char *restrict s, size_t n) {
    size_t l = strlen(s);
    if (n > l) strcpy(d, s);
    return l;
}
char *strchr(const char *s, int c) {
    for (;; s++) { if (*s == (char)c) return (char *)s; if (!*s) return 0; }
}
char *strchrnul(const char *s, int c) {
    while (*s && *s != (char)c) s++;
    return (char *)s;
}
char *strrchr(const char *s, int c) {
    const char *r = 0;
    for (;; s++) { if (*s == (char)c) r = s; if (!*s) return (char *)r; }
}
char *index(const char *s, int c) { return strchr(s, c); }
char *rindex(const char *s, int c) { return strrchr(s, c); }
size_t strspn(const char *s, const char *a) {
    size_t n = 0;
    while (s[n] && strchr(a, s[n])) n++;
    return n;
}
size_t strcspn(const char *s, const char *r) {
    size_t n = 0;
    while (s[n] && !strchr(r, s[n])) n++;
    return n;
}
char *strpbrk(const char *s, const char *a) {
    s += strcspn(s, a);
    return *s ? (char *)s : 0;
}
char *strstr(const char *h, const char *n) {
    size_t nl = strlen(n);
    if (!nl) return (char *)h;
    for (; *h; h++) if (*h == *n && !strncmp(h, n, nl)) return (char *)h;
    return 0;
}
char *strcasestr(const char *h, const char *n) {
    size_t nl = strlen(n);
    for (; *h; h++) if (!strncasecmp(h, n, nl)) return (char *)h;
    return nl ? 0 : (char *)h;
}
char *strtok_r(char *restrict s, const char *restrict sep, char **restrict save) {
    if (!s && !(s = *save)) return 0;
    s += strspn(s, sep);
    if (!*s) return *save = 0;
    char *e = s + strcspn(s, sep);
    if (*e) *e++ = 0; else e = 0;
    *save = e;
    return s;
}
char *strtok(char *restrict s, const char *restrict sep) {
    static char *save;
    return strtok_r(s, sep, &save);
}
char *strsep(char **sp, const char *sep) {
    char *s = *sp;
    if (!s) return 0;
    char *e = s + strcspn(s, sep);
    if (*e) *e++ = 0; else e = 0;
    *sp = e;
    return s;
}
size_t strnlen(const char *s, size_t n) {
    size_t i = 0;
    while (i < n && s[i]) i++;
    return i;
}
char *strdup(const char *s) {
    size_t l = strlen(s) + 1;
    char *d = malloc(l);
    return d ? memcpy(d, s, l) : 0;
}
char *strndup(const char *s, size_t n) {
    size_t l = strnlen(s, n);
    char *d = malloc(l + 1);
    if (!d) return 0;
    memcpy(d, s, l);
    d[l] = 0;
    return d;
}
void bcopy(const void *s, void *d, size_t n) { memmove(d, s, n); }
void bzero(void *d, size_t n) { memset(d, 0, n); }
int ffs(int i) { return i ? __builtin_ctz((unsigned)i) + 1 : 0; }

char *strerror(int e) {
    switch (e) {
    case 0: return "Success";
    case EPERM: return "Operation not permitted";
    case ENOENT: return "No such file or directory";
    case EIO: return "I/O error";
    case EBADF: return "Bad file descriptor";
    case ENOMEM: return "Out of memory";
    case EACCES: return "Permission denied";
    case EEXIST: return "File exists";
    case EINVAL: return "Invalid argument";
    case ENOSPC: return "No space left on device";
    case EDOM: return "Domain error";
    case ERANGE: return "Result not representable";
    case ENOSYS: return "Function not implemented";
    case ENOTSUP: return "Not supported";
    default: return "Unknown error";
    }
}
int strerror_r(int e, char *buf, size_t n) { strlcpy(buf, strerror(e), n); return 0; }
char *strsignal(int s) { (void)s; return "Signal"; }
