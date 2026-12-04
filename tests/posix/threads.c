/* pthreads on Cobalt's cooperative scheduler (built with --posix) */
#include <pthread.h>
#include <semaphore.h>
#include <stdio.h>
#include <unistd.h>
#include <time.h>

static pthread_mutex_t lock = PTHREAD_MUTEX_INITIALIZER;
static pthread_cond_t cond = PTHREAD_COND_INITIALIZER;
static int counter, ready_count, go;
static sem_t sem;
static __thread int tls_value;

static void *worker(void *arg) {
    int id = (int)(long)arg;
    tls_value = id * 10;
    pthread_mutex_lock(&lock);
    ready_count++;
    pthread_cond_broadcast(&cond);
    while (!go) pthread_cond_wait(&cond, &lock);
    pthread_mutex_unlock(&lock);
    for (int i = 0; i < 1000; i++) {
        pthread_mutex_lock(&lock);
        counter++;
        pthread_mutex_unlock(&lock);
        if (i % 100 == 0) sched_yield();
    }
    sem_post(&sem);
    return (void *)(long)(tls_value + id);
}

static void *sleeper(void *arg) {
    (void)arg;
    struct timespec ts = {0, 20 * 1000 * 1000};
    nanosleep(&ts, 0);
    return (void *)7;
}

int main(void) {
    enum { N = 4 };
    pthread_t t[N];
    sem_init(&sem, 0, 0);
    tls_value = -1;
    for (int i = 0; i < N; i++) pthread_create(&t[i], 0, worker, (void *)(long)i);
    pthread_mutex_lock(&lock);
    while (ready_count < N) pthread_cond_wait(&cond, &lock);
    go = 1;
    pthread_cond_broadcast(&cond);
    pthread_mutex_unlock(&lock);
    for (int i = 0; i < N; i++) sem_wait(&sem);
    long sum = 0;
    for (int i = 0; i < N; i++) {
        void *r;
        pthread_join(t[i], &r);
        sum += (long)r;
    }
    printf("counter=%d joined=%ld main_tls=%d\n", counter, sum, tls_value);
    pthread_t s;
    pthread_create(&s, 0, sleeper, 0);
    void *r;
    pthread_join(s, &r);
    printf("sleeper=%ld\n", (long)r);
    return 0;
}
