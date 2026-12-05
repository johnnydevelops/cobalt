#include <stdio.h>
#include <unistd.h>

static int sq(int x) { return x * x; }
int extra_sum(int n) {
    volatile int s = 0;
    for (int i = 1; i <= n; i++) s += i;
    return s;
}
int (*extra_ptr(void))(int) { return sq; }
__attribute__((noinline)) int extra_twin(int x) { return x * 7 + 3; }
int extra_getopt(int argc, char **argv) {
    int c, n = 0;
    while ((c = getopt(argc, argv, "a")) != -1) n += c == 'a';
    return n * 10 + (argc - optind);
}
