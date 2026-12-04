/* 64-bit variadic arguments (8-aligned) after the stack pointer of a thread and a fiber starts */
#include <pthread.h>
#include <stdio.h>
#include <string.h>
#ifdef __COBALT__
#include <cobalt/fiber.h>
#endif
static volatile unsigned long long A = 0x1000, B = 0x80000000ull, C = 0x123456789abcdefull;
__attribute__((noinline)) static void show(const char *who) {
    char pad[3];
    memset(pad, 0, sizeof pad);
    printf("%s: %llx %llx %llx%s aligned=%d\n", who, A, B, C, pad, ((unsigned long)__builtin_frame_address(0) & 7) == 0);
}
static void *th(void *a) { show("thread"); return a; }
#ifdef __COBALT__
static cobalt_fiber m, f;
static void fib(void *a) { (void)a; show("fiber"); cobalt_fiber_swap(&f, &m); }
#endif
int main(void) {
    show("main");
    pthread_t t; pthread_create(&t, 0, th, 0); pthread_join(t, 0);
#ifdef __COBALT__
    static char stack[16384];
    cobalt_fiber_init_current(&m);
    cobalt_fiber_init(&f, fib, 0, stack + 4, sizeof stack - 4);
    cobalt_fiber_swap(&m, &f);
#else
    show("fiber");
#endif
    return 0;
}
