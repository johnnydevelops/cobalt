#include "internal.h"
#include <stdio.h>
#include <stdlib.h>
#include <string.h>
#include <ctype.h>
#include <errno.h>
#include <stdint.h>
#include <math.h>

static struct _cobalt_file f_in = {0, 0, 0, -1}, f_out = {1, 0, 0, -1}, f_err = {2, 0, 0, -1};
FILE *const stdin = &f_in;
FILE *const stdout = &f_out;
FILE *const stderr = &f_err;

/* ---------------------------------------------------------------- in-memory files */
struct vfile { char *name; unsigned char *data; size_t len, cap; struct vfile *next; };
static struct vfile *vfs;
static struct vfile *vfind(const char *name) {
    for (struct vfile *v = vfs; v; v = v->next) if (!strcmp(v->name, name)) return v;
    return 0;
}
static int ensure(unsigned char **buf, size_t *cap, size_t need) {
    if (need <= *cap) return 1;
    size_t c = *cap ? *cap : 64;
    while (c < need) c *= 2;
    unsigned char *n = realloc(*buf, c);
    if (!n) return 0;
    *buf = n; *cap = c;
    return 1;
}

/* ---------------------------------------------------------------- output */
static int mem_write(FILE *f, const void *p, size_t n) {
    if (f->pos + n > f->cap) {
        if (!f->growable) {
            if (f->pos >= f->cap) { f->err = 1; return 0; }
            n = f->cap - f->pos;
        } else if (!ensure(&f->mem, &f->cap, f->pos + n + 1)) { f->err = 1; return 0; }
    }
    memcpy(f->mem + f->pos, p, n);
    f->pos += n;
    if (f->pos > f->len) f->len = f->pos;
    if (f->growable && f->len < f->cap) f->mem[f->len] = 0;
    if (f->outp) { *f->outp = (char *)f->mem; *f->outsize = f->len; }
    return (int)n;
}
static size_t fwrite_raw(const void *p, size_t n, FILE *f) {
    if (!n) return 0;
    if (f->fd == 1 || f->fd == 2) { __cobalt_write(f->fd, p, (int)n); return n; }
    if (f->fd < 0) return (size_t)mem_write(f, p, n);
    f->err = 1;
    return 0;
}
size_t fwrite(const void *restrict p, size_t sz, size_t n, FILE *restrict f) {
    if (!sz || !n) return 0;
    return fwrite_raw(p, sz * n, f) / sz;
}
int fputc(int c, FILE *f) {
    unsigned char ch = (unsigned char)c;
    return fwrite_raw(&ch, 1, f) == 1 ? ch : EOF;
}
int putc(int c, FILE *f) { return fputc(c, f); }
int putc_unlocked(int c, FILE *f) { return fputc(c, f); }
int putchar(int c) { return fputc(c, stdout); }
int fputs(const char *restrict s, FILE *restrict f) {
    size_t n = strlen(s);
    return fwrite_raw(s, n, f) == n ? 0 : EOF;
}
int puts(const char *s) {
    if (fputs(s, stdout) == EOF) return EOF;
    return fputc('\n', stdout) == EOF ? EOF : 0;
}
static void vsync(FILE *f);
/* stdout/stderr are line buffered by the runtime: Luau's print and warn always end a line, so
 * a partial line waits for its newline (or program exit) instead of being split here */
int fflush(FILE *f) {
    if (f && f->fd < 0) vsync(f);
    return 0;
}
void perror(const char *s) {
    if (s && *s) { fputs(s, stderr); fputs(": ", stderr); }
    fputs(strerror(errno), stderr);
    fputc('\n', stderr);
}

/* ---------------------------------------------------------------- input */
int fgetc(FILE *f) {
    if (f->ungot >= 0) { int c = f->ungot; f->ungot = -1; return c; }
    if (f->fd < 0 && f->pos < f->len) return f->mem[f->pos++];
    f->eof = 1;
    return EOF;
}
int getc(FILE *f) { return fgetc(f); }
int getc_unlocked(FILE *f) { return fgetc(f); }
int getchar(void) { return fgetc(stdin); }
int ungetc(int c, FILE *f) {
    if (c == EOF) return EOF;
    f->ungot = (unsigned char)c;
    f->eof = 0;
    return c;
}
char *fgets(char *restrict s, int n, FILE *restrict f) {
    int i = 0;
    while (i < n - 1) {
        int c = fgetc(f);
        if (c == EOF) break;
        s[i++] = (char)c;
        if (c == '\n') break;
    }
    if (!i) return 0;
    s[i] = 0;
    return s;
}
size_t fread(void *restrict p, size_t sz, size_t n, FILE *restrict f) {
    size_t want = sz * n, got = 0;
    unsigned char *d = p;
    if (!want) return 0;
    if (f->ungot >= 0) { d[got++] = (unsigned char)f->ungot; f->ungot = -1; }
    if (f->fd < 0) {
        size_t avail = f->len > f->pos ? f->len - f->pos : 0;
        size_t k = want - got < avail ? want - got : avail;
        memcpy(d + got, f->mem + f->pos, k);
        f->pos += k; got += k;
    }
    if (got < want) f->eof = 1;
    return got / sz;
}
ssize_t getdelim(char **restrict lp, size_t *restrict np, int delim, FILE *restrict f) {
    size_t i = 0;
    for (;;) {
        int c = fgetc(f);
        if (c == EOF) break;
        if (!*lp || i + 2 > *np) {
            size_t nn = *np ? *np * 2 : 128;
            char *b = realloc(*lp, nn);
            if (!b) return -1;
            *lp = b; *np = nn;
        }
        (*lp)[i++] = (char)c;
        if (c == delim) break;
    }
    if (!i) return -1;
    (*lp)[i] = 0;
    return (ssize_t)i;
}
ssize_t getline(char **restrict lp, size_t *restrict np, FILE *restrict f) { return getdelim(lp, np, '\n', f); }

/* ---------------------------------------------------------------- files */
FILE *fopen(const char *restrict name, const char *restrict mode) {
    int r = mode[0] == 'r', w = mode[0] == 'w', a = mode[0] == 'a';
    struct vfile *v = vfind(name);
    if (r && !v) { errno = ENOENT; return 0; }
    if (!v) {
        v = calloc(1, sizeof *v);
        if (!v) return 0;
        v->name = strdup(name);
        v->next = vfs;
        vfs = v;
    }
    if (w) v->len = 0;
    FILE *f = calloc(1, sizeof *f);
    if (!f) return 0;
    f->fd = -1;
    f->ungot = -1;
    f->growable = 1;
    /* the stream works on the file's buffer directly; fclose stores it back */
    f->mem = v->data; f->len = v->len; f->cap = v->cap;
    f->pos = a ? v->len : 0;
    f->vf = v;
    (void)r;
    return f;
}
static void vsync(FILE *f) {
    struct vfile *v = f->vf;
    if (!v) return;
    v->data = f->mem; v->len = f->len; v->cap = f->cap;
}
int fclose(FILE *f) {
    if (f == stdin || f == stdout || f == stderr) { fflush(f); return 0; }
    if (f->vf) vsync(f);
    else if (f->owned == 1) free(f->mem);
    free(f);
    return 0;
}
FILE *freopen(const char *restrict n, const char *restrict m, FILE *restrict f) { (void)n; (void)m; (void)f; errno = ENOSYS; return 0; }
FILE *fdopen(int fd, const char *m) { (void)m; return fd == 1 ? stdout : fd == 2 ? stderr : fd == 0 ? stdin : 0; }
FILE *fmemopen(void *restrict buf, size_t size, const char *restrict mode) {
    FILE *f = calloc(1, sizeof *f);
    if (!f) return 0;
    f->fd = -1; f->ungot = -1;
    if (buf) { f->mem = buf; f->cap = size; f->len = mode[0] == 'r' ? size : 0; }
    else { f->mem = calloc(1, size + 1); f->cap = size; f->owned = 1; }
    if (mode[0] == 'w' && buf && size) ((char *)buf)[0] = 0;
    return f;
}
FILE *open_memstream(char **p, size_t *n) {
    FILE *f = calloc(1, sizeof *f);
    if (!f) return 0;
    f->fd = -1; f->ungot = -1; f->growable = 1;
    f->outp = p; f->outsize = n;
    ensure(&f->mem, &f->cap, 64);
    f->mem[0] = 0;
    *p = (char *)f->mem; *n = 0;
    return f;
}
FILE *tmpfile(void) { return fopen("/tmp/.cobalt-tmpfile", "w+"); }
char *tmpnam(char *s) { static char b[20] = "/tmp/cobalt0"; static int n; b[11] = (char)('0' + n++ % 10); return s ? strcpy(s, b) : b; }
int fseek(FILE *f, long off, int whence) {
    if (f->fd >= 0) { errno = ESPIPE; return -1; }
    long base = whence == SEEK_SET ? 0 : whence == SEEK_CUR ? (long)f->pos : (long)f->len;
    if (base + off < 0) { errno = EINVAL; return -1; }
    f->pos = (size_t)(base + off);
    f->eof = 0; f->ungot = -1;
    return 0;
}
int fseeko(FILE *f, off_t off, int whence) { return fseek(f, off, whence); }
long ftell(FILE *f) { return f->fd >= 0 ? 0 : (long)f->pos; }
off_t ftello(FILE *f) { return ftell(f); }
void rewind(FILE *f) { fseek(f, 0, SEEK_SET); f->err = 0; }
int fgetpos(FILE *restrict f, fpos_t *restrict p) { *p = ftell(f); return 0; }
int fsetpos(FILE *f, const fpos_t *p) { return fseek(f, (long)*p, SEEK_SET); }
int feof(FILE *f) { return f->eof; }
int ferror(FILE *f) { return f->err; }
void clearerr(FILE *f) { f->eof = f->err = 0; }
int fileno(FILE *f) { return f->fd; }
void setbuf(FILE *restrict f, char *restrict b) { (void)f; (void)b; }
int setvbuf(FILE *restrict f, char *restrict b, int m, size_t s) { (void)f; (void)b; (void)m; (void)s; return 0; }
FILE *popen(const char *c, const char *m) { (void)c; (void)m; errno = ENOSYS; return 0; }
int pclose(FILE *f) { (void)f; return -1; }
void flockfile(FILE *f) { (void)f; }
void funlockfile(FILE *f) { (void)f; }
int remove(const char *name) {
    for (struct vfile **p = &vfs; *p; p = &(*p)->next)
        if (!strcmp((*p)->name, name)) { struct vfile *v = *p; *p = v->next; free(v->name); free(v->data); free(v); return 0; }
    errno = ENOENT;
    return -1;
}
int rename(const char *a, const char *b) {
    struct vfile *v = vfind(a);
    if (!v) { errno = ENOENT; return -1; }
    remove(b);
    free(v->name);
    v->name = strdup(b);
    return 0;
}

/* ---------------------------------------------------------------- printf */
struct sink { FILE *f; char *buf; size_t cap, len; char tmp[128]; size_t tl; };
static void sink_flush(struct sink *s) {
    if (s->f && s->tl) fwrite_raw(s->tmp, s->tl, s->f);
    s->tl = 0;
}
static void out(struct sink *s, const char *p, size_t n) {
    if (s->f) {
        if (s->tl + n > sizeof s->tmp) { sink_flush(s); if (n > sizeof s->tmp) { fwrite_raw(p, n, s->f); s->len += n; return; } }
        memcpy(s->tmp + s->tl, p, n);
        s->tl += n;
    } else if (s->len < s->cap) {
        size_t k = s->cap - s->len < n ? s->cap - s->len : n;
        memcpy(s->buf + s->len, p, k);
    }
    s->len += n;
}
static void pad(struct sink *s, char c, int n) {
    char b[32];
    memset(b, c, sizeof b);
    while (n > 0) { int k = n < 32 ? n : 32; out(s, b, (size_t)k); n -= k; }
}
enum { F_MINUS = 1, F_PLUS = 2, F_SPACE = 4, F_HASH = 8, F_ZERO = 16 };

static int core(struct sink *s, const char *fmt, va_list ap) {
    for (const char *p = fmt; *p; p++) {
        if (*p != '%') {
            const char *q = p;
            while (*q && *q != '%') q++;
            out(s, p, (size_t)(q - p));
            p = q - 1;
            continue;
        }
        const char *spec_start = p;
        p++;
        int flags = 0, width = -1, prec = -1;
        for (;; p++) {
            if (*p == '-') flags |= F_MINUS;
            else if (*p == '+') flags |= F_PLUS;
            else if (*p == ' ') flags |= F_SPACE;
            else if (*p == '#') flags |= F_HASH;
            else if (*p == '0') flags |= F_ZERO;
            else if (*p == '\'') {}
            else break;
        }
        if (*p == '*') { width = va_arg(ap, int); if (width < 0) { flags |= F_MINUS; width = -width; } p++; }
        else if (isdigit((unsigned char)*p)) { width = 0; while (isdigit((unsigned char)*p)) width = width * 10 + (*p++ - '0'); }
        if (*p == '.') {
            p++;
            if (*p == '*') { prec = va_arg(ap, int); if (prec < 0) prec = -1; p++; }
            else { prec = 0; while (isdigit((unsigned char)*p)) prec = prec * 10 + (*p++ - '0'); }
        }
        int len = 0; /* 0 int, 1 hh, 2 h, 3 l, 4 ll, 5 j/q, 6 z, 7 t, 8 L */
        for (;; p++) {
            if (*p == 'h') len = len == 2 ? 1 : 2;
            else if (*p == 'l') len = len == 3 ? 4 : 3;
            else if (*p == 'L') len = 8;
            else if (*p == 'j' || *p == 'q') len = 5;
            else if (*p == 'z') len = 6;
            else if (*p == 't') len = 7;
            else break;
        }
        char conv = *p;
        if (!conv) { out(s, spec_start, (size_t)(p - spec_start)); break; }
        switch (conv) {
        case '%': out(s, "%", 1); break;
        case 'd': case 'i': case 'u': case 'x': case 'X': case 'o': case 'b': case 'p': {
            unsigned long long v;
            int neg = 0;
            int is_signed = conv == 'd' || conv == 'i';
            if (conv == 'p') { v = (uintptr_t)va_arg(ap, void *); flags |= F_HASH; }
            else if (len == 4 || len == 5) {
                long long x = va_arg(ap, long long);
                v = (unsigned long long)x;
                if (is_signed && x < 0) { neg = 1; v = 0ull - v; }
            } else {
                int x = va_arg(ap, int);
                if (len == 1) x = is_signed ? (signed char)x : (unsigned char)x;
                else if (len == 2) x = is_signed ? (short)x : (unsigned short)x;
                if (is_signed) { v = (unsigned long long)(long long)x; if (x < 0) { neg = 1; v = 0ull - v; } }
                else v = (unsigned)x;
            }
            if (conv == 'p' && !v) {
                const char *nil = "(nil)";
                int pw = width - 5;
                if (!(flags & F_MINUS)) pad(s, ' ', pw);
                out(s, nil, 5);
                if (flags & F_MINUS) pad(s, ' ', pw);
                break;
            }
            int base = conv == 'o' ? 8 : conv == 'b' ? 2 : (conv == 'x' || conv == 'X' || conv == 'p') ? 16 : 10;
            const char *digs = conv == 'X' ? "0123456789ABCDEF" : "0123456789abcdef";
            char b[72];
            int n = 0;
            while (v) { b[n++] = digs[v % (unsigned)base]; v /= (unsigned)base; }
            int zeros = prec > n ? prec - n : 0;
            if (prec < 0 && !n) zeros = 1;
            if (conv == 'o' && (flags & F_HASH) && zeros == 0 && (n == 0 || b[n - 1] != '0')) zeros = 1;
            char pre[3]; int pl = 0;
            if (neg) pre[pl++] = '-';
            else if (is_signed && (flags & F_PLUS)) pre[pl++] = '+';
            else if (is_signed && (flags & F_SPACE)) pre[pl++] = ' ';
            if ((flags & F_HASH) && (base == 16) && (n || conv == 'p')) { pre[pl++] = '0'; pre[pl++] = conv == 'X' ? 'X' : 'x'; }
            int total = pl + zeros + n;
            if ((flags & F_ZERO) && !(flags & F_MINUS) && prec < 0 && width > total) { zeros += width - total; total = width; }
            if (!(flags & F_MINUS)) pad(s, ' ', width - total);
            out(s, pre, (size_t)pl);
            pad(s, '0', zeros);
            while (n) out(s, &b[--n], 1);
            if (flags & F_MINUS) pad(s, ' ', width - total);
            break;
        }
        case 'c': {
            char c = (char)va_arg(ap, int);
            if (!(flags & F_MINUS)) pad(s, ' ', width - 1);
            out(s, &c, 1);
            if (flags & F_MINUS) pad(s, ' ', width - 1);
            break;
        }
        case 's': {
            const char *str = va_arg(ap, const char *);
            if (!str) str = "(null)";
            size_t n = prec >= 0 ? strnlen(str, (size_t)prec) : strlen(str);
            if (!(flags & F_MINUS)) pad(s, ' ', width - (int)n);
            out(s, str, n);
            if (flags & F_MINUS) pad(s, ' ', width - (int)n);
            break;
        }
        case 'n': {
            int *np = va_arg(ap, int *);
            *np = (int)s->len;
            break;
        }
        case 'f': case 'F': case 'e': case 'E': case 'g': case 'G': case 'a': case 'A': {
            double v = va_arg(ap, double);
            char spec[32];
            int k = 0;
            spec[k++] = '%';
            if (flags & F_MINUS) spec[k++] = '-';
            if (flags & F_PLUS) spec[k++] = '+';
            if (flags & F_SPACE) spec[k++] = ' ';
            if (flags & F_HASH) spec[k++] = '#';
            if (flags & F_ZERO) spec[k++] = '0';
            int wtmp = width;
            if (wtmp >= 0) { char wb[12]; int wn = 0; do { wb[wn++] = (char)('0' + wtmp % 10); wtmp /= 10; } while (wtmp); while (wn) spec[k++] = wb[--wn]; }
            int ptmp = prec;
            if (ptmp >= 0) { spec[k++] = '.'; char pb[12]; int pn = 0; do { pb[pn++] = (char)('0' + ptmp % 10); ptmp /= 10; } while (ptmp); while (pn) spec[k++] = pb[--pn]; }
            char c = conv;
            if (c == 'F') c = 'f';
            if (c == 'a' || c == 'A') c = c == 'a' ? 'e' : 'E';
            spec[k++] = c;
            spec[k] = 0;
            char b[64];
            int n = __cobalt_fmt_double(b, (int)sizeof b, spec, v);
            if (n <= (int)sizeof b) {
                if (conv == 'F') for (int i = 0; i < n; i++) b[i] = (char)toupper((unsigned char)b[i]);
                out(s, b, (size_t)n);
            } else {
                char *big = malloc((size_t)n + 1);
                if (big) {
                    __cobalt_fmt_double(big, n, spec, v);
                    out(s, big, (size_t)n);
                    free(big);
                }
            }
            break;
        }
        default:
            out(s, spec_start, (size_t)(p - spec_start + 1));
        }
    }
    return (int)s->len;
}

int vfprintf(FILE *restrict f, const char *restrict fmt, va_list ap) {
    struct sink s = {0};
    s.f = f;
    va_list cp;
    va_copy(cp, ap);
    int n = core(&s, fmt, cp);
    va_end(cp);
    sink_flush(&s);
    return n;
}
int vsnprintf(char *restrict buf, size_t n, const char *restrict fmt, va_list ap) {
    struct sink s = {0};
    s.buf = buf;
    s.cap = n ? n - 1 : 0;
    va_list cp;
    va_copy(cp, ap);
    int r = core(&s, fmt, cp);
    va_end(cp);
    if (n) buf[s.len < s.cap ? s.len : s.cap] = 0;
    return r;
}
int vsprintf(char *restrict buf, const char *restrict fmt, va_list ap) { return vsnprintf(buf, (size_t)-1 >> 1, fmt, ap); }
int vprintf(const char *restrict fmt, va_list ap) { return vfprintf(stdout, fmt, ap); }
int vasprintf(char **sp, const char *fmt, va_list ap) {
    va_list cp;
    va_copy(cp, ap);
    int n = vsnprintf(0, 0, fmt, cp);
    va_end(cp);
    if (n < 0 || !(*sp = malloc((size_t)n + 1))) return -1;
    return vsnprintf(*sp, (size_t)n + 1, fmt, ap);
}
int printf(const char *restrict fmt, ...) { va_list ap; va_start(ap, fmt); int n = vfprintf(stdout, fmt, ap); va_end(ap); return n; }
int fprintf(FILE *restrict f, const char *restrict fmt, ...) { va_list ap; va_start(ap, fmt); int n = vfprintf(f, fmt, ap); va_end(ap); return n; }
int sprintf(char *restrict b, const char *restrict fmt, ...) { va_list ap; va_start(ap, fmt); int n = vsprintf(b, fmt, ap); va_end(ap); return n; }
int snprintf(char *restrict b, size_t n, const char *restrict fmt, ...) { va_list ap; va_start(ap, fmt); int r = vsnprintf(b, n, fmt, ap); va_end(ap); return r; }
int asprintf(char **sp, const char *fmt, ...) { va_list ap; va_start(ap, fmt); int r = vasprintf(sp, fmt, ap); va_end(ap); return r; }
int dprintf(int fd, const char *restrict fmt, ...) {
    va_list ap; va_start(ap, fmt);
    int n = vfprintf(fd == 2 ? stderr : stdout, fmt, ap);
    va_end(ap);
    return n;
}

/* ---------------------------------------------------------------- scanf */
struct src { const char *s; FILE *f; int pos; };
static int sgetc(struct src *r) {
    int c = r->s ? (r->s[r->pos] ? (unsigned char)r->s[r->pos] : EOF) : fgetc(r->f);
    if (c != EOF) r->pos++;
    return c;
}
static void sungetc(struct src *r, int c) {
    if (c == EOF) return;
    r->pos--;
    if (!r->s) ungetc(c, r->f);
}
static int vscan(struct src *r, const char *fmt, va_list ap) {
    int assigned = 0, any_input = 0;
    for (const char *p = fmt; *p; p++) {
        if (isspace((unsigned char)*p)) {
            int c;
            while (isspace(c = sgetc(r)));
            sungetc(r, c);
            continue;
        }
        if (*p != '%' || p[1] == '%') {
            if (*p == '%') p++;
            int c = sgetc(r);
            if (c != (unsigned char)*p) { sungetc(r, c); break; }
            continue;
        }
        p++;
        int skip = 0, width = 0, len = 0;
        if (*p == '*') { skip = 1; p++; }
        while (isdigit((unsigned char)*p)) width = width * 10 + (*p++ - '0');
        for (;; p++) {
            if (*p == 'h') len = len == 2 ? 1 : 2;
            else if (*p == 'l') len = len == 3 ? 4 : 3;
            else if (*p == 'L' || *p == 'j' || *p == 'q') len = 4;
            else if (*p == 'z' || *p == 't') len = 0;
            else break;
        }
        char conv = *p;
        if (!width) width = conv == 'c' ? 1 : 1 << 30;
        if (conv == 'n') { if (!skip) *va_arg(ap, int *) = r->pos; continue; }
        if (conv != 'c' && conv != '[') {
            int c;
            while (isspace(c = sgetc(r)));
            sungetc(r, c);
        }
        char buf[512];
        int n = 0;
        if (conv == 'c') {
            char *d = skip ? 0 : va_arg(ap, char *);
            for (; n < width; n++) {
                int c = sgetc(r);
                if (c == EOF) break;
                if (d) d[n] = (char)c;
            }
            if (!n) break;
            any_input = 1;
            if (!skip) assigned++;
            continue;
        }
        if (conv == 's' || conv == '[') {
            char set[256] = {0};
            int invert = 0;
            if (conv == '[') {
                p++;
                if (*p == '^') { invert = 1; p++; }
                if (*p == ']') { set[']'] = 1; p++; }
                for (; *p && *p != ']'; p++) {
                    if (p[1] == '-' && p[2] && p[2] != ']') { for (int c = (unsigned char)p[0]; c <= (unsigned char)p[2]; c++) set[c] = 1; p += 2; }
                    else set[(unsigned char)*p] = 1;
                }
            }
            char *d = skip ? 0 : va_arg(ap, char *);
            for (; n < width; n++) {
                int c = sgetc(r);
                int ok = c != EOF && (conv == 's' ? !isspace(c) : (set[c] ^ invert));
                if (!ok) { sungetc(r, c); break; }
                if (d) d[n] = (char)c;
            }
            if (!n) break;
            if (d) d[n] = 0;
            any_input = 1;
            if (!skip) assigned++;
            continue;
        }
        /* numbers: collect the candidate characters, then convert */
        int is_float = conv == 'f' || conv == 'e' || conv == 'g' || conv == 'E' || conv == 'G' || conv == 'a';
        while (n < width && n < (int)sizeof buf - 1) {
            int c = sgetc(r);
            int ok = c != EOF && (isalnum(c) || c == '+' || c == '-' || (is_float && c == '.'));
            if (ok && (c == '+' || c == '-') && n > 0 && !(is_float && (buf[n - 1] | 32) == 'e')) ok = 0;
            if (!ok) { sungetc(r, c); break; }
            buf[n++] = (char)c;
        }
        buf[n] = 0;
        char *end;
        if (is_float) {
            double v = strtod(buf, &end);
            if (end == buf) break;
            for (char *q = buf + n; q > end; q--) sungetc(r, (unsigned char)q[-1]);
            if (!skip) {
                if (len == 3 || len == 4) *va_arg(ap, double *) = v;
                else *va_arg(ap, float *) = (float)v;
                assigned++;
            }
        } else {
            int base = conv == 'd' || conv == 'u' ? 10 : conv == 'x' || conv == 'X' || conv == 'p' ? 16 : conv == 'o' ? 8 : 0;
            unsigned long long v = conv == 'd' || conv == 'i' ? (unsigned long long)strtoll(buf, &end, base) : strtoull(buf, &end, base);
            if (end == buf) break;
            for (char *q = buf + n; q > end; q--) sungetc(r, (unsigned char)q[-1]);
            if (!skip) {
                if (conv == 'p') *va_arg(ap, void **) = (void *)(uintptr_t)v;
                else if (len == 1) *va_arg(ap, char *) = (char)v;
                else if (len == 2) *va_arg(ap, short *) = (short)v;
                else if (len == 4) *va_arg(ap, long long *) = (long long)v;
                else *va_arg(ap, int *) = (int)v;
                assigned++;
            }
        }
        any_input = 1;
    }
    if (!any_input && !assigned) {
        int c = sgetc(r);
        if (c == EOF) return EOF;
        sungetc(r, c);
    }
    return assigned;
}
int vsscanf(const char *restrict s, const char *restrict fmt, va_list ap) { struct src r = {s, 0, 0}; return vscan(&r, fmt, ap); }
int vfscanf(FILE *restrict f, const char *restrict fmt, va_list ap) { struct src r = {0, f, 0}; return vscan(&r, fmt, ap); }
int sscanf(const char *restrict s, const char *restrict fmt, ...) { va_list ap; va_start(ap, fmt); int n = vsscanf(s, fmt, ap); va_end(ap); return n; }
int fscanf(FILE *restrict f, const char *restrict fmt, ...) { va_list ap; va_start(ap, fmt); int n = vfscanf(f, fmt, ap); va_end(ap); return n; }
int scanf(const char *restrict fmt, ...) { va_list ap; va_start(ap, fmt); int n = vfscanf(stdin, fmt, ap); va_end(ap); return n; }
