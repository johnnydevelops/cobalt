/* Math functions that aren't runtime builtins (sin, exp, pow, floor... map straight to Luau's
 * math library). */
#include "internal.h"
#include <math.h>
#include <stdint.h>
#include <string.h>

double __cobalt_frexp_m(double x) LUAU_IMPORT("function(x) local m = math.frexp(x) return m end");
int __cobalt_frexp_e(double x) LUAU_IMPORT("function(x) local _, e = math.frexp(x) return e end");

static uint64_t bits(double x) { uint64_t u; memcpy(&u, &x, 8); return u; }
static double from_bits(uint64_t u) { double x; memcpy(&x, &u, 8); return x; }

double frexp(double x, int *e) {
    if (x == 0 || x != x || x == HUGE_VAL || x == -HUGE_VAL) { *e = 0; return x; }
    *e = __cobalt_frexp_e(x);
    return __cobalt_frexp_m(x);
}
float frexpf(float x, int *e) { return (float)frexp(x, e); }
long double frexpl(long double x, int *e) { return frexp(x, e); }
double scalbn(double x, int n) { return ldexp(x, n); }
float scalbnf(float x, int n) { return (float)ldexp(x, n); }
long double scalbnl(long double x, int n) { return ldexp(x, n); }
double scalbln(double x, long n) { return ldexp(x, (int)n); }
float scalblnf(float x, long n) { return (float)ldexp(x, (int)n); }
double modf(double x, double *ip) {
    double t = trunc(x);
    *ip = t;
    if (x == HUGE_VAL || x == -HUGE_VAL) return copysign(0.0, x);
    return copysign(x - t, x);
}
float modff(float x, float *ip) { double d; float r = (float)modf(x, &d); *ip = (float)d; return r; }
long double modfl(long double x, long double *ip) { double d; double r = modf(x, &d); *ip = d; return r; }
double expm1(double x) {
    if (fabs(x) < 1e-5) return x + x * x / 2 + x * x * x / 6;
    return exp(x) - 1;
}
double log1p(double x) {
    if (fabs(x) < 1e-4) return x - x * x / 2 + x * x * x / 3;
    return log(1 + x);
}
double asinh(double x) { double a = fabs(x); double r = log(a + sqrt(a * a + 1)); return x < 0 ? -r : r; }
double acosh(double x) { return log(x + sqrt(x * x - 1)); }
double atanh(double x) { return 0.5 * log1p(2 * x / (1 - x)); }
double erf(double x) {
    /* Abramowitz & Stegun 7.1.26 refined with a series near zero */
    double a = fabs(x);
    if (a < 0.5) {
        double t = x * x, s = x, term = x;
        for (int n = 1; n < 30; n++) { term *= -t / n; s += term / (2 * n + 1); }
        return 1.1283791670955126 * s;
    }
    double t = 1 / (1 + 0.5 * a);
    double y = 1 - t * exp(-a * a - 1.26551223 + t * (1.00002368 + t * (0.37409196 + t * (0.09678418 + t * (-0.18628806 + t * (0.27886807 + t * (-1.13520398 + t * (1.48851587 + t * (-0.82215223 + t * 0.17087277)))))))));
    return x < 0 ? -y : y;
}
double erfc(double x) { return 1 - erf(x); }
static const double lanczos[] = {0.99999999999980993, 676.5203681218851, -1259.1392167224028, 771.32342877765313,
                                 -176.61502916214059, 12.507343278686905, -0.13857109526572012, 9.9843695780195716e-6, 1.5056327351493116e-7};
double tgamma(double x) {
    if (x < 0.5) return M_PI / (sin(M_PI * x) * tgamma(1 - x));
    x -= 1;
    double a = lanczos[0], t = x + 7.5;
    for (int i = 1; i < 9; i++) a += lanczos[i] / (x + i);
    return sqrt(2 * M_PI) * pow(t, x + 0.5) * exp(-t) * a;
}
double lgamma(double x) {
    if (x < 0.5) return log(M_PI / fabs(sin(M_PI * x))) - lgamma(1 - x);
    x -= 1;
    double a = lanczos[0], t = x + 7.5;
    for (int i = 1; i < 9; i++) a += lanczos[i] / (x + i);
    return 0.5 * log(2 * M_PI) + (x + 0.5) * log(t) - t + log(a);
}
double remainder(double x, double y) { return x - y * rint(x / y); }
double remquo(double x, double y, int *q) { double n = rint(x / y); *q = (int)n; return x - y * n; }
float remquof(float x, float y, int *q) { return (float)remquo(x, y, q); }
double nextafter(double x, double y) {
    if (x != x || y != y) return x + y;
    if (x == y) return y;
    if (x == 0) return y > 0 ? from_bits(1) : -from_bits(1);
    uint64_t u = bits(x);
    if ((x < y) == (x > 0)) u++; else u--;
    return from_bits(u);
}
double logb(double x) { if (x == 0) return -HUGE_VAL; int e; frexp(x, &e); return e - 1; }
int ilogb(double x) { if (x == 0 || x != x) return FP_ILOGB0; int e; frexp(x, &e); return e - 1; }
int ilogbf(float x) { return ilogb(x); }
double nan(const char *s) { (void)s; return NAN; }
float nanf(const char *s) { (void)s; return NAN; }
double fma(double a, double b, double c) { return a * b + c; }
float fmaf(float a, float b, float c) { return (float)((double)a * b + c); }
long double fmal(long double a, long double b, long double c) { return a * b + c; }

#define F1(f) float f##f(float x) { return (float)f(x); } long double f##l(long double x) { return f(x); }
#define F2(f) float f##f(float x, float y) { return (float)f(x, y); } long double f##l(long double x, long double y) { return f(x, y); }
F1(expm1) F1(log1p) F1(asinh) F1(acosh) F1(atanh) F1(erf) F1(erfc) F1(tgamma) F1(lgamma) F1(logb)
F2(remainder) F2(nextafter)
