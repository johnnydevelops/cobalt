/* __builtin_*_overflow with operands of mixed signedness (clang computes in i33 and the like) */
#include <stdio.h>
#include <stdint.h>

__attribute__((noinline)) static int mul_iu(int a, unsigned b, int *r) { return __builtin_mul_overflow(a, b, r); }
__attribute__((noinline)) static int mul_ui(unsigned a, int b, unsigned *r) { return __builtin_mul_overflow(a, b, r); }
__attribute__((noinline)) static int add_iu(int a, unsigned b, int *r) { return __builtin_add_overflow(a, b, r); }
__attribute__((noinline)) static int sub_ui(unsigned a, int b, int *r) { return __builtin_sub_overflow(a, b, r); }
__attribute__((noinline)) static int mul_ll(long long a, unsigned b, int *r) { return __builtin_mul_overflow(a, b, r); }

int main(void) {
    int vi[] = {0, 1, -1, 7, -7, 65535, -65536, 2147483647, -2147483647 - 1, 46341};
    unsigned vu[] = {0, 1, 2, 3, 65536, 2147483648u, 4294967295u, 46341};
    for (unsigned i = 0; i < sizeof vi / sizeof *vi; i++) {
        for (unsigned j = 0; j < sizeof vu / sizeof *vu; j++) {
            int r1 = 0, r3 = 0, r4 = 0, r5 = 0;
            unsigned r2 = 0;
            int o1 = mul_iu(vi[i], vu[j], &r1);
            int o2 = mul_ui(vu[j], vi[i], &r2);
            int o3 = add_iu(vi[i], vu[j], &r3);
            int o4 = sub_ui(vu[j], vi[i], &r4);
            int o5 = mul_ll((long long)vi[i] * 3, vu[j], &r5);
            printf("%d %u: %d/%d %u/%d %d/%d %d/%d %d/%d\n", vi[i], vu[j], r1, o1, r2, o2, r3, o3, r4, o4, r5, o5);
        }
    }
    return 0;
}
