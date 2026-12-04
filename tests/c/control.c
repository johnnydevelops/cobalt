#include "test.h"
static volatile int K = 3;
typedef int (*binop)(int, int);
static int add(int a, int b) { return a + b; }
static int sub(int a, int b) { return a - b; }
static int mul(int a, int b) { return a * b; }
static binop ops[] = {add, sub, mul};
static const char *word(int k) {
    switch (k) {
    case 0: return "zero"; case 1: return "one"; case 2: return "two"; case 5: return "five";
    case 100: return "hundred"; case -1: return "minus one"; default: return "other";
    }
}
static int classify(int c) {
    switch (c) {
    case 'a': case 'e': case 'i': case 'o': case 'u': return 1;
    case ' ': return 2;
    default: return c >= '0' && c <= '9' ? 3 : 0;
    }
}
static int sum_va(int n, ...) {
    __builtin_va_list ap; __builtin_va_start(ap, n);
    int s = 0;
    for (int i = 0; i < n; i++) s += __builtin_va_arg(ap, int);
    __builtin_va_end(ap);
    return s;
}
static double avg_va(int n, ...) {
    __builtin_va_list ap; __builtin_va_start(ap, n);
    double s = 0;
    for (int i = 0; i < n; i++) s += __builtin_va_arg(ap, double);
    long long extra = __builtin_va_arg(ap, long long);
    __builtin_va_end(ap);
    return s / n + (double)extra;
}
static int even(int n); static int odd(int n) { return n == 0 ? 0 : even(n - 1); } static int even(int n) { return n == 0 ? 1 : odd(n - 1); }
int main(void) {
    for (int k = -2; k < 7; k++) { put_str(word(k)); putchar(' '); } put_str(word(100)); nl();
    const char *s = "the 42 quick brown foxes";
    int counts[4] = {0, 0, 0, 0};
    for (; *s; s++) counts[classify(*s)]++;
    for (int i = 0; i < 4; i++) { put_i64(counts[i]); putchar(' '); } nl();
    for (int i = 0; i < 3; i++) { put_i64(ops[i](7, K)); putchar(' '); } nl();
    binop f = K > 2 ? mul : add; SHOW("fp", f(6, 7));
    SHOW("va", sum_va(5, 1, 2, 3, 4, K));
    SHOWF("vad", avg_va(3, 1.5, 2.5, 3.5, 1000000000000LL));
    SHOW("even", even(K * 11)); SHOW("odd", odd(K * 11));
    int x = 0;
    for (int i = 0; i < 100; i++) { if (i % 7 == 3) continue; if (i > 60 + K) break; x += i; }
    SHOW("brk", x);
    int y = 0; int i = 0;
  again:
    y += i * i; i++;
    if (i < 10) goto again;
    SHOW("goto", y);
    _Bool b = K & 1; SHOW("bool", b + (K > 5) + !b);
    return K == 3 ? 0 : 1;
}
