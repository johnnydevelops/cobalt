// indirect calls through a table of function pointers
#include <cobalt.h>
#include <stdint.h>
typedef uint32_t (*op_t)(uint32_t, uint32_t);
__attribute__((noinline)) static uint32_t op_add(uint32_t a, uint32_t b) { return a + b; }
__attribute__((noinline)) static uint32_t op_xor(uint32_t a, uint32_t b) { return a ^ b; }
__attribute__((noinline)) static uint32_t op_mul(uint32_t a, uint32_t b) { return a * 3u + b; }
__attribute__((noinline)) static uint32_t op_sub(uint32_t a, uint32_t b) { return a - b; }
static op_t ops[4] = {op_add, op_xor, op_mul, op_sub};
COBALT_EXPORT(bench) unsigned bench(unsigned n) {
    uint32_t r = 1;
    for (unsigned i = 0; i < n; i++) r = ops[(i ^ (r >> 7)) & 3](r, i);
    return r;
}
