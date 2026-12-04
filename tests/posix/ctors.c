/* static constructors run after the C library is initialized (they can start threads) */
#include <pthread.h>
#include <stdio.h>
#include <stdlib.h>

static int ready, from_thread;
static pthread_t t;
static void *worker(void *arg) { from_thread = *(int *)arg; return 0; }

__attribute__((constructor)) static void early(void) {
    static int v = 42;
    ready = getenv("COBALT_DEFINITELY_UNSET") == NULL;
    if (pthread_create(&t, 0, worker, &v)) { printf("pthread_create failed in a constructor\n"); exit(1); }
}

int main(void) {
    pthread_join(t, 0);
    printf("ready=%d from_thread=%d\n", ready, from_thread);
    return 0;
}
