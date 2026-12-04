/* stdio reads with readv: on an empty pipe whose writer is another thread, it waits instead
 * of failing with EAGAIN (and errno stays clean). */
#include <errno.h>
#include <pthread.h>
#include <stdio.h>
#include <time.h>
#include <unistd.h>

static int fds[2];

static void *writer(void *arg) {
    (void)arg;
    struct timespec ts = {0, 20000000};
    nanosleep(&ts, 0);
    write(fds[1], "late line\n", 10);
    close(fds[1]);
    return 0;
}

int main(void) {
    pipe(fds);
    pthread_t t;
    pthread_create(&t, 0, writer, 0);
    FILE *f = fdopen(fds[0], "r");
    char line[64];
    errno = 0;
    while (fgets(line, sizeof line, f)) printf("got: %s", line);
    printf("error flag %d, errno %d\n", ferror(f), errno == ENOENT ? 0 : errno);
    pthread_join(t, 0);
    return 0;
}
