/* Thread stacks are freed when threads are joined: 200 threads with the default 8 MiB stack
 * would not fit in memory otherwise. */
#include <pthread.h>
#include <stdio.h>

static void *work(void *arg) {
    volatile char buf[4096];
    buf[0] = (char)(long)arg;
    return (void *)(long)(buf[0] * 2);
}

int main(void) {
    long total = 0;
    for (long i = 0; i < 200; i++) {
        pthread_t t;
        void *r;
        if (pthread_create(&t, 0, work, (void *)(i % 50))) {
            printf("pthread_create failed at %ld\n", i);
            return 1;
        }
        pthread_join(t, &r);
        total += (long)r;
    }
    printf("joined 200 threads, total %ld\n", total);
    return 0;
}
