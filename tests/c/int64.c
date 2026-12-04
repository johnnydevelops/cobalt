#include "test.h"
static volatile long long vl[] = {0, 1, -1, 123456789012345LL, -98765432109876LL, 9223372036854775807LL, -9223372036854775807LL - 1, 4294967296LL, 4294967295LL, -4294967296LL};
int main(void) {
    for (int i = 0; i < 10; i++) {
        for (int j = 0; j < 10; j++) {
            long long a = vl[i], b = vl[j];
            unsigned long long ua = (unsigned long long)a, ub = (unsigned long long)b;
            put_i64((long long)(ua + ub)); putchar(' ');
            put_i64((long long)(ua - ub)); putchar(' ');
            put_i64((long long)(ua * ub)); putchar(' ');
            if (b && !(b == -1 && a == -9223372036854775807LL - 1)) { put_i64(a / b); putchar(' '); put_i64(a % b); putchar(' '); }
            if (ub) { put_u64(ua / ub); putchar(' '); put_u64(ua % ub); putchar(' '); }
            put_i64(a < b); put_i64(ua < ub); put_i64(a == b); put_i64(a >= b); putchar(' ');
            put_hex(ua & ub); putchar(' '); put_hex(ua | ub); putchar(' '); put_hex(ua ^ ub); putchar(' ');
            put_hex(ua << (j * 7 % 64)); putchar(' '); put_hex(ua >> (i * 5 % 64)); putchar(' '); put_i64(a >> (j * 6 % 64));
            nl();
        }
        long long a = vl[i];
        put_f64((double)a / 1e6); putchar(' '); put_i64((int)a); putchar(' '); put_u64((unsigned)a); putchar(' ');
        put_i64((long long)(double)(a >> 20)); putchar(' '); put_i64(__builtin_popcountll((unsigned long long)a));
        putchar(' '); put_i64(a ? __builtin_clzll((unsigned long long)a) : -1); putchar(' '); put_i64(a ? __builtin_ctzll((unsigned long long)a) : -1);
        nl();
    }
    unsigned long long x = 88172645463325252ULL;
    for (int i = 0; i < 1000; i++) { x ^= x << 13; x ^= x >> 7; x ^= x << 17; }
    put_hex(x); nl();
    return 0;
}
