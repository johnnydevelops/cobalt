/* GCC vector extensions (scalarized lane by lane), and saturating 64-bit arithmetic */
#include "test.h"
#include <string.h>

typedef unsigned char u8x16 __attribute__((vector_size(16)));
typedef int i32x4 __attribute__((vector_size(16)));
typedef unsigned u32x4 __attribute__((vector_size(16)));
typedef long long i64x2 __attribute__((vector_size(16)));
typedef float f32x4 __attribute__((vector_size(16)));
typedef double f64x2 __attribute__((vector_size(16)));
typedef short i16x8 __attribute__((vector_size(16)));

static volatile int V = 3;

__attribute__((noinline)) static u8x16 xtime(u8x16 x) {
    /* AES-style: multiply each byte by 2 in GF(2^8) */
    u8x16 hi = (u8x16)((x >> 7) & 1);
    return (x << 1) ^ (hi * 0x1b);
}

__attribute__((noinline)) static i32x4 mix(i32x4 a, i32x4 b) {
    i32x4 m = a > b; /* lane masks: -1 or 0 */
    return (a & m) | (b & ~m);
}

__attribute__((noinline)) static i32x4 rev(i32x4 a) { return __builtin_shufflevector(a, a, 3, 2, 1, 0); }
__attribute__((noinline)) static i32x4 interleave(i32x4 a, i32x4 b) { return __builtin_shufflevector(a, b, 0, 4, 1, 5); }
__attribute__((noinline)) static int lane(i32x4 a, int i) { return a[i]; }
__attribute__((noinline)) static i32x4 set_lane(i32x4 a, int i, int v) { a[i] = v; return a; }
__attribute__((noinline)) static unsigned long long u64_satsub(unsigned long long a, unsigned long long b) { return a > b ? a - b : 0; }
__attribute__((noinline)) static unsigned long long u64_satadd(unsigned long long a, unsigned long long b) {
    unsigned long long r = a + b;
    return r < a ? ~0ull : r;
}

int main(void) {
    u8x16 x;
    for (int i = 0; i < 16; i++) x[i] = (unsigned char)(i * 37 + V);
    u8x16 y = xtime(xtime(x));
    unsigned h = 0;
    for (int i = 0; i < 16; i++) h = h * 31 + y[i];
    SHOWU("xtime", h);

    i32x4 a = {1, -5, 7, V}, b = {2, -9, 7, -V};
    i32x4 m = mix(a, b);
    for (int i = 0; i < 4; i++) SHOW("mix", m[i]);
    i32x4 r = rev(a), il = interleave(a, b);
    for (int i = 0; i < 4; i++) { SHOW("rev", r[i]); SHOW("il", il[i]); }
    SHOW("lane", lane(a, V - 1) + lane(b, V));
    i32x4 s = set_lane(a, V - 2, 100);
    for (int i = 0; i < 4; i++) SHOW("set", s[i]);

    i32x4 prod = a * b + (a >> 1) - (b / 2);
    for (int i = 0; i < 4; i++) SHOW("arith", prod[i]);
    u32x4 ua = (u32x4)a;
    u32x4 ushr = ua >> 3;
    for (int i = 0; i < 4; i++) SHOWU("ushr", ushr[i]);

    /* reinterpret: 4 x i32 as 2 x i64 and as 16 bytes */
    i64x2 w = (i64x2)a;
    SHOW("w0", w[0]); SHOW("w1", w[1]);
    u8x16 bytes = (u8x16)a;
    unsigned bh = 0;
    for (int i = 0; i < 16; i++) bh = bh * 7 + bytes[i];
    SHOWU("bytes", bh);
    i16x8 halves = (i16x8)b;
    for (int i = 0; i < 8; i += 3) SHOW("half", halves[i]);

    f32x4 f = {1.5f, -2.25f, 3.0f, (float)V};
    f32x4 g = f * f - f / 2;
    for (int i = 0; i < 4; i++) SHOWF("f32", g[i]);
    f64x2 d = {0.5, (double)V};
    d = d * d + 1.0;
    SHOWF("f64", d[0] + d[1]);
    i32x4 conv = __builtin_convertvector(f, i32x4);
    for (int i = 0; i < 4; i++) SHOW("conv", conv[i]);

    /* lane loops LLVM may turn into reductions */
    int sum = 0, mx = -1000;
    for (int i = 0; i < 4; i++) { sum += prod[i]; if (m[i] > mx) mx = m[i]; }
    SHOW("sum", sum); SHOW("max", mx);
    int anyneg = 0;
    for (int i = 0; i < 4; i++) anyneg |= a[i] < 0;
    SHOW("anyneg", anyneg);

    unsigned long long big = 0xFFFFFFFF00000000ull + (unsigned)V;
    SHOWU("satsub1", (unsigned)(u64_satsub(big, 5) >> 32)); SHOWU("satsub2", (unsigned)u64_satsub(5, big));
    SHOWU("satadd1", (unsigned)(u64_satadd(big, big) >> 1)); SHOWU("satadd2", (unsigned)u64_satadd(big, 7));
    return 0;
}
