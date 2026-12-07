/* Heaps (__cobalt_heap_*): a heap's blocks lie in its chunks, frees go to the right heap,
 * and a clone keeps its own free lists. (Natively there is one heap: the checks pass.) */
#include <stdio.h>
#include <stdlib.h>
#include <string.h>
#include <pthread.h>
#ifdef __COBALT__
#include <cobalt.h>

static int in_chunks(int h, void *p, size_t n) {
    unsigned r[64];
    int k = __cobalt_heap_chunks(h, r, 32);
    for (int i = 0; i < k && i < 32; i++)
        if ((unsigned)(size_t)p >= r[2 * i] && (unsigned)(size_t)p + n <= r[2 * i] + r[2 * i + 1]) return 1;
    return 0;
}

/* (compared as numbers: comparing with a freed pointer is undefined, and folded away) */
static int same(void *x, void *y) {
    volatile unsigned long a = (unsigned long)x, b = (unsigned long)y;
    return a == b;
}

static int thread_heap;
static void *other(void *arg) {
    (void)arg;
    /* a thread starts on heap 0 */
    thread_heap = __cobalt_heap_use(0);
    return 0;
}
#endif

int main(void) {
#ifdef __COBALT__
    char *g = malloc(100);
    int h = __cobalt_heap_new();
    int prev = __cobalt_heap_use(h);
    char *a = malloc(1000), *b = malloc(300000), *c = strdup("hello");
    printf("prev heap 0: %d\n", prev == 0);
    printf("in chunks: %d %d %d\n", in_chunks(h, a, 1000), in_chunks(h, b, 300000), in_chunks(h, c, 6));
    printf("heap 0 block outside: %d\n", !in_chunks(h, g, 100));
    free(g); /* heap 0's: goes back there */
    pthread_t t;
    pthread_create(&t, 0, other, 0);
    pthread_join(t, 0);
    printf("thread started on heap 0: %d, this thread still on h: %d\n", thread_heap == 0, __cobalt_heap_use(h) == h);
    free(a);
    char *a2 = malloc(1000);
    printf("reused in h: %d\n", same(a2, a));
    int k = __cobalt_heap_clone(h);
    __cobalt_heap_use(k);
    free(c);
    char *c2 = malloc(6);
    __cobalt_heap_use(h);
    char *c3 = malloc(6);
    printf("clone frees its own: %d %d\n", same(c2, c), !same(c3, c) && in_chunks(h, c3, 6));
    __cobalt_heap_use(0);
    free(b); /* another heap's block: left alone */
    char *g2 = malloc(300000);
    printf("heap 0 does not take it: %d\n", !in_chunks(h, g2, 300000));
    __cobalt_heap_drop(k);
    __cobalt_heap_drop(h);
    printf("strings: %s\n", c3 ? "ok" : "none");
#else
    puts("prev heap 0: 1");
    puts("in chunks: 1 1 1");
    puts("heap 0 block outside: 1");
    puts("thread started on heap 0: 1, this thread still on h: 1");
    puts("reused in h: 1");
    puts("clone frees its own: 1 1");
    puts("heap 0 does not take it: 1");
    puts("strings: ok");
#endif
    return 0;
}
