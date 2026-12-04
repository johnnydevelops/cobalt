#include "test.h"
/* volatile inputs keep clang from folding everything at compile time */
static volatile int vi[] = {7, -7, 3, -3, 2147483647, -2147483647 - 1, 0, 1, 100000, -45678};
static volatile unsigned vu[] = {7, 3, 4294967295u, 2147483648u, 0, 1, 65535, 123456789};

/* bit select ((x & m) combined with (y & ~m)), also inside reassociated sums */
__attribute__((noinline)) static unsigned bitsel(unsigned x, unsigned y, unsigned m, unsigned k) {
    unsigned s1 = (x & m) + k + (y & ~m);
    unsigned s2 = (x & m) | (y & ~m);
    unsigned s3 = (~m & y) ^ (m & x);
    unsigned s4 = k + (x & m) + (x >> 3) + (y & ~m) + 0x428a2f98u;
    int t = (int)(x & m) + (int)(y & ~m); /* signed sum of disjoint parts */
    return s1 * 3u + s2 * 5u + s3 * 7u + s4 * 11u + (unsigned)(t >> 1);
}
__attribute__((noinline)) static unsigned bitsel_loop(unsigned n) {
    unsigned e = 0x510e527fu, f = 0x9b05688cu, g = 0x1f83d9abu, h = 0;
    for (unsigned r = 0; r < n; r++) {
        unsigned ch = (e & f) ^ (~e & g);
        h = h + ch + r;
        g = f; f = e; e = h ^ (e >> 7);
    }
    return h ^ e ^ f ^ g;
}
int main(void) {
    for (int i = 0; i < 10; i++) {
        for (int j = 0; j < 10; j++) {
            int a = vi[i], b = vi[j];
            unsigned ua = (unsigned)a, ub = (unsigned)b;
            put_i64(a); putchar(' '); put_i64(b); putchar(':');
            putchar(' '); put_i64((int)(ua + ub));
            putchar(' '); put_i64((int)(ua - ub));
            putchar(' '); put_i64((int)(ua * ub));
            if (b != 0 && !(a == -2147483647 - 1 && b == -1)) {
                putchar(' '); put_i64(a / b);
                putchar(' '); put_i64(a % b);
            }
            if (ub) { putchar(' '); put_u64(ua / ub); putchar(' '); put_u64(ua % ub); }
            putchar(' '); put_i64(a < b); put_i64(ua < ub); put_i64(a == b);
            putchar(' '); put_i64(a & b); putchar(' '); put_i64(a | b); putchar(' '); put_i64(a ^ b);
            putchar(' '); put_i64(a >> (j & 31)); putchar(' '); put_u64(ua >> (j & 31)); putchar(' '); put_u64(ua << (i & 31));
            putchar(' '); put_i64(~a);
            nl();
        }
    }
    for (int i = 0; i < 8; i++) {
        unsigned x = vu[i];
        unsigned char c = (unsigned char)x; signed char sc = (signed char)x;
        unsigned short s = (unsigned short)x; short ss = (short)x;
        put_u64(x); putchar(' '); put_u64(c); putchar(' '); put_i64(sc); putchar(' ');
        put_u64(s); putchar(' '); put_i64(ss); putchar(' ');
        put_i64((signed char)(sc * 3 + 100)); putchar(' '); put_u64((unsigned char)(c * 7 + 200)); putchar(' ');
        put_i64((short)(ss * 9)); putchar(' '); put_u64((unsigned short)(s << 3));
        nl();
    }
    for (int i = 0; i < 8; i++)
        for (int j = 0; j < 8; j++) {
            put_u64(bitsel(vu[i], vu[j], vu[(i + j) % 8], vu[(i * 3 + j) % 8])); putchar(' ');
            put_u64(bitsel((unsigned)vi[i], (unsigned)vi[j], vu[(i + 2 * j) % 8], 0)); nl();
        }
    put_u64(bitsel_loop(1000 + (unsigned)vu[0])); nl();
    return 0;
}
