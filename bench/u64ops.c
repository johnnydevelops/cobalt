// 64-bit multiply, divide, shifts and compares
#include <cobalt.h>
#include <stdint.h>
COBALT_EXPORT(bench) unsigned bench(unsigned n) {
    uint64_t x = 88172645463325252ull, acc = 0;
    for (unsigned i = 0; i < n; i++) {
        x = x * 6364136223846793005ull + 1442695040888963407ull;
        uint64_t d = (x >> 33) | 1;
        acc += x / d + x % (i + 3);
        if (acc > x) acc ^= x >> 7;
    }
    return (unsigned)(acc ^ (acc >> 32));
}
