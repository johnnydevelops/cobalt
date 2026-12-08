/* A value read from a call through a pointer to a function that returns nothing (GTK calls a
 * void signal handler where it wants a gboolean). Undefined in C, a register's leftover
 * natively: it must at least be a number, whatever its value. */
#include <stdio.h>

static int calls;
static void handler(void *w) { (void)w; calls++; }

int main(void) {
    int (*f)(void *) = (int (*)(void *))handler;
    volatile int r = f(0);
    printf("%d %d\n", (r & 0) + 1, calls);
    return 0;
}
