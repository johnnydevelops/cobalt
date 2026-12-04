#include "test.h"
typedef __int128 i128; typedef unsigned __int128 u128;
static volatile long long seed[] = {1234567890123LL, -987654321LL, 0x7fffffffffffffffLL, 3};
static void put_u128(u128 v) { char b[48]; int n = 0; do { b[n++] = (char)('0' + (int)(v % 10)); v /= 10; } while (v); while (n) putchar(b[--n]); }
static void put_i128(i128 v) { if (v < 0) { putchar('-'); put_u128((u128)0 - (u128)v); } else put_u128((u128)v); }
struct Flags { unsigned a : 3; signed b : 5; unsigned c : 12; unsigned long long d : 40; signed e : 7; };
static volatile int fi[] = {5, -9, 4000, 77};
int main(void) {
    i128 a = (i128)seed[0] * seed[1];
    u128 b = (u128)seed[2] * (u128)seed[2];
    put_i128(a); nl(); put_u128(b); nl();
    put_i128(a / seed[3]); nl(); put_i128(a % 1000007); nl();
    put_u128(b >> 70); nl(); put_u128(b << 3 >> 3); nl();
    put_i128(-a >> 5); nl();
    put_i64(a < (i128)b); put_i64((u128)a > b); put_i64(a == a); nl();
    u128 f = 1; for (int i = 1; i <= 30; i++) f *= (u128)i; put_u128(f); nl();
    put_f64((double)(b >> 64)); nl();
    struct Flags fl = {0};
    for (int i = 0; i < 4; i++) {
        fl.a += (unsigned)fi[i]; fl.b = fi[i]; fl.c ^= (unsigned)fi[i] * 7u; fl.d = fl.d * 31 + (unsigned)fi[i]; fl.e -= fi[i];
        put_u64(fl.a); putchar(' '); put_i64(fl.b); putchar(' '); put_u64(fl.c); putchar(' '); put_u64(fl.d); putchar(' '); put_i64(fl.e); nl();
    }
    SHOW("sizeof flags", sizeof(struct Flags));
    union U { unsigned u; float f; unsigned char c[4]; short s[2]; } u;
    u.u = 0x3f800001u + (unsigned)fi[0];
    put_f64(u.f); putchar(' '); put_u64(u.c[0]); putchar(' '); put_u64(u.c[3]); putchar(' '); put_i64(u.s[1]); nl();
    return 0;
}
