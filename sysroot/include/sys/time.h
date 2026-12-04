#ifndef _SYS_TIME_H
#define _SYS_TIME_H
#include <time.h>
_COBALT_BEGIN
struct timeval { time_t tv_sec; long tv_usec; };
int gettimeofday(struct timeval *, void *);
_COBALT_END
#endif
