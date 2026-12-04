/* <cobalt/fiber.h> (natively: ucontext) — symmetric switches between fibers and the main context */
#include <stdio.h>
#include <stdlib.h>
#ifdef __COBALT__
#include <cobalt/fiber.h>
typedef cobalt_fiber fiber;
static void fiber_make(fiber *f, void (*fn)(void *), void *arg, void *stack, size_t n) { cobalt_fiber_init(f, fn, arg, stack, n); }
static void fiber_main(fiber *f) { cobalt_fiber_init_current(f); }
static void fiber_swap(fiber *a, fiber *b) { cobalt_fiber_swap(a, b); }
#else
#include <ucontext.h>
typedef ucontext_t fiber;
static void fiber_make(fiber *f, void (*fn)(void *), void *arg, void *stack, size_t n) {
    getcontext(f);
    f->uc_stack.ss_sp = stack;
    f->uc_stack.ss_size = n;
    f->uc_link = 0;
    makecontext(f, (void (*)(void))fn, 1, arg);
}
static void fiber_main(fiber *f) { (void)f; }
static void fiber_swap(fiber *a, fiber *b) { swapcontext(a, b); }
#endif

static fiber main_ctx, ping_ctx, pong_ctx;
static int log_pos;
static char trace[256];

static void note(char c) { trace[log_pos++] = c; }

static void pong(void *arg) {
    int n = *(int *)arg;
    for (int i = 0; i < n; i++) {
        note('o');
        fiber_swap(&pong_ctx, &ping_ctx);
    }
    note('E');
    fiber_swap(&pong_ctx, &main_ctx);
    abort();
}

static void ping(void *arg) {
    int n = *(int *)arg;
    long local_sum = 0;
    for (int i = 0; i < n; i++) {
        note('i');
        local_sum += i; /* lives on this fiber's own stack across switches */
        fiber_swap(&ping_ctx, &pong_ctx);
    }
    printf("ping sum=%ld\n", local_sum);
    note('M');
    fiber_swap(&ping_ctx, &main_ctx);
    abort();
}

int main(void) {
    static char s1[64 * 1024], s2[64 * 1024];
    int n = 4;
    fiber_main(&main_ctx);
    fiber_make(&ping_ctx, ping, &n, s1, sizeof s1);
    fiber_make(&pong_ctx, pong, &n, s2, sizeof s2);
    note('<');
    fiber_swap(&main_ctx, &ping_ctx); /* runs until ping returns to main */
    note('>');
    fiber_swap(&main_ctx, &pong_ctx); /* pong finishes its last round */
    note('.');
    trace[log_pos] = 0;
    printf("trace=%s\n", trace);
    return 0;
}
