#include "test.h"
static volatile int N = 20;
static int collatz(unsigned n) { int s = 0; while (n != 1) { n = (n & 1) ? 3 * n + 1 : n / 2; s++; } return s; }
static int gcd(int a, int b) { while (b) { int t = a % b; a = b; b = t; } return a; }
static int fact(int n) { return n <= 1 ? 1 : n * fact(n - 1); }
static int ack(int m, int n) { return m == 0 ? n + 1 : n == 0 ? ack(m - 1, 1) : ack(m - 1, ack(m, n - 1)); }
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
    unsigned arr[40];
    for (int i = 0; i < 40; i++) arr[i] = (unsigned)((i * 7919) % 97);
    SHOW("scan_prev", scan_prev(arr, 40, 90) + scan_prev(arr, 40, 1000) + scan_prev(arr, 1, 5));
    SHOW("scan_back", scan_back(arr, 40));
    for (int i = 0; i < 40; i += 8) SHOW("sorted", arr[i]);
    unsigned char str[256];
    for (int i = 0; i < 256; i++) str[i] = (unsigned char)(i < 100 ? 'a' : 0);
    SHOW("count_prev", count_prev(str));
    return 0;
}
