// u32 bit mixing (sha256-like rounds)
#include <cobalt.h>
#include <stdint.h>
static inline uint32_t rotr(uint32_t x, int n) { return (x >> n) | (x << (32 - n)); }
COBALT_EXPORT(bench) unsigned bench(unsigned rounds) {
    uint32_t s[8] = {0x6a09e667u, 0xbb67ae85u, 0x3c6ef372u, 0xa54ff53au, 0x510e527fu, 0x9b05688cu, 0x1f83d9abu, 0x5be0cd19u};
    for (uint32_t r = 0; r < rounds; r++) {
        uint32_t a = s[0], b = s[1], c = s[2], d = s[3], e = s[4], f = s[5], g = s[6], h = s[7];
        uint32_t s1 = rotr(e, 6) ^ rotr(e, 11) ^ rotr(e, 25);
        uint32_t ch = (e & f) ^ (~e & g);
        uint32_t t1 = h + s1 + ch + r + 0x428a2f98u;
        uint32_t s0 = rotr(a, 2) ^ rotr(a, 13) ^ rotr(a, 22);
        uint32_t maj = (a & b) ^ (a & c) ^ (b & c);
        uint32_t t2 = s0 + maj;
        s[7] = g; s[6] = f; s[5] = e; s[4] = d + t1; s[3] = c; s[2] = b; s[1] = a; s[0] = t1 + t2;
    }
    uint32_t acc = 0;
    for (int i = 0; i < 8; i++) acc ^= s[i];
    return acc;
}
