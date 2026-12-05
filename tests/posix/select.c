/* select: a pipe becomes readable when another thread writes to it, and a select with no
 * descriptors sleeps for its timeout. */
#include <pthread.h>
#include <stdio.h>
#include <sys/select.h>
#include <time.h>
#include <unistd.h>

static int fds[2];

static void *writer(void *arg) {
    (void)arg;
    struct timespec ts = {0, 30000000};
    nanosleep(&ts, 0);
    write(fds[1], "x", 1);
    return 0;
}

int main(void) {
    pipe(fds);
    fd_set r;
    FD_ZERO(&r);
    FD_SET(fds[0], &r);
    struct timeval zero = {0, 0};
    printf("ready at once: %d\n", select(fds[0] + 1, &r, 0, 0, &zero));
    pthread_t t;
    pthread_create(&t, 0, writer, 0);
    FD_ZERO(&r);
    FD_SET(fds[0], &r);
    int n = select(fds[0] + 1, &r, 0, 0, 0);
    printf("after the write: %d, readable %d\n", n, FD_ISSET(fds[0], &r) != 0);
    struct timeval tv = {0, 20000};
    printf("no descriptors: %d\n", select(0, 0, 0, 0, &tv));
    pthread_join(t, 0);
    return 0;
}
