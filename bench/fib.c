// recursive calls: call/return overhead
#include <cobalt.h>
static unsigned fib(unsigned n) { return n < 2 ? n : fib(n - 1) + fib(n - 2); }
COBALT_EXPORT(bench) unsigned bench(unsigned n) {
    unsigned (*volatile f)(unsigned) = fib;
    return f(n);
}
