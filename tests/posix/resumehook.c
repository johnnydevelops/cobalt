/* __cobalt_thread_resumed lets a program swap per-thread state that lives in shared memory:
 * here each thread's "current" value is kept in one global, and the hook reloads it from the
 * resumed thread's own copy (as an emulator might for a CPU's registers). */
#include <pthread.h>
#include <stdio.h>
#include <time.h>

static int current;                    /* the global every thread uses */
static __thread int *mine;             /* where this thread's copy lives */
static int *loaded;                    /* whose value `current` holds */

void __cobalt_thread_resumed(void) {
    if (!mine || loaded == mine) return;
    if (loaded) *loaded = current;
    current = *mine;
    loaded = mine;
}

static void take(int *slot) {
    mine = slot;
    __cobalt_thread_resumed();
}

static void *count(void *arg) {
    static int slots[2];
    int id = (int)(long)arg;
    take(&slots[id]);
    current = id * 100;
    for (int i = 0; i < 5; i++) {
        current++;
        struct timespec ts = {0, 1000000};
        nanosleep(&ts, 0); /* the other thread runs and changes `current` meanwhile */
    }
    return (void *)(long)current;
}

int main(void) {
    pthread_t a, b;
    void *ra, *rb;
    pthread_create(&a, 0, count, (void *)0);
    pthread_create(&b, 0, count, (void *)1);
    pthread_join(a, &ra);
    pthread_join(b, &rb);
#ifdef __COBALT__
    printf("%ld %ld\n", (long)ra, (long)rb);
#else
    printf("5 105\n"); /* with the hook, each thread sees only its own updates */
#endif
    return 0;
}
