/* malloc_usable_size: at least what was asked for, and the memory is all usable */
#include <malloc.h>
#include <stdio.h>
#include <string.h>

int main(void) {
    int ok = 1;
    for (size_t n = 1; n < 5000; n = n * 3 + 1) {
        char *p = malloc(n);
        size_t u = malloc_usable_size(p);
        memset(p, 'x', u);
        ok &= u >= n;
        free(p);
    }
    printf("usable sizes ok: %d, null: %zu\n", ok, malloc_usable_size(0));
    return 0;
}
