#include "test.h"
typedef unsigned long size_t;
void free(void *); void *malloc(size_t);
static volatile int vi[] = {2147483600, 100, -2147483600, -100, 46341, 65536};
static void apply(void (*fn)(void *), void *p) { fn(p); }
static int counter(void) { static int n = 0; return ++n; }
static int cmp_int(const void *a, const void *b) { int x = *(const int *)a, y = *(const int *)b; return (x > y) - (x < y); }
static void sort(void *base, int n, int sz, int (*cmp)(const void *, const void *)) {
    char *b = base; char tmp[16];
    for (int i = 1; i < n; i++) for (int j = i; j > 0 && cmp(b + (j - 1) * sz, b + j * sz) > 0; j--) {
        for (int k = 0; k < sz; k++) { tmp[k] = b[(j - 1) * sz + k]; b[(j - 1) * sz + k] = b[j * sz + k]; b[j * sz + k] = tmp[k]; }
    }
}
int main(void) {
    for (int i = 0; i < 6; i++) for (int j = 0; j < 6; j++) {
        int r; int o = __builtin_add_overflow(vi[i], vi[j], &r);
        int r2; int o2 = __builtin_mul_overflow(vi[i], vi[j], &r2);
        unsigned r3; int o3 = __builtin_sub_overflow((unsigned)vi[i], (unsigned)vi[j], &r3);
        long long r4; int o4 = __builtin_mul_overflow((long long)vi[i] * vi[j], (long long)vi[j], &r4);
        put_i64(o); put_i64(r); putchar(' '); put_i64(o2); put_i64(r2); putchar(' '); put_i64(o3); put_u64(r3); putchar(' '); put_i64(o4); put_i64(r4); nl();
    }
    for (int i = 0; i < 6; i++) {
        unsigned x = (unsigned)vi[i];
        put_i64(__builtin_popcount(x)); putchar(' '); put_i64(__builtin_clz(x)); putchar(' '); put_i64(__builtin_ctz(x)); putchar(' ');
        put_hex(__builtin_bswap32(x)); putchar(' '); put_hex(__builtin_bswap16((unsigned short)x)); putchar(' '); put_hex(__builtin_bswap64(x * 0x100000001ull)); putchar(' ');
        put_hex((x << 7) | (x >> 25)); putchar(' '); put_hex(__builtin_bitreverse32(x)); putchar(' ');
        put_i64(vi[i] < 0 ? -vi[i] : vi[i]); nl();
    }
    int arr[10] = {5, 3, 9, -1, 7, 2, 8, 0, 6, 4};
    sort(arr, 10, sizeof(int), cmp_int);
    for (int i = 0; i < 10; i++) { put_i64(arr[i]); putchar(' '); } nl();
    void *p = malloc(64); apply(free, p);
    for (int i = 0; i < 3; i++) counter();
    SHOW("static", counter());
    int v = 10;
    __atomic_fetch_add(&v, 5, __ATOMIC_SEQ_CST);
    int old = __atomic_exchange_n(&v, 42, __ATOMIC_SEQ_CST);
    int expected = 42; _Bool ok = __atomic_compare_exchange_n(&v, &expected, 7, 0, __ATOMIC_SEQ_CST, __ATOMIC_SEQ_CST);
    SHOW("atomic", old * 1000 + v * 10 + ok);
    struct { int x, y; } pts[3] = {[2] = {.y = 9}, [0] = {1, 2}};
    SHOW("init", pts[0].x + pts[0].y * 10 + pts[2].y * 100 + pts[1].x);
    int *cl = (int[]){4, 5, 6}; SHOW("compound", cl[0] * cl[2]);
    return 0;
}
