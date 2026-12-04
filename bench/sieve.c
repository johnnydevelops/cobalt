// count primes below n with a byte sieve
#include <cobalt.h>
#include <stdlib.h>
#include <string.h>
COBALT_EXPORT(bench) unsigned bench(unsigned n) {
    unsigned char *v = malloc(n);
    memset(v, 1, n);
    v[0] = v[1] = 0;
    for (unsigned i = 2; i * i < n; i++)
        if (v[i])
            for (unsigned j = i * i; j < n; j += i) v[j] = 0;
    unsigned c = 0;
    for (unsigned k = 0; k < n; k++) c += v[k];
    free(v);
    return c;
}
