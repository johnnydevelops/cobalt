#ifndef _TIME_H
#define _TIME_H
#include <_cobalt_defs.h>
#define __need_size_t
#define __need_NULL
#include <stddef.h>
_COBALT_BEGIN
typedef long long time_t;
typedef long clock_t;
typedef int clockid_t;
#define CLOCKS_PER_SEC 1000000L
#define CLOCK_REALTIME 0
#define CLOCK_MONOTONIC 1
#define TIME_UTC 1
struct tm { int tm_sec, tm_min, tm_hour, tm_mday, tm_mon, tm_year, tm_wday, tm_yday, tm_isdst; long tm_gmtoff; const char *tm_zone; };
struct timespec { time_t tv_sec; long tv_nsec; };
clock_t clock(void);
time_t time(time_t *);
double difftime(time_t, time_t);
time_t mktime(struct tm *);
time_t timegm(struct tm *);
struct tm *gmtime(const time_t *);
struct tm *localtime(const time_t *);
struct tm *gmtime_r(const time_t *__restrict, struct tm *__restrict);
struct tm *localtime_r(const time_t *__restrict, struct tm *__restrict);
size_t strftime(char *__restrict, size_t, const char *__restrict, const struct tm *__restrict);
char *asctime(const struct tm *);
char *ctime(const time_t *);
int clock_gettime(clockid_t, struct timespec *);
int timespec_get(struct timespec *, int);
int nanosleep(const struct timespec *, struct timespec *);
typedef struct __cobalt_locale *locale_t;
static inline size_t strftime_l(char *__restrict s, size_t n, const char *__restrict f, const struct tm *__restrict t, locale_t l) { (void)l; return strftime(s, n, f, t); }
_COBALT_END
#endif
