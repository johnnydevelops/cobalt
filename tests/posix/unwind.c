/* Stack unwinding (__cobalt_unwind) as fork: natively, the real fork. The child runs to its
 * end first, then the parent goes on, with its own copy of the memory the child changed. */
#include <setjmp.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>
#ifdef __COBALT__
#include <cobalt.h>
#else
#include <sys/wait.h>
#include <unistd.h>
#endif

static int native_child; /* (natively: a child ends with body, as each rewind does here) */
static int my_fork(void) {
#ifdef __COBALT__
    return __cobalt_unwind(7);
#else
    fflush(stdout);
    int pid = fork();
    if (pid == 0) native_child = 1;
    if (pid > 0) {
        waitpid(pid, 0, 0);
        return 1000;
    }
    return pid;
#endif
}

static int fork_in_loop(int n) {
    long long big = 1LL << 40;
    double d = 0.5;
    int arr[4] = {1, 2, 3, 4};
    int *volatile p = arr;
    int total = 0;
    for (int i = 0; i < n; i++) {
        total += p[i % 4];
        if (i == 2) {
            int r = my_fork();
            p[0] += r ? 100 : 200;
            printf("%s: i=%d total=%d big=%lld d=%.2f arr0=%d\n", r ? "parent" : "child", i, total, big + i, d * i, p[0]);
            if (!r) return -total;
        }
    }
    return total + p[0];
}

static int via_pointer(int (*volatile f)(int), int n) { return f(n) + 1; }

static jmp_buf jb;
static int with_setjmp(int n) {
    volatile int v = n;
    if (setjmp(jb)) {
        printf("longjmp back, v=%d\n", v);
        return -1;
    }
    int r = via_pointer(fork_in_loop, v);
    if (r > 10) longjmp(jb, 1);
    return r;
}

static int recurse(int n) {
    if (n == 0) return with_setjmp(6);
    return recurse(n - 1) * 2 + n;
}

static int body(void *arg) {
    (void)arg;
    int r = recurse(3);
    printf("result %d\n", r);
    int r2 = my_fork();
    printf("second fork: %s (after %d)\n", r2 ? "parent" : "child", r);
    return 0;
}

#ifdef __COBALT__
__attribute__((noinline)) static char *stack_here(void) {
    volatile char x = 0;
    return (char *)&x;
}

/* Run body, and at each fork the child first, then the parent with the memory it had at
 * the fork. Every rewind starts from here, so that no frame of ours is below the frames
 * being rewound (their calls reuse that memory). */
struct job {
    int state, value;
    char *saved; /* the parent's copy of [lo, hi), or 0 (the child: memory as it is) */
    char *lo;
};
static void run(void) {
    struct job jobs[16];
    int n = 0;
    struct cobalt_unwind u = {0, 0, 0};
    char *hi = stack_here();
    for (;;) {
        __cobalt_unwind_call(body, 0, &u);
        if (u.state) {
            if (u.tag != 7) abort();
            char *lo = stack_here();
            struct job *j = &jobs[n++];
            j->state = u.state;
            j->value = 1000;
            j->lo = lo;
            j->saved = malloc((size_t)(hi - lo));
            memcpy(j->saved, lo, (size_t)(hi - lo));
            u.value = 0; /* the child, now */
            continue;
        }
        if (!n) return;
        struct job *j = &jobs[--n];
        memcpy(j->lo, j->saved, (size_t)(hi - j->lo));
        free(j->saved);
        u.state = j->state;
        u.value = j->value;
    }
}
#endif

/* a longjmp out of the root's function, to a setjmp in the root's caller */
static jmp_buf out;
static int jumper(void *arg) {
    (void)arg;
    longjmp(out, 5);
}
static void jump_through_root(void) {
    int v = setjmp(out);
    if (v) {
        printf("longjmp through the root: %d\n", v);
        return;
    }
#ifdef __COBALT__
    struct cobalt_unwind u = {0, 0, 0};
    __cobalt_unwind_call(jumper, 0, &u);
#else
    jumper(0);
#endif
}

int main(void) {
#ifdef __COBALT__
    run();
#else
    body(0);
    if (native_child) return 0;
#endif
    jump_through_root();
    return 0;
}
