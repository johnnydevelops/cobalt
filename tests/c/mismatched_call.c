/* A call through a prototype that doesn't match the function's (configure's link checks do it
 * on purpose: char f(); ... f()). Undefined behaviour, but it compiles and links. */
#include <stdio.h>

void nothing(void) { printf("in nothing\n"); }

int main(void) {
    char (*f)(void) = (char (*)(void))nothing;
    volatile int x = 0;
    if (x) f(); /* (not run: what it returns is undefined) */
    printf("linked\n");
    return 0;
}
