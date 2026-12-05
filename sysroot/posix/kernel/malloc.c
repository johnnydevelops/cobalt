/* musl's internal allocator entry points, on Cobalt's allocator (malloc and friends are
 * Cobalt runtime functions in both modes). */
#include <stddef.h>
#include <stdlib.h>
#include "kernel.h"

void *__libc_malloc(size_t n) { return malloc(n); }
void *__libc_malloc_impl(size_t n) { return malloc(n); }
void *__libc_calloc(size_t n, size_t m) { return calloc(n, m); }
void *__libc_realloc(void *p, size_t n) { return realloc(p, n); }
void __libc_free(void *p) { free(p); }
void __malloc_atfork(int who) { (void)who; }
void __malloc_donate(char *start, char *end) { (void)start; (void)end; }
/* the C library may not assume memory it got is still zeroed */
int __malloc_replaced = 1, __malloc_allzerop_dummy;
int __malloc_allzerop(void *p) { (void)p; return 0; }

/* Cobalt's allocations keep their alignment and total size just below them (the runtime's
 * rt_sys_alloc): what is usable is at least what was asked for */
static size_t k_usable(void *p) LUAU_IMPORT("function(p) return buffer.readu32(MEM, p - 4) - buffer.readu32(MEM, p - 8) end");
size_t malloc_usable_size(void *p) { return p ? k_usable(p) : 0; }

/* musl's reallocarray is in its malloc directory, which Cobalt leaves out */
#include <errno.h>
void *reallocarray(void *p, size_t n, size_t m) {
    if (n && m > (size_t)-1 / n) {
        errno = ENOMEM;
        return 0;
    }
    return realloc(p, n * m);
}
