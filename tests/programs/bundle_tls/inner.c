/* A bundle's own thread-local (hidden by objcopy -G): each thread has its copy, in the
 * thread-local image (it used to be laid out with the data, past each thread's copy). */
#include <pthread.h>
#include <stdio.h>

static _Thread_local int mine[8];

static void *work(void *arg) {
    int id = (int)(long)arg;
    for (int i = 0; i < 8; i++) mine[i] = id * 10 + i;
    sched_yield();
    int sum = 0;
    for (int i = 0; i < 8; i++) sum += mine[i];
    return (void *)(long)sum;
}

int inner_entry(void) {
    pthread_t t[2];
    for (int i = 0; i < 2; i++) pthread_create(&t[i], 0, work, (void *)(long)(i + 1));
    for (int i = 0; i < 8; i++) mine[i] = 100;
    for (int i = 0; i < 2; i++) {
        void *r;
        pthread_join(t[i], &r);
        printf("thread %d: %ld\n", i + 1, (long)r);
    }
    printf("main: %d\n", mine[0] + mine[7]);
    return 0;
}
