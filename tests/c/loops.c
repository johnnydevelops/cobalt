#include "test.h"
static volatile int N = 20;
static int collatz(unsigned n) { int s = 0; while (n != 1) { n = (n & 1) ? 3 * n + 1 : n / 2; s++; } return s; }
static int gcd(int a, int b) { while (b) { int t = a % b; a = b; b = t; } return a; }
static int fact(int n) { return n <= 1 ? 1 : n * fact(n - 1); }
static int ack(int m, int n) { return m == 0 ? n + 1 : n == 0 ? ack(m - 1, 1) : ack(m - 1, ack(m, n - 1)); }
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
    return 0;
}
