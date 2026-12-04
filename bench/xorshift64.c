// u64 arithmetic
#include <cobalt.h>
#include <stdint.h>
COBALT_EXPORT(bench) unsigned bench(unsigned n) {
    uint64_t x = 0x2545F4914F6CDD1Dull, acc = 0;
    for (unsigned i = 0; i < n; i++) {
        x ^= x << 13;
        x ^= x >> 7;
        x ^= x << 17;
        acc += x;
    }
    return (uint32_t)(acc ^ (acc >> 32));
}
