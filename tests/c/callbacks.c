/* Function pointers passed as constants: devirtualization and function specialization
 * (callbacks through several levels, in structs, with recursion), and three-way comparison
 * results tested against constants. */
#include "test.h"
#include <stdint.h>
#include <stdlib.h>

typedef int (*cmp_fn)(const void *, const void *);
typedef long long (*fold_fn)(long long, int);

static int cmp_u32(const void *a, const void *b) {
    uint32_t x = *(const uint32_t *)a, y = *(const uint32_t *)b;
    return (x > y) - (x < y);
}
static int cmp_u32_desc(const void *a, const void *b) { return cmp_u32(b, a); }
static int cmp_i16(const void *a, const void *b) { return *(const int16_t *)a - *(const int16_t *)b; }
static int cmp_dbl(const void *a, const void *b) {
    double x = *(const double *)a, y = *(const double *)b;
    return (x > y) - (x < y);
}
/* sort by the low byte only: checks that the sort stays stable */
static int cmp_low(const void *a, const void *b) {
    return (int)(*(const uint32_t *)a & 0xff) - (int)(*(const uint32_t *)b & 0xff);
}

struct pair { uint32_t key, idx; };
static int cmp_pair(const void *a, const void *b) {
    return (int)((const struct pair *)a)->key - (int)((const struct pair *)b)->key;
}

/* recursive, the callback passed down unchanged */
static void isort_rec(uint32_t *v, int n, cmp_fn cmp) {
    if (n <= 1) return;
    isort_rec(v, n - 1, cmp);
    uint32_t x = v[n - 1];
    int j = n - 1;
    while (j > 0 && cmp(&v[j - 1], &x) > 0) { v[j] = v[j - 1]; j--; }
    v[j] = x;
}
/* three levels */
static void level3(uint32_t *v, int n, cmp_fn c) { isort_rec(v, n, c); }
static void level2(uint32_t *v, int n, cmp_fn c) { level3(v, n, c); }
static void __attribute__((noinline)) level1(uint32_t *v, int n, cmp_fn c) { level2(v, n, c); }

/* mutual recursion with a callback */
static long long walk_b(int n, fold_fn f, long long acc);
static long long walk_a(int n, fold_fn f, long long acc) { return n == 0 ? acc : walk_b(n - 1, f, f(acc, n)); }
static long long walk_b(int n, fold_fn f, long long acc) { return n == 0 ? acc : walk_a(n - 1, f, f(acc, -n)); }
static long long add_sq(long long a, int x) { return a + (long long)x * x * x; }
static long long mix(long long a, int x) { return a * 31 + x; }

/* function pointers in a struct */
struct ops {
    int (*un)(int);
    int (*bin)(int, int);
};
static int twice(int x) { return 2 * x; }
static int neg(int x) { return -x; }
static int imax(int a, int b) { return a > b ? a : b; }
static int isub(int a, int b) { return a - b; }
static int __attribute__((noinline)) apply_ops(const struct ops *o, const int *v, int n) {
    int acc = 0;
    for (int i = 0; i < n; i++) acc = o->bin(acc, o->un(v[i]));
    return acc;
}
static const struct ops OPS1 = {twice, imax}, OPS2 = {neg, isub};

/* callback with a float and a bool result */
static double integrate(double (*g)(double), double a, double b, int steps) {
    double h = (b - a) / steps, s = 0;
    for (int i = 0; i < steps; i++) s += g(a + (i + 0.5) * h);
    return s * h;
}
static double sq(double x) { return x * x; }
static double lin(double x) { return 3 * x + 1; }
static _Bool is_odd(int x) { return x & 1; }
static _Bool is_big(int x) { return x > 40; }
static int count_if(const int *v, int n, _Bool (*p)(int)) {
    int c = 0;
    for (int i = 0; i < n; i++) c += p(v[i]);
    return c;
}

/* the same callee with two different constant callbacks, and with a variable one */
static int __attribute__((noinline)) pick(int i) { return i & 1; }

/* three-way results compared against every constant */
static int __attribute__((noinline)) three_way(double x, double y) {
    int c = (x > y) - (x < y);
    return (c < 0) * 1 + (c <= 0) * 2 + (c == 0) * 4 + (c != 0) * 8 + (c > 0) * 16 + (c >= 0) * 32 +
           (c == 1) * 64 + (c != -1) * 128 + (c < 1) * 256 + (c > -1) * 512 + (c == 2) * 1024;
}

static uint32_t hash(const uint32_t *v, int n) {
    uint32_t h = 2166136261u;
    for (int i = 0; i < n; i++) h = (h ^ v[i]) * 16777619u;
    return h;
}

int main(void) {
    enum { N = 300 };
    uint32_t a[N], b[N];
    for (int i = 0; i < N; i++) a[i] = (uint32_t)i * 2654435761u ^ (i >> 2);
    for (int i = 0; i < N; i++) b[i] = a[i];
    qsort(a, N, 4, cmp_u32);
    SHOWU("qsort asc", hash(a, N));
    SHOWU("first", a[0]);
    SHOWU("last", a[N - 1]);
    qsort(b, N, 4, cmp_u32_desc);
    SHOWU("qsort desc", hash(b, N));
    for (int i = 0; i < N; i++) b[i] = (uint32_t)i * 7919u;
    qsort(b, N, 4, cmp_low);
    SHOWU("qsort stable", hash(b, N));
    struct pair pr[200];
    for (int i = 0; i < 200; i++) { pr[i].key = (uint32_t)(i * 7 % 13); pr[i].idx = (uint32_t)i; }
    qsort(pr, 200, sizeof pr[0], cmp_pair);
    int stable = 1;
    for (int i = 1; i < 200; i++)
        if (pr[i - 1].key > pr[i].key || (pr[i - 1].key == pr[i].key && pr[i - 1].idx > pr[i].idx)) stable = 0;
    SHOW("pairs stable", stable);
    SHOWU("pairs", pr[0].idx * 1000 + pr[199].idx);
    int16_t s[37];
    for (int i = 0; i < 37; i++) s[i] = (int16_t)((i * 977) % 211 - 105);
    qsort(s, 37, 2, cmp_i16);
    SHOW("i16 first", s[0]);
    SHOW("i16 last", s[36]);
    double d[25];
    for (int i = 0; i < 25; i++) d[i] = (i * 37 % 25) * 0.5 - 3;
    qsort(d, 25, 8, cmp_dbl);
    SHOWF("dbl first", d[0]);
    SHOWF("dbl mid", d[12]);
    uint32_t c[40];
    for (int i = 0; i < 40; i++) c[i] = (uint32_t)(i * 13 % 40);
    level1(c, 40, cmp_u32_desc);
    SHOWU("levels desc", hash(c, 40));
    level1(c, 40, cmp_u32);
    SHOWU("levels asc", hash(c, 40));
    isort_rec(c, 40, cmp_low);
    SHOWU("rec low", hash(c, 40));
    SHOW("walk add_sq", walk_a(15, add_sq, 0));
    SHOW("walk mix", walk_a(15, mix, 1));
    int v[10] = {5, -3, 12, 7, 0, -8, 41, 2, 99, -1};
    SHOW("ops1", apply_ops(&OPS1, v, 10));
    SHOW("ops2", apply_ops(&OPS2, v, 10));
    struct ops dyn = {pick(1) ? neg : twice, pick(2) ? imax : isub};
    SHOW("ops dyn", apply_ops(&dyn, v, 10));
    SHOWF("int sq", integrate(sq, 0, 3, 100));
    SHOWF("int lin", integrate(lin, -1, 2, 10));
    SHOW("odd", count_if(v, 10, is_odd));
    SHOW("big", count_if(v, 10, is_big));
    SHOW("var pred", count_if(v, 10, pick(3) ? is_odd : is_big));
    double vals[] = {-1.5, 0, 2, 2, 0.0 / 0.0};
    for (int i = 0; i < 5; i++)
        for (int j = 0; j < 5; j++) SHOW("three_way", three_way(vals[i], vals[j]));
    return 0;
}
