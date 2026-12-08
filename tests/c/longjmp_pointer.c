/* longjmp through a function pointer (libpng keeps it in a field: png_set_longjmp_fn) */
#include <setjmp.h>
#include <stdio.h>

static jmp_buf env;
static void (*volatile jump)(jmp_buf, int) = longjmp;

static void deep(int n) {
    if (n == 0) jump(env, 42);
    deep(n - 1);
}

int main(void) {
    int r = setjmp(env);
    if (r == 0) {
        deep(5);
        printf("not reached\n");
    }
    printf("came back with %d\n", r);
    return 0;
}
