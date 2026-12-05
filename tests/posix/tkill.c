/* tkill ends a thread's wait with EINTR (sleeps, reads, condition waits keep going on their
 * own: musl retries those), so that the thread gets to handle the signal */
#define _GNU_SOURCE
#include <errno.h>
#include <pthread.h>
#include <signal.h>
#include <stdio.h>
#include <sys/syscall.h>
#include <time.h>
#include <unistd.h>

static volatile int tid, woke, err;

static void on_usr1(int s) { (void)s; }

static void *sleeper(void *arg) {
    (void)arg;
    tid = (int)syscall(SYS_gettid);
    struct timespec ts = {30, 0};
    int r = nanosleep(&ts, 0);
    err = r == -1 ? errno : 0;
    woke = 1;
    return 0;
}

int main(void) {
    struct sigaction sa = {0};
    sa.sa_handler = on_usr1; /* no SA_RESTART: the sleep ends */
    sigaction(SIGUSR1, &sa, 0);
    pthread_t t;
    pthread_create(&t, 0, sleeper, 0);
    while (!tid) sched_yield();
    struct timespec small = {0, 10 * 1000 * 1000};
    nanosleep(&small, 0);
    long r = syscall(SYS_tkill, tid, SIGUSR1);
    pthread_join(t, 0);
    printf("tkill: %ld, woke: %d, EINTR: %d\n", r, woke, err == EINTR);
    printf("no such thread: %d\n", syscall(SYS_tkill, 99999, SIGUSR1) == -1 && errno == ESRCH);
    return 0;
}
