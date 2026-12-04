// sort of pseudo-random data (qsort with a comparison callback)
#include <cobalt.h>
#include <stdint.h>
#include <stdlib.h>
static int cmp(const void *a, const void *b) {
    uint32_t x = *(const uint32_t *)a, y = *(const uint32_t *)b;
    return (x > y) - (x < y);
}
COBALT_EXPORT(bench) unsigned bench(unsigned n) {
    uint32_t *v = malloc(n * sizeof *v);
    for (uint32_t i = 0; i < n; i++) v[i] = (i * 2654435761u) ^ (i >> 3);
    qsort(v, n, sizeof *v, cmp);
    uint32_t r = v[n / 2];
    free(v);
    return r;
}
