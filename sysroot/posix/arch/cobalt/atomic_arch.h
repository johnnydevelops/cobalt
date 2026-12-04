/* Threads are cooperative and only switch inside system calls, so plain memory operations
 * are atomic. */
#define a_cas a_cas
static inline int a_cas(volatile int *p, int t, int s) { int old = *p; if (old == t) *p = s; return old; }
#define a_cas_p a_cas_p
static inline void *a_cas_p(volatile void *p, void *t, void *s) {
    void *old = *(void *volatile *)p;
    if (old == t) *(void *volatile *)p = s;
    return old;
}
#define a_swap a_swap
static inline int a_swap(volatile int *p, int v) { int old = *p; *p = v; return old; }
#define a_fetch_add a_fetch_add
static inline int a_fetch_add(volatile int *p, int v) { int old = *p; *p = old + v; return old; }
#define a_and a_and
static inline void a_and(volatile int *p, int v) { *p &= v; }
#define a_or a_or
static inline void a_or(volatile int *p, int v) { *p |= v; }
#define a_inc a_inc
static inline void a_inc(volatile int *p) { ++*p; }
#define a_dec a_dec
static inline void a_dec(volatile int *p) { --*p; }
#define a_store a_store
static inline void a_store(volatile int *p, int x) { *p = x; }
#define a_barrier a_barrier
static inline void a_barrier(void) {}
#define a_spin a_spin
static inline void a_spin(void) {}
#define a_crash a_crash
static inline void a_crash(void) { __builtin_trap(); }
