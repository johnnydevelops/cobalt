/* the base of a program with a load group (extra.c, linked with --lazy=): split into small
 * chunks, extra.c's are loaded the first time it is called, from whichever thread */
#include <pthread.h>
#include <stdio.h>
#include <unistd.h>

int extra_sum(int n);
int (*extra_ptr(void))(int);
int extra_twin(int x);
int extra_getopt(int argc, char **argv);

/* the same body as extra_twin: merging copies must keep this one (the base's) */
__attribute__((noinline)) int base_twin(int x) { return x * 7 + 3; }

static void *worker(void *arg) {
    int n = (int)(long)arg;
    return (void *)(long)extra_sum(n);
}

int main(void) {
    printf("base: %d\n", base_twin(1));
    pthread_t t[2];
    for (long i = 0; i < 2; i++) pthread_create(&t[i], 0, worker, (void *)(10 + i));
    for (int i = 0; i < 2; i++) {
        void *r;
        pthread_join(t[i], &r);
        printf("thread %d: %ld\n", i, (long)r);
    }
    int (*f)(int) = extra_ptr();
    printf("pointer: %d %d\n", f(5), f == extra_ptr());
    printf("twins: %d %d\n", base_twin(2), extra_twin(2));
    char *argv[] = {"x", "-a", "word", 0};
    printf("getopt: %d\n", extra_getopt(3, argv));
    return 0;
}
