/* Signed comparisons of pointers: musl encodes timer_t as a pointer with the top bit set and
 * tests it with (intptr_t)t < 0, which LLVM turns into `icmp slt ptr`. */
#include <stdint.h>
#include <stdio.h>
#include <limits.h>
struct td { int pad[3]; int timer_id; };
__attribute__((noinline)) static void *encode(struct td *td) { return (void *)(INTPTR_MIN | (uintptr_t)td >> 1); }
__attribute__((noinline)) static int decode(void *t) {
    if ((intptr_t)t < 0) {
        struct td *td = (void *)((uintptr_t)t << 1);
        return td->timer_id & INT_MAX;
    }
    return -1;
}
int main(void) {
    static struct td x = {{0, 0, 0}, 5};
    void *t = encode(&x);
    printf("neg %d decoded %d\n", (intptr_t)t < 0, decode(t));
    return 0;
}
