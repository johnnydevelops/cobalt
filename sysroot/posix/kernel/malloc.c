/* musl's internal allocator entry points, on Cobalt's allocator (malloc and friends are
 * Cobalt runtime functions in both modes). */
#include <stddef.h>
#include <stdlib.h>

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
