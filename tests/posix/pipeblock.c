/* A blocking read on an empty pipe waits for a writer (another thread) instead of failing. */
#include <pthread.h>
#include <stdio.h>
#include <string.h>
#include <time.h>
#include <unistd.h>

static int fds[2];

static void *writer(void *arg) {
    (void)arg;
    struct timespec ts = {0, 20 * 1000 * 1000};
    for (int i = 0; i < 3; i++) {
        nanosleep(&ts, 0);
        char msg[16];
        int n = snprintf(msg, sizeof msg, "chunk %d;", i);
        write(fds[1], msg, (size_t)n);
    }
    close(fds[1]);
    return 0;
}

int main(void) {
    if (pipe(fds)) return 1;
    pthread_t t;
    pthread_create(&t, 0, writer, 0);
    char buf[64];
    size_t total = 0;
    for (;;) {
        long n = read(fds[0], buf + total, sizeof buf - 1 - total);
        if (n < 0) { perror("read"); return 1; }
        if (n == 0) break;
        total += (size_t)n;
    }
    buf[total] = 0;
    printf("read %zu bytes: %s\n", total, buf);
    pthread_join(t, 0);
    return 0;
}
