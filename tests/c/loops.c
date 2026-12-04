#include "test.h"
static volatile int N = 20;
static volatile unsigned ULIM = 0xB0000000u, USTEP = 0x0A000000u, USTART = 7;
static int collatz(unsigned n) { int s = 0; while (n != 1) { n = (n & 1) ? 3 * n + 1 : n / 2; s++; } return s; }
static int gcd(int a, int b) { while (b) { int t = a % b; a = b; b = t; } return a; }
static int fact(int n) { return n <= 1 ? 1 : n * fact(n - 1); }
static int ack(int m, int n) { return m == 0 ? n + 1 : n == 0 ? ack(m - 1, 1) : ack(m - 1, ack(m, n - 1)); }
/* triangular loops over a small local struct array: fully unrolled at -O2, the array then
 * lives in locals */
typedef struct { double p, v; int hits; unsigned char tag; } Cell;
static long long cells(int steps) {
    Cell c[6] = {{1.5, 0, 0, 250}, {-2.25, 0.5, 0, 3}, {4, -1, 0, 7}, {0.125, 2, 0, 9}, {-7, 0, 0, 1}, {3, 3, 0, 255}};
    for (int s = 0; s < steps; s++) {
        for (int i = 0; i < 6; i++)
            for (int j = i + 1; j < 6; j++) {
                double d = c[i].p - c[j].p;
                c[i].v -= d * 0.01; c[j].v += d * 0.01;
                if (d > 0) { c[i].hits++; c[j].tag += 3; } else { c[j].hits--; c[i].tag ^= (unsigned char)j; }
            }
        for (int i = 0; i < 6; i++) c[i].p += c[i].v * 0.5;
    }
    long long r = 0;
    for (int i = 0; i < 6; i++) r = r * 31 + (long long)(c[i].p * 1000) + c[i].hits * 7 + c[i].tag;
    return r;
}

/* pointer scans that use both the advanced and the previous pointer (offset coalescing) */
static __attribute__((noinline)) int scan_prev(const unsigned *a, int n, unsigned key) {
    const unsigned *p = a, *q;
    for (;;) {
        q = p + 1;
        if (q == a + n || *q >= key) break;
        p = q;
    }
    return (int)(p - a) * 100 + (int)(q - a);
}
static __attribute__((noinline)) int scan_back(unsigned *a, int n) {
    /* insertion sort shifting with a trailing pointer */
    int moves = 0;
    for (int i = 1; i < n; i++) {
        unsigned v = a[i];
        unsigned *j = a + i, *k;
        while (j != a && *(k = j - 1) > v) { *j = *k; j = k; moves++; }
        *j = v;
    }
    return moves;
}
static __attribute__((noinline)) int count_prev(const unsigned char *s) {
    unsigned char i = 0, j;
    for (;;) {
        j = (unsigned char)(i + 3);
        if (s[j] == 0 || j > 200) break;
        i = j;
    }
    return i * 1000 + j;
}

/* rotated loops whose exits read loop-carried values from before the back-edge copies */
__attribute__((noinline)) static unsigned rot4(unsigned n) {
    unsigned a = 1, b = 2, c = 3, d = 4;
    for (unsigned i = 0;;) {
        unsigned t = a * 3u + d;
        if (++i == n) return a * 1000003u + b * 10007u + c * 101u + d + t; /* old a, b, c, d */
        d = c; c = b; b = a; a = t;
    }
}
__attribute__((noinline)) static unsigned swaps(unsigned n) {
    unsigned x = 7, y = 11, z = 13;
    for (unsigned i = 0;;) {
        if (i++ >= n) return x - 3u * y + 5u * z;
        unsigned t = x; x = y; y = z; z = t ^ (y << 3); /* cycle */
    }
}
__attribute__((noinline)) static long long fibexit(int n) {
    long long a = 0, b = 1;
    int i = 0;
    while (1) {
        long long c = a + b;
        if (c > n) return a * 1000 + b + i; /* old a, b, i */
        a = b; b = c; i++;
    }
}
int main(void) {
    int n = N;
    long long sum = 0;
    for (int i = 0; i < n; i++)
        for (int j = i; j < n; j += 3) sum += i * j - (i ^ j);
    SHOW("sum", sum);
    int best = 0, arg = 0;
    for (int i = 1; i < 1000 * n; i++) { int c = collatz(i); if (c > best) { best = c; arg = i; } }
    SHOW("collatz", best); SHOW("arg", arg);
    SHOW("gcd", gcd(1071 * n, 462 * n));
    SHOW("fact", fact(12));
    SHOW("ack", ack(2, 3 + n % 3));
    int k = 0, primes = 0;
    do { k++; int p = 1; for (int d = 2; d * d <= k; d++) if (k % d == 0) { p = 0; break; } if (k > 1 && p) primes++; } while (k < 5000);
    SHOW("primes", primes);
    unsigned h = 2166136261u;
    for (int i = 0; i < n * 100; i++) { h ^= (unsigned)i; h *= 16777619u; }
    SHOWU("fnv", h);
    SHOW("cells", cells(n * 5));
    /* unsigned induction variables that wrap around and keep looping */
    unsigned lim = ULIM, cnt = 0, acc = 0;
    for (unsigned s = 1; s <= 16; s++) {
        unsigned step = USTEP * s + (unsigned)n;
        for (unsigned j = USTART; j < lim; j += step) { cnt++; acc = acc * 31 + j; }
        unsigned j = USTART ^ s;
        do { cnt++; acc ^= j; j += step; } while (j <= lim);
    }
    SHOWU("wrapcnt", cnt); SHOWU("wrapacc", acc);
    unsigned arr[40];
    for (int i = 0; i < 40; i++) arr[i] = (unsigned)((i * 7919) % 97);
    SHOW("scan_prev", scan_prev(arr, 40, 90) + scan_prev(arr, 40, 1000) + scan_prev(arr, 1, 5));
    SHOW("scan_back", scan_back(arr, 40));
    for (int i = 0; i < 40; i += 8) SHOW("sorted", arr[i]);
    unsigned char str[256];
    for (int i = 0; i < 256; i++) str[i] = (unsigned char)(i < 100 ? 'a' : 0);
    SHOW("count_prev", count_prev(str));
    for (unsigned m = 1; m < 6; m++) { SHOWU("rot4", rot4(m * (unsigned)n)); SHOWU("swaps", swaps(m + (unsigned)n)); }
    SHOW("fibexit", fibexit(n * 1000));
    return 0;
}
