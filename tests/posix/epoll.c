/* epoll and blocking poll with timeouts, and a thread waking a waiter through a pipe */
#include <poll.h>
#include <pthread.h>
#include <stdio.h>
#include <string.h>
#include <sys/epoll.h>
#include <sys/eventfd.h>
#include <time.h>
#include <unistd.h>

static int pipefd[2];

static void *writer(void *arg) {
    (void)arg;
    struct timespec ts = {0, 30 * 1000 * 1000};
    nanosleep(&ts, 0);
    write(pipefd[1], "wake", 4);
    return 0;
}

static double now(void) {
    struct timespec ts;
    clock_gettime(CLOCK_MONOTONIC, &ts);
    return ts.tv_sec + ts.tv_nsec * 1e-9;
}

int main(void) {
    pipe(pipefd);
    int efd = eventfd(0, EFD_NONBLOCK);
    int ep = epoll_create1(EPOLL_CLOEXEC);
    struct epoll_event ev = {.events = EPOLLIN, .data.u64 = 0x1122334455667788ull};
    printf("ctl add pipe=%d\n", epoll_ctl(ep, EPOLL_CTL_ADD, pipefd[0], &ev));
    ev.data.u64 = 7;
    printf("ctl add eventfd=%d\n", epoll_ctl(ep, EPOLL_CTL_ADD, efd, &ev));
    struct epoll_event out[4];
    printf("nothing ready=%d\n", epoll_wait(ep, out, 4, 0));
    double t0 = now();
    int r = epoll_wait(ep, out, 4, 20);
    printf("timeout=%d waited_enough=%d\n", r, now() - t0 >= 0.015);
    unsigned long long one = 1;
    write(efd, &one, 8);
    r = epoll_wait(ep, out, 4, -1);
    printf("eventfd ready=%d data=%llu\n", r, (unsigned long long)out[0].data.u64);
    read(efd, &one, 8);
    /* the epoll fd itself is pollable */
    struct pollfd pe = {ep, POLLIN, 0};
    printf("poll epoll (idle)=%d\n", poll(&pe, 1, 0));
    pthread_t t;
    pthread_create(&t, 0, writer, 0);
    r = epoll_wait(ep, out, 4, 2000); /* blocks until the writer thread runs */
    printf("pipe ready=%d data=%llx\n", r, (unsigned long long)out[0].data.u64);
    char buf[8] = {0};
    read(pipefd[0], buf, sizeof buf - 1);
    printf("read=%s\n", buf);
    pthread_join(t, 0);
    printf("del=%d again=%d\n", epoll_ctl(ep, EPOLL_CTL_DEL, efd, 0), epoll_ctl(ep, EPOLL_CTL_DEL, efd, 0));
    struct pollfd p = {pipefd[0], POLLIN, 0};
    t0 = now();
    printf("poll timeout=%d waited_enough=%d\n", poll(&p, 1, 15), now() - t0 >= 0.01);
    return 0;
}
