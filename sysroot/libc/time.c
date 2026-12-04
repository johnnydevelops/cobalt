#include "internal.h"
#include <time.h>
#include <sys/time.h>
#include <string.h>
#include <stdio.h>
#include <errno.h>

double __cobalt_now(void) LUAU_IMPORT("function() return os.time() end");
double __cobalt_clock(void) LUAU_IMPORT("function() return os.clock() end");

clock_t clock(void) { return (clock_t)(__cobalt_clock() * CLOCKS_PER_SEC); }
time_t time(time_t *t) {
    time_t now = (time_t)__cobalt_now();
    if (t) *t = now;
    return now;
}
double difftime(time_t a, time_t b) { return (double)(a - b); }
int clock_gettime(clockid_t id, struct timespec *ts) {
    double s = id == CLOCK_MONOTONIC ? __cobalt_clock() : __cobalt_now();
    ts->tv_sec = (time_t)s;
    ts->tv_nsec = (long)((s - (double)ts->tv_sec) * 1e9);
    return 0;
}
int timespec_get(struct timespec *ts, int base) { clock_gettime(CLOCK_REALTIME, ts); return base; }
int gettimeofday(struct timeval *tv, void *tz) {
    (void)tz;
    double s = __cobalt_now();
    tv->tv_sec = (time_t)s;
    tv->tv_usec = 0;
    return 0;
}
int nanosleep(const struct timespec *a, struct timespec *b) { (void)a; (void)b; return 0; }

static int is_leap(long long y) { return (y % 4 == 0 && y % 100 != 0) || y % 400 == 0; }
static const int mdays[] = {31, 28, 31, 30, 31, 30, 31, 31, 30, 31, 30, 31};

struct tm *gmtime_r(const time_t *restrict t, struct tm *restrict tm) {
    long long s = *t, days = s / 86400, rem = s % 86400;
    if (rem < 0) { rem += 86400; days--; }
    tm->tm_hour = (int)(rem / 3600);
    tm->tm_min = (int)(rem % 3600 / 60);
    tm->tm_sec = (int)(rem % 60);
    tm->tm_wday = (int)((days % 7 + 11) % 7); /* 1970-01-01 was a Thursday */
    long long y = 1970;
    for (;;) {
        int yd = is_leap(y) ? 366 : 365;
        if (days < 0) { y--; days += is_leap(y) ? 366 : 365; continue; }
        if (days < yd) break;
        days -= yd; y++;
    }
    tm->tm_year = (int)(y - 1900);
    tm->tm_yday = (int)days;
    int m = 0;
    while (1) {
        int md = mdays[m] + (m == 1 && is_leap(y));
        if (days < md) break;
        days -= md; m++;
    }
    tm->tm_mon = m;
    tm->tm_mday = (int)days + 1;
    tm->tm_isdst = 0;
    tm->tm_gmtoff = 0;
    tm->tm_zone = "UTC";
    return tm;
}
struct tm *localtime_r(const time_t *restrict t, struct tm *restrict tm) { return gmtime_r(t, tm); }
struct tm *gmtime(const time_t *t) { static struct tm tm; return gmtime_r(t, &tm); }
struct tm *localtime(const time_t *t) { static struct tm tm; return gmtime_r(t, &tm); }
time_t timegm(struct tm *tm) {
    long long y = tm->tm_year + 1900LL, mon = tm->tm_mon;
    y += mon / 12; mon %= 12;
    if (mon < 0) { mon += 12; y--; }
    long long days = 0;
    for (long long k = 1970; k < y; k++) days += is_leap(k) ? 366 : 365;
    for (long long k = y; k < 1970; k++) days -= is_leap(k) ? 366 : 365;
    for (int m = 0; m < mon; m++) days += mdays[m] + (m == 1 && is_leap(y));
    days += tm->tm_mday - 1;
    time_t t = (time_t)(((days * 24 + tm->tm_hour) * 60 + tm->tm_min) * 60 + tm->tm_sec);
    gmtime_r(&t, tm);
    return t;
}
time_t mktime(struct tm *tm) { return timegm(tm); }

static const char *wday[] = {"Sunday", "Monday", "Tuesday", "Wednesday", "Thursday", "Friday", "Saturday"};
static const char *month[] = {"January", "February", "March", "April", "May", "June", "July", "August", "September", "October", "November", "December"};

size_t strftime(char *restrict s, size_t max, const char *restrict fmt, const struct tm *restrict tm) {
    size_t n = 0;
    char b[64];
    for (const char *p = fmt; *p; p++) {
        const char *add = b;
        b[0] = 0;
        if (*p != '%') { b[0] = *p; b[1] = 0; }
        else switch (*++p) {
            case 'a': snprintf(b, sizeof b, "%.3s", wday[tm->tm_wday % 7]); break;
            case 'A': add = wday[tm->tm_wday % 7]; break;
            case 'b': case 'h': snprintf(b, sizeof b, "%.3s", month[tm->tm_mon % 12]); break;
            case 'B': add = month[tm->tm_mon % 12]; break;
            case 'c': snprintf(b, sizeof b, "%.3s %.3s %2d %02d:%02d:%02d %d", wday[tm->tm_wday % 7], month[tm->tm_mon % 12], tm->tm_mday, tm->tm_hour, tm->tm_min, tm->tm_sec, tm->tm_year + 1900); break;
            case 'd': snprintf(b, sizeof b, "%02d", tm->tm_mday); break;
            case 'e': snprintf(b, sizeof b, "%2d", tm->tm_mday); break;
            case 'D': snprintf(b, sizeof b, "%02d/%02d/%02d", tm->tm_mon + 1, tm->tm_mday, tm->tm_year % 100); break;
            case 'F': snprintf(b, sizeof b, "%d-%02d-%02d", tm->tm_year + 1900, tm->tm_mon + 1, tm->tm_mday); break;
            case 'H': snprintf(b, sizeof b, "%02d", tm->tm_hour); break;
            case 'I': snprintf(b, sizeof b, "%02d", tm->tm_hour % 12 ? tm->tm_hour % 12 : 12); break;
            case 'j': snprintf(b, sizeof b, "%03d", tm->tm_yday + 1); break;
            case 'm': snprintf(b, sizeof b, "%02d", tm->tm_mon + 1); break;
            case 'M': snprintf(b, sizeof b, "%02d", tm->tm_min); break;
            case 'n': add = "\n"; break;
            case 'p': add = tm->tm_hour < 12 ? "AM" : "PM"; break;
            case 'S': snprintf(b, sizeof b, "%02d", tm->tm_sec); break;
            case 't': add = "\t"; break;
            case 'T': case 'X': snprintf(b, sizeof b, "%02d:%02d:%02d", tm->tm_hour, tm->tm_min, tm->tm_sec); break;
            case 'R': snprintf(b, sizeof b, "%02d:%02d", tm->tm_hour, tm->tm_min); break;
            case 'u': snprintf(b, sizeof b, "%d", tm->tm_wday ? tm->tm_wday : 7); break;
            case 'w': snprintf(b, sizeof b, "%d", tm->tm_wday); break;
            case 'x': snprintf(b, sizeof b, "%02d/%02d/%02d", tm->tm_mon + 1, tm->tm_mday, tm->tm_year % 100); break;
            case 'y': snprintf(b, sizeof b, "%02d", tm->tm_year % 100); break;
            case 'Y': snprintf(b, sizeof b, "%d", tm->tm_year + 1900); break;
            case 'z': add = "+0000"; break;
            case 'Z': add = "UTC"; break;
            case '%': add = "%"; break;
            default: return 0;
        }
        size_t l = strlen(add);
        if (n + l >= max) return 0;
        memcpy(s + n, add, l);
        n += l;
    }
    s[n] = 0;
    return n;
}
char *asctime(const struct tm *tm) {
    static char b[32];
    strftime(b, sizeof b, "%a %b %e %H:%M:%S %Y\n", tm);
    return b;
}
char *ctime(const time_t *t) { return asctime(localtime(t)); }
