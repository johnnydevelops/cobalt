#ifndef _FENV_H
#define _FENV_H
typedef int fenv_t;
typedef int fexcept_t;
#define FE_TONEAREST 0
#define FE_ALL_EXCEPT 0
static inline int fegetround(void) { return FE_TONEAREST; }
static inline int fesetround(int r) { return r != FE_TONEAREST; }
static inline int feclearexcept(int e) { (void)e; return 0; }
static inline int fetestexcept(int e) { (void)e; return 0; }
#endif
