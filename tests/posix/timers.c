/* POSIX timers: SIGEV_THREAD runs the callback on musl's helper thread, which waits for the
 * expiry in sigwaitinfo. */
#include <signal.h>
#include <stdio.h>
#include <time.h>

static volatile int fired;
static const char *seen;

static void tick(union sigval v) {
    fired++;
    seen = v.sival_ptr;
}

int main(void) {
    struct sigevent ev = {0};
    ev.sigev_notify = SIGEV_THREAD;
    ev.sigev_notify_function = tick;
    ev.sigev_value.sival_ptr = "hello";
    timer_t t;
    if (timer_create(CLOCK_MONOTONIC, &ev, &t)) {
        perror("timer_create");
        return 1;
    }
    struct itimerspec its = {{0, 20000000}, {0, 20000000}};
    timer_settime(t, 0, &its, 0);
    struct itimerspec cur;
    timer_gettime(t, &cur);
    printf("armed: %d, interval %ld ms\n", cur.it_value.tv_sec > 0 || cur.it_value.tv_nsec > 0, cur.it_interval.tv_nsec / 1000000);
    struct timespec ts = {0, 150000000};
    nanosleep(&ts, 0);
    timer_delete(t);
    printf("fired at least 3 times: %d, value %s\n", fired >= 3, seen ? seen : "(none)");
    return 0;
}
