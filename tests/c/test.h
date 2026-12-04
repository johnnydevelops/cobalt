/* Output helpers for differential tests: only putchar, so native and Cobalt builds print
 * identically before the C library exists. */
#ifndef TEST_H
#define TEST_H
int putchar(int c);

static void put_str(const char *s) {
    while (*s) putchar(*s++);
}
static void put_u64(unsigned long long v) {
    char buf[24];
    int n = 0;
    do { buf[n++] = (char)('0' + v % 10); v /= 10; } while (v);
    while (n) putchar(buf[--n]);
}
static void put_i64(long long v) {
    if (v < 0) { putchar('-'); put_u64(0ull - (unsigned long long)v); }
    else put_u64((unsigned long long)v);
}
static void put_hex(unsigned long long v) {
    char buf[20];
    int n = 0;
    do { buf[n++] = "0123456789abcdef"[v & 15]; v >>= 4; } while (v);
    put_str("0x");
    while (n) putchar(buf[--n]);
}
/* fixed 6 decimals, for values of moderate magnitude */
static void put_f64(double x) {
    if (x != x) { put_str("nan"); return; }
    if (x < 0) { putchar('-'); x = -x; }
    if (x > 1e15) { put_str("big"); return; }
    unsigned long long whole = (unsigned long long)x;
    double frac = x - (double)whole;
    unsigned long long f = (unsigned long long)(frac * 1000000.0 + 0.5);
    if (f >= 1000000) { whole++; f -= 1000000; }
    put_u64(whole);
    putchar('.');
    char buf[6];
    for (int i = 5; i >= 0; i--) { buf[i] = (char)('0' + f % 10); f /= 10; }
    for (int i = 0; i < 6; i++) putchar(buf[i]);
}
static void nl(void) { putchar('\n'); }
#define SHOW(label, expr) (put_str(label), put_str(" = "), put_i64((long long)(expr)), nl())
#define SHOWU(label, expr) (put_str(label), put_str(" = "), put_u64((unsigned long long)(expr)), nl())
#define SHOWF(label, expr) (put_str(label), put_str(" = "), put_f64((double)(expr)), nl())
#endif
