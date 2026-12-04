#include <stdio.h>
#include <stdint.h>
#include <inttypes.h>
#include <limits.h>
int main(void) {
    int ints[] = {0, 1, -1, 42, -42, INT_MAX, INT_MIN, 255, 1000000};
    const char *fmts[] = {"%d", "%5d", "%-5d|", "%05d", "%+d", "% d", "%x", "%X", "%#x", "%o", "%#o", "%u", "%.3d", "%8.3d", "%-8.3d|", "%hhd", "%hd", "%hhu", "%c"};
    for (unsigned f = 0; f < sizeof fmts / sizeof *fmts; f++) {
        for (unsigned i = 0; i < sizeof ints / sizeof *ints; i++) {
            if (fmts[f][1] == 'c' && (ints[i] < 32 || ints[i] > 126)) continue;
            printf(fmts[f], ints[i]);
            putchar(' ');
        }
        putchar('\n');
    }
    long long ll[] = {0, -1, 1234567890123456789LL, LLONG_MIN, LLONG_MAX};
    for (int i = 0; i < 5; i++) printf("%lld %llu %llx %20lld|%-20lld|\n", ll[i], (unsigned long long)ll[i], (unsigned long long)ll[i], ll[i], ll[i]);
    printf("%" PRId64 " %" PRIu32 " %" PRIx64 "\n", (int64_t)-77, (uint32_t)4000000000u, (uint64_t)0xdeadbeefcafeULL);
    double ds[] = {0, -0.0, 1, -1.5, 3.14159265358979, 1e10, 1.5e-7, 123456.789, 0.1, 2.5, 1e300, -1e-300};
    const char *dfmt[] = {"%f", "%.2f", "%10.3f", "%-10.1f|", "%e", "%.3E", "%g", "%.10g", "%G", "%#g", "%+.0f", "%012.4f"};
    for (unsigned f = 0; f < sizeof dfmt / sizeof *dfmt; f++) {
        for (unsigned i = 0; i < sizeof ds / sizeof *ds; i++) { printf(dfmt[f], ds[i]); putchar(' '); }
        putchar('\n');
    }
    printf("[%s] [%10s] [%-10s] [%.2s] [%*d] [%-*d] [%.*f]\n", "str", "right", "left", "trunc", 6, 42, 6, 42, 3, 2.71828);
    printf("%%literal%% %5c|%-3c|\n", 'x', 'y');
    char buf[16];
    int n = snprintf(buf, sizeof buf, "%s-%d-%s", "abcdefgh", 12345, "overflowing");
    printf("%d [%s]\n", n, buf);
    int cnt;
    printf("abc%n def\n", &cnt);
    printf("count=%d\n", cnt);
    printf("%p %p\n", (void *)0, (void *)0x1234);
    return 0;
}
