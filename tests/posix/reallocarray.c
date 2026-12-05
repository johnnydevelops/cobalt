/* reallocarray: grows like realloc, and fails on overflow instead of wrapping */
#define _GNU_SOURCE
#include <errno.h>
#include <stdint.h>
#include <stdio.h>
#include <stdlib.h>

int main(void) {
    int *a = reallocarray(0, 4, sizeof *a);
    for (int i = 0; i < 4; i++) a[i] = i * i;
    a = reallocarray(a, 1000, sizeof *a);
    a[999] = 7;
    printf("kept: %d %d %d %d, end %d\n", a[0], a[1], a[2], a[3], a[999]);
    errno = 0;
    void *b = reallocarray(a, SIZE_MAX / 2, 4);
    printf("overflow: %s, errno ENOMEM: %d\n", b ? "allocated" : "null", errno == ENOMEM);
    free(a);
    return 0;
}
