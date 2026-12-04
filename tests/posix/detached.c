/* Detached threads free their own stacks when they exit (musl's __unmapself). */
#include <pthread.h>
#include <stdio.h>
#include <time.h>

static volatile int finished;

static void *work(void *arg) {
    finished += (int)(long)arg;
    return 0;
}

int main(void) {
    pthread_attr_t attr;
    pthread_attr_init(&attr);
    pthread_attr_setdetachstate(&attr, PTHREAD_CREATE_DETACHED);
    for (int i = 1; i <= 150; i++) { /* 150 x 8 MiB stacks: only fits if they are freed */
        pthread_t t;
        if (pthread_create(&t, &attr, work, (void *)1L)) {
            printf("pthread_create failed at %d\n", i);
            return 1;
        }
        struct timespec ts = {0, 100000};
        while (finished < i) nanosleep(&ts, 0);
    }
    printf("%d detached threads finished\n", finished);
    return 0;
}
