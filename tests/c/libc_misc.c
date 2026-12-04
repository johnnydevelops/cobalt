#include <stdio.h>
#include <stdlib.h>
#include <string.h>
#include <setjmp.h>
#include <time.h>
#include <math.h>
#include <assert.h>
#include <unistd.h>
static jmp_buf env, env2;
static int depth;
__attribute__((noinline)) static void thrower(int n) {
    if (n == 0) longjmp(env, 7);
    depth++;
    thrower(n - 1);
}
__attribute__((noinline)) static int nested(void) {
    if (setjmp(env2) == 0) { longjmp(env2, 0); }
    return 99;
}
static void on_exit_handler(void) { printf("atexit ran\n"); }
int main(void) {
    volatile int attempts = 0;
    int r = setjmp(env);
    attempts++;
    if (r == 0) thrower(5);
    printf("r=%d attempts=%d depth=%d\n", r, attempts, depth);
    printf("nested=%d\n", nested());
    for (int k = 0; k < 3; k++) { jmp_buf b; int v = setjmp(b); if (v < 3 && v == k) { if (!v) longjmp(b, k + 1); } printf("k=%d v=%d\n", k, v); }
    /* a name per process: native runs of this test at several optimization levels run at once */
    char path[64];
    snprintf(path, sizeof path, "/tmp/cobalt_test_%d.txt", (int)getpid());
    FILE *f = fopen(path, "w");
    fprintf(f, "line one %d\nline two %.2f\n", 1, 2.5);
    fputs("third\n", f);
    fclose(f);
    f = fopen(path, "r");
    char line[64];
    while (fgets(line, sizeof line, f)) printf("read: %s", line);
    printf("eof=%d\n", feof(f));
    fclose(f);
    f = fopen(path, "a"); fputs("appended\n", f); fclose(f);
    f = fopen(path, "r"); fseek(f, 0, SEEK_END); long sz = ftell(f); rewind(f);
    char *all = malloc((size_t)sz + 1); size_t got = fread(all, 1, (size_t)sz, f); all[got] = 0; fclose(f);
    printf("size=%ld got=%zu last=%s", sz, got, strrchr(all, 'a') - 2);
    remove(path);
    printf("gone=%d\n", fopen(path, "r") == 0);
    time_t t = 1700000000;
    struct tm *tm = gmtime(&t);
    char tb[64]; strftime(tb, sizeof tb, "%Y-%m-%d %H:%M:%S %a %b %j", tm);
    printf("%s %d\n", tb, tm->tm_wday);
    struct tm in = {0}; in.tm_year = 124; in.tm_mon = 1; in.tm_mday = 29; in.tm_hour = 12;
    printf("timegm=%lld\n", (long long)timegm(&in));
    double ip; double fp = modf(-3.75, &ip);
    int e; double m = frexp(48.0, &e);
    printf("%.2f %.2f %.4f %d %.4f %.4f %.4f\n", fp, ip, m, e, ldexp(0.75, 4), hypot(3, 4), cbrt(27.0));
    printf("%.6f %.6f %.6f %.6f\n", expm1(1e-8) * 1e8, log1p(0.5), asinh(1.0), erf(0.5));
    printf("%d %d %d\n", isnan(NAN), isinf(-INFINITY), signbit(-0.0) != 0);
    assert(1 + 1 == 2);
    atexit(on_exit_handler);
    printf("end of main\n");
    return 3;
}
