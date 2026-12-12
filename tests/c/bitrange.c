/* Bit operations on values of known ranges (bytes, halves, signed bytes), which the emitter
 * may turn into plain arithmetic: masks, shifts, complements, rotates, and their mixes. */
#include <stdio.h>
#include <stdint.h>

static volatile int8_t s8[] = {0, 1, -1, 127, -128, 77, -77};
static volatile uint8_t u8[] = {0, 1, 255, 128, 127, 0x5a};
static volatile int16_t s16[] = {0, -1, 32767, -32768, 1234, -4321};
static volatile uint16_t u16[] = {0, 1, 65535, 32768, 0x1234};
static volatile int32_t s32[] = {0, -1, 2147483647, -2147483647 - 1, 123456789, -987654321};
static volatile uint32_t u32[] = {0, 1, 4294967295u, 2147483648u, 0xdeadbeefu};

static uint32_t rotl(uint32_t x, int n) { return (x << n) | (x >> (32 - n)); }

int main(void) {
    uint32_t acc = 0;
    for (unsigned i = 0; i < sizeof s8; i++) {
        int x = s8[i];
        uint32_t a = (uint32_t)(x & 0xff), b = (uint32_t)(x & 7), c = (uint32_t)(x >> 3), d = (uint32_t)~x;
        uint32_t e = (uint32_t)x << 5, f = ((uint32_t)x >> 1), g = (uint32_t)(x | 0), h = (uint32_t)(x ^ 0);
        printf("s8 %d: %u %u %u %u %u %u %u %u\n", x, a, b, c, d, e, f, g, h);
        acc = acc * 31 + a + b + c + d + e + f + g + h;
    }
    for (unsigned i = 0; i < sizeof u8; i++) {
        unsigned x = u8[i];
        unsigned a = x & 0x0f, b = x >> 4, c = x << 24, d = ~x, e = (x << 4) & 0xff, f = rotl(x, 28);
        int g = (int)(x << 24) >> 28, h = (int8_t)x >> 2;
        printf("u8 %u: %u %u %u %u %u %u %d %d\n", x, a, b, c, d, e, f, g, h);
        acc = acc * 31 + a + b + c + d + e + f + (unsigned)g + (unsigned)h;
    }
    for (unsigned i = 0; i < sizeof s16 / sizeof *s16; i++) {
        int x = s16[i];
        unsigned a = x & 0xffff, b = (unsigned)x >> 16, c = (unsigned)(x << 16), d = ~(unsigned)x & 0xffff;
        int e = x >> 15, f = (x & 0x7fff) >> 7;
        printf("s16 %d: %u %u %u %u %d %d\n", x, a, b, c, d, e, f);
        acc = acc * 31 + a + b + c + d + (unsigned)e + (unsigned)f;
    }
    for (unsigned i = 0; i < sizeof u16 / sizeof *u16; i++) {
        unsigned x = u16[i];
        unsigned a = x << 16, b = x << 15, c = ~x, d = x >> 9, e = (x * 3) & 0x3ff, f = (x + 0x7fff) >> 16;
        printf("u16 %u: %u %u %u %u %u %u\n", x, a, b, c, d, e, f);
        acc = acc * 31 + a + b + c + d + e + f;
    }
    for (unsigned i = 0; i < sizeof s32 / sizeof *s32; i++) {
        int x = s32[i];
        unsigned a = x & 0xff, b = (unsigned)x >> 31, c = (unsigned)(x >> 31), d = ~(unsigned)x, e = (unsigned)x << 1;
        int f = x >> 7, g = (x & 0x7fffffff) >> 30;
        printf("s32 %d: %u %u %u %u %u %d %d\n", x, a, b, c, d, e, f, g);
        acc = acc * 31 + a + b + c + d + e + (unsigned)f + (unsigned)g;
    }
    for (unsigned i = 0; i < sizeof u32 / sizeof *u32; i++) {
        uint32_t x = u32[i];
        uint32_t a = x & 0xffff, b = x >> 16, c = (x >> 16) & 0xff, d = ~x, e = (x & 0xff) << 24, f = (x >> 8) << 8;
        printf("u32 %u: %u %u %u %u %u %u\n", x, a, b, c, d, e, f);
        acc = acc * 31 + a + b + c + d + e + f;
    }
    printf("acc %u\n", acc);
    return 0;
}
