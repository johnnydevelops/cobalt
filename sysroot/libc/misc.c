#include "internal.h"
#include <errno.h>
#include <locale.h>
#include <signal.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>
#include <unistd.h>
#include <limits.h>

int errno;

/* ---- locale: "C" only ---- */
static struct lconv c_lconv = {".", "", "", "", "", "", "", "", "", "", CHAR_MAX, CHAR_MAX, CHAR_MAX, CHAR_MAX, CHAR_MAX, CHAR_MAX, CHAR_MAX, CHAR_MAX, CHAR_MAX, CHAR_MAX, CHAR_MAX, CHAR_MAX, CHAR_MAX, CHAR_MAX};
char *setlocale(int cat, const char *name) {
    (void)cat;
    if (!name || !*name || !strcmp(name, "C") || !strcmp(name, "POSIX")) return "C";
    return 0;
}
struct lconv *localeconv(void) { return &c_lconv; }
/* the one locale object: any request yields the "C" locale */
static int c_locale_obj;
locale_t newlocale(int mask, const char *name, locale_t base) {
    (void)mask; (void)base;
    if (name && *name && strcmp(name, "C") && strcmp(name, "POSIX")) { errno = ENOENT; return 0; }
    return (locale_t)&c_locale_obj;
}
locale_t duplocale(locale_t l) { return l; }
void freelocale(locale_t l) { (void)l; }
locale_t uselocale(locale_t l) { (void)l; return (locale_t)&c_locale_obj; }

/* ---- signals: raise runs the handler; nothing is delivered asynchronously ---- */
static sighandler_t handlers[32];
sighandler_t signal(int sig, sighandler_t h) {
    if (sig <= 0 || sig >= 32) { errno = EINVAL; return SIG_ERR; }
    sighandler_t old = handlers[sig];
    handlers[sig] = h;
    return old;
}
int raise(int sig) {
    if (sig <= 0 || sig >= 32) { errno = EINVAL; return -1; }
    sighandler_t h = handlers[sig];
    if (h == SIG_IGN) return 0;
    if (h == SIG_DFL) {
        if (sig == SIGABRT) abort();
        fprintf(stderr, "signal %d\n", sig);
        exit(128 + sig);
    }
    h(sig);
    return 0;
}

/* ---- assert ---- */
_Noreturn void __assert_fail(const char *expr, const char *file, int line, const char *func) {
    fprintf(stderr, "%s:%d: %s: Assertion `%s' failed.\n", file, line, func, expr);
    fflush(stderr);
    abort();
}

/* ---- POSIX odds and ends ---- */
ssize_t write(int fd, const void *p, size_t n) {
    if (fd == 1 || fd == 2) { __cobalt_write(fd, p, (int)n); return (ssize_t)n; }
    errno = EBADF;
    return -1;
}
ssize_t read(int fd, void *p, size_t n) { (void)fd; (void)p; (void)n; return 0; }
int close(int fd) { (void)fd; return 0; }
int isatty(int fd) { return fd == 1 || fd == 2; }
unsigned sleep(unsigned s) { (void)s; return 0; }
int usleep(unsigned us) { (void)us; return 0; }
pid_t getpid(void) { return 1; }
int access(const char *p, int m) {
    (void)m;
    FILE *f = fopen(p, "r");
    if (!f) return -1;
    fclose(f);
    return 0;
}
char *getcwd(char *b, size_t n) {
    if (!b) return strdup("/");
    if (n < 2) { errno = ERANGE; return 0; }
    return strcpy(b, "/");
}
int unlink(const char *p) { return remove(p); }
long sysconf(int n) { (void)n; return -1; }
int mkstemp(char *t) { (void)t; errno = ENOSYS; return -1; }

/* ---- thread-specific data (one thread: a table of values) ---- */
#include <pthread.h>
static const void *tls_values[64];
static int tls_used[64];
int pthread_key_create(pthread_key_t *k, void (*d)(void *)) {
    (void)d;
    for (unsigned i = 0; i < 64; i++)
        if (!tls_used[i]) { tls_used[i] = 1; tls_values[i] = 0; *k = i; return 0; }
    return EAGAIN;
}
int pthread_key_delete(pthread_key_t k) { if (k < 64) tls_used[k] = 0; return 0; }
void *pthread_getspecific(pthread_key_t k) { return k < 64 ? (void *)tls_values[k] : 0; }
int pthread_setspecific(pthread_key_t k, const void *v) { if (k >= 64) return EINVAL; tls_values[k] = v; return 0; }
