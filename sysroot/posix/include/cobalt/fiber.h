/* Fibers: symmetric coroutines on Luau coroutines, for programs with their own coroutine
 * layer (user-level threads, async runtimes, emulators). Each fiber runs on the stack it is
 * given; a context switch is a Luau coroutine yield or resume. */
#ifndef COBALT_FIBER_H
#define COBALT_FIBER_H
#include <stddef.h>
#ifdef __cplusplus
extern "C" {
#endif

typedef struct cobalt_fiber {
    int handle; /* the Luau coroutine (0 for a thread's own context) */
    int root;   /* the context the thread was running on before any fiber */
} cobalt_fiber;

/* A new fiber that will run entry(arg) on [stack, stack + size). entry must not return: it
 * switches away for good instead. */
void cobalt_fiber_init(cobalt_fiber *f, void (*entry)(void *), void *arg, void *stack, size_t size);
/* The calling thread's own context, so fibers can switch back to it. */
void cobalt_fiber_init_current(cobalt_fiber *f);
/* Save the current context in `from` and continue `to`. */
void cobalt_fiber_swap(cobalt_fiber *from, cobalt_fiber *to);
/* Free a fiber that will not run again. */
void cobalt_fiber_destroy(cobalt_fiber *f);

#ifdef __cplusplus
}
#endif
#endif
