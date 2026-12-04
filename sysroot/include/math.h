#ifndef _MATH_H
#define _MATH_H
#include <_cobalt_defs.h>
_COBALT_BEGIN
typedef double double_t;
typedef float float_t;
#define HUGE_VAL __builtin_huge_val()
#define HUGE_VALF __builtin_huge_valf()
#define HUGE_VALL __builtin_huge_vall()
#define INFINITY __builtin_inff()
#define NAN __builtin_nanf("")
#define FP_NAN 0
#define FP_INFINITE 1
#define FP_ZERO 2
#define FP_SUBNORMAL 3
#define FP_NORMAL 4
#define FP_ILOGB0 (-2147483647 - 1)
#define FP_ILOGBNAN (-2147483647 - 1)
#define MATH_ERRNO 1
#define MATH_ERREXCEPT 2
#define math_errhandling 2
#define M_E 2.7182818284590452354
#define M_LOG2E 1.4426950408889634074
#define M_LOG10E 0.43429448190325182765
#define M_LN2 0.69314718055994530942
#define M_LN10 2.30258509299404568402
#define M_PI 3.14159265358979323846
#define M_PI_2 1.57079632679489661923
#define M_PI_4 0.78539816339744830962
#define M_1_PI 0.31830988618379067154
#define M_2_PI 0.63661977236758134308
#define M_2_SQRTPI 1.12837916709551257390
#define M_SQRT2 1.41421356237309504880
#define M_SQRT1_2 0.70710678118654752440
#define fpclassify(x) __builtin_fpclassify(FP_NAN, FP_INFINITE, FP_NORMAL, FP_SUBNORMAL, FP_ZERO, x)
#define isfinite(x) __builtin_isfinite(x)
#define isinf(x) __builtin_isinf_sign(x)
#define isnan(x) __builtin_isnan(x)
#define isnormal(x) __builtin_isnormal(x)
#define signbit(x) __builtin_signbit(x)
#define isgreater(x, y) __builtin_isgreater(x, y)
#define isgreaterequal(x, y) __builtin_isgreaterequal(x, y)
#define isless(x, y) __builtin_isless(x, y)
#define islessequal(x, y) __builtin_islessequal(x, y)
#define islessgreater(x, y) __builtin_islessgreater(x, y)
#define isunordered(x, y) __builtin_isunordered(x, y)
#define _COBALT_MATH1(f) double f(double); float f##f(float); long double f##l(long double);
#define _COBALT_MATH2(f) double f(double, double); float f##f(float, float); long double f##l(long double, long double);
_COBALT_MATH1(acos) _COBALT_MATH1(asin) _COBALT_MATH1(atan) _COBALT_MATH2(atan2)
_COBALT_MATH1(cos) _COBALT_MATH1(sin) _COBALT_MATH1(tan)
_COBALT_MATH1(acosh) _COBALT_MATH1(asinh) _COBALT_MATH1(atanh)
_COBALT_MATH1(cosh) _COBALT_MATH1(sinh) _COBALT_MATH1(tanh)
_COBALT_MATH1(exp) _COBALT_MATH1(exp2) _COBALT_MATH1(expm1)
_COBALT_MATH1(log) _COBALT_MATH1(log10) _COBALT_MATH1(log1p) _COBALT_MATH1(log2) _COBALT_MATH1(logb)
_COBALT_MATH1(cbrt) _COBALT_MATH1(sqrt) _COBALT_MATH2(hypot) _COBALT_MATH2(pow)
_COBALT_MATH1(erf) _COBALT_MATH1(erfc) _COBALT_MATH1(lgamma) _COBALT_MATH1(tgamma)
_COBALT_MATH1(ceil) _COBALT_MATH1(floor) _COBALT_MATH1(nearbyint) _COBALT_MATH1(rint) _COBALT_MATH1(round) _COBALT_MATH1(trunc)
_COBALT_MATH1(fabs) _COBALT_MATH2(fmod) _COBALT_MATH2(remainder) _COBALT_MATH2(copysign) _COBALT_MATH2(nextafter)
_COBALT_MATH2(fdim) _COBALT_MATH2(fmax) _COBALT_MATH2(fmin)
double fma(double, double, double); float fmaf(float, float, float); long double fmal(long double, long double, long double);
double frexp(double, int *); float frexpf(float, int *); long double frexpl(long double, int *);
double ldexp(double, int); float ldexpf(float, int); long double ldexpl(long double, int);
double scalbn(double, int); float scalbnf(float, int); long double scalbnl(long double, int);
double scalbln(double, long); float scalblnf(float, long);
double modf(double, double *); float modff(float, float *); long double modfl(long double, long double *);
double remquo(double, double, int *); float remquof(float, float, int *);
int ilogb(double); int ilogbf(float);
long lround(double); long lroundf(float); long long llround(double); long long llroundf(float);
long lrint(double); long lrintf(float); long long llrint(double); long long llrintf(float);
double nan(const char *); float nanf(const char *);
_COBALT_END
#endif
