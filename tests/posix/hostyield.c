/* The main thread may call host functions that yield (task.wait, Lune's stdio) while other
 * threads exist; Cobalt's own threads block and resume around it. */
#include <pthread.h>
#include <stdio.h>
#include <time.h>

#ifdef __COBALT__
#include <cobalt.h>
double host_wait(void) LUAU_IMPORT("function() local t = require('@lune/task') return t.wait(0) end");
#else
static double host_wait(void) { return 0; }
#endif

static volatile int ticks;

static void *work(void *arg) {
    (void)arg;
    for (int i = 0; i < 3; i++) {
        ticks++;
        struct timespec ts = {0, 1000000};
        nanosleep(&ts, 0);
    }
    return 0;
}

int main(void) {
    pthread_t a;
    pthread_create(&a, 0, work, 0);
    int ok = 0;
    for (int i = 0; i < 3; i++) ok += host_wait() >= 0;
    pthread_join(a, 0);
    printf("host waits %d, thread ticks %d\n", ok, ticks);
    return 0;
}
