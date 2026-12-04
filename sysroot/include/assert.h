#include <_cobalt_defs.h>
#undef assert
#ifdef NDEBUG
#define assert(e) ((void)0)
#else
_COBALT_BEGIN
_COBALT_NORETURN void __assert_fail(const char *, const char *, int, const char *);
_COBALT_END
#define assert(e) ((e) ? (void)0 : __assert_fail(#e, __FILE__, __LINE__, __func__))
#endif
#if !defined(__cplusplus) && __STDC_VERSION__ >= 201112L && !defined(static_assert)
#define static_assert _Static_assert
#endif
