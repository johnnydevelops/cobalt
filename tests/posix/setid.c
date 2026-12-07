/* setgid and setuid with other threads running (musl's __synccall) */
#include <pthread.h>
#include <stdio.h>
#include <unistd.h>

static volatile int stop;
static void *idle(void *arg) {
    (void)arg;
    while (!stop) usleep(1000);
    return 0;
}

int main(void) {
    pthread_t t;
    pthread_create(&t, 0, idle, 0);
    usleep(5000);
    printf("setgid: %d\n", setgid(getgid()));
    printf("setuid: %d\n", setuid(getuid()));
    stop = 1;
    pthread_join(t, 0);
    puts("done");
    return 0;
}
