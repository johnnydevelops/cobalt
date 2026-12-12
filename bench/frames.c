// calls with shadow-stack frames (a local array whose address escapes)
#include <cobalt.h>
#include <stdint.h>
__attribute__((noinline)) static void fill(uint32_t *a, uint32_t s) {
    for (int i = 0; i < 4; i++) a[i] = s * (i + 1) + 7;
}
__attribute__((noinline)) static uint32_t work(uint32_t depth, uint32_t s) {
    uint32_t a[4];
    fill(a, s);
    uint32_t r = a[0] ^ a[1] ^ a[2] ^ a[3];
    if (depth) r += work(depth - 1, r);
    return r;
}
COBALT_EXPORT(bench) unsigned bench(unsigned n) {
    uint32_t r = 0;
    for (unsigned i = 0; i < n; i++) r += work(8, i + r);
    return r;
}
