/* Cooperative threads on Luau coroutines: clone, futex, sleeping and blocking waits.
 *
 * A thread gives up the CPU only in a blocking system call. When the main thread blocks,
 * the scheduler runs inside that call: it resumes the threads that can make progress until
 * main's own condition holds. Other threads block by yielding back to that scheduler. Each
 * thread keeps its shadow stack pointer across a yield (in a Luau local) and the scheduler
 * switches the thread pointer. */
#include "kernel.h"
#include <limits.h>
#include <time.h>

#define FUTEX_WAIT 0
#define FUTEX_WAKE 1
#define FUTEX_REQUEUE 3
#define FUTEX_CMP_REQUEUE 4
#define FUTEX_WAIT_BITSET 9
#define FUTEX_WAKE_BITSET 10
#define FUTEX_CMD_MASK 0x7f
#define CLONE_SETTLS 0x00080000
#define CLONE_PARENT_SETTID 0x00100000
#define CLONE_CHILD_CLEARTID 0x00200000

extern uintptr_t __cobalt_tp;

int k_co_new(int slot, void *ctx, unsigned long sp) LUAU_IMPORT(
    "function(slot, ctx, sp) local f = FN[slot] return rt_href(coroutine.create(function() SP = sp f(ctx) end)) end");
int k_co_resume(int h) LUAU_IMPORT(
    "function(h) local co = rt_hget(h) local sp = SP local ok, err = coroutine.resume(co) SP = sp "
    "if not ok then error(err, 0) end return if coroutine.status(co) == 'dead' then 1 else 0 end");
void k_co_yield(void) LUAU_IMPORT("function() local sp = SP coroutine.yield() SP = sp end");
void k_co_drop(int h) LUAU_IMPORT("rt_hdrop");
void k_sleep(double t) LUAU_IMPORT("function(t) local tw = task and task.wait if tw then rt_yield(tw, t) end end");

struct kthread {
    int tid, handle, dead;
    uintptr_t tp;
    int (*fn)(void *);
    void *arg;
    volatile int *ctid;
    /* what it waits for: a condition, or none */
    int (*cond)(void *);
    void *cond_arg;
    double deadline; /* 0: none */
    struct kthread *next;
};

static struct kthread main_thread = {1, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0};
static struct kthread *cur = &main_thread;
static struct kthread *threads; /* the others */
static int next_tid = 2;

static int ready(struct kthread *t, double now) {
    if (t->dead) return 0;
    if (!t->cond) return 1;
    return t->cond(t->cond_arg) || (t->deadline > 0 && now >= t->deadline);
}

/* Resume each thread that can make progress once; returns how many ran. */
static int run_others(void) {
    int ran = 0;
    for (struct kthread *t = threads; t; t = t->next) {
        if (!ready(t, k_clock())) continue;
        struct kthread *prev = cur;
        uintptr_t tp = __cobalt_tp;
        cur = t;
        __cobalt_tp = t->tp;
        int done = k_co_resume(t->handle);
        t->tp = __cobalt_tp;
        __cobalt_tp = tp;
        cur = prev;
        ran++;
        if (done) t->dead = 1;
    }
    /* forget finished threads */
    for (struct kthread **p = &threads; *p;) {
        if ((*p)->dead) {
            struct kthread *d = *p;
            *p = d->next;
            k_co_drop(d->handle);
            k_free(d);
        } else {
            p = &(*p)->next;
        }
    }
    return ran;
}

/* Block the current thread until cond(arg) holds or the deadline (seconds on k_clock, 0 for
 * none) passes. Returns 0, or -ETIMEDOUT. */
long k_block(int (*cond)(void *), void *arg, double deadline) {
    if (cond(arg)) return 0;
    if (cur != &main_thread) {
        cur->cond = cond;
        cur->cond_arg = arg;
        cur->deadline = deadline;
        while (!cond(arg) && !(deadline > 0 && k_clock() >= deadline)) {
            uintptr_t tp = __cobalt_tp;
            k_co_yield();
            __cobalt_tp = tp;
        }
        cur->cond = 0;
        return cond(arg) ? 0 : -ETIMEDOUT;
    }
    for (;;) {
        if (cond(arg)) return 0;
        double now = k_clock();
        if (deadline > 0 && now >= deadline) return -ETIMEDOUT;
        if (run_others()) continue;
        /* nothing can run: sleep until the earliest deadline */
        double wake = deadline;
        for (struct kthread *t = threads; t; t = t->next)
            if (!t->dead && t->cond && t->deadline > 0 && (wake <= 0 || t->deadline < wake)) wake = t->deadline;
        if (wake <= 0) {
            k_log("cobalt kernel: deadlock (every thread is waiting)\n");
            return -ETIMEDOUT;
        }
        k_sleep(wake - now > 0 ? wake - now : 0);
    }
}

/* Let other threads run (from any thread). */
void k_yield(void) {
    if (cur == &main_thread) run_others();
    else {
        uintptr_t tp = __cobalt_tp;
        k_co_yield();
        __cobalt_tp = tp;
    }
}

/* ---- futexes ---- */
struct fwait { volatile int *addr; int woken; struct fwait *next; };
static struct fwait *waiters;

static int fwait_done(void *p) { return ((struct fwait *)p)->woken; }

/* A timeout from a system call: the *_time64 calls pass {long long sec, long long nsec}, the
 * old ones {long sec, long nsec}. */
static double deadline_of(const void *ts, int time64, int absolute) {
    if (!ts) return 0;
    double t = time64 ? (double)((const long long *)ts)[0] + (double)((const long long *)ts)[1] * 1e-9
                      : (double)((const long *)ts)[0] + (double)((const long *)ts)[1] * 1e-9;
    double d = absolute ? k_clock() + (t - k_wall()) : k_clock() + t;
    return d > 0 ? d : 1e-9;
}

static long futex_wake(volatile int *addr, int n) {
    int woken = 0;
    for (struct fwait *w = waiters; w && woken < n; w = w->next)
        if (w->addr == addr && !w->woken) {
            w->woken = 1;
            woken++;
        }
    return woken;
}

static long futex(volatile int *addr, int op, int val, const void *ts, int time64, volatile int *addr2, int val3) {
    int cmd = op & FUTEX_CMD_MASK;
    switch (cmd) {
    case FUTEX_WAIT:
    case FUTEX_WAIT_BITSET: {
        if (*addr != val) return -EAGAIN;
        struct fwait w = {addr, 0, waiters};
        waiters = &w;
        long r = k_block(fwait_done, &w, deadline_of(ts, time64, cmd == FUTEX_WAIT_BITSET));
        for (struct fwait **p = &waiters; *p; p = &(*p)->next)
            if (*p == &w) { *p = w.next; break; }
        return r;
    }
    case FUTEX_WAKE:
    case FUTEX_WAKE_BITSET:
        return futex_wake(addr, val);
    case FUTEX_REQUEUE:
    case FUTEX_CMP_REQUEUE: {
        if (cmd == FUTEX_CMP_REQUEUE && *addr != val3) return -EAGAIN;
        long n = futex_wake(addr, val);
        int moved = 0;
        for (struct fwait *w = waiters; w; w = w->next)
            if (w->addr == addr && !w->woken && moved < (int)(long)ts) { w->addr = addr2; moved++; }
        return n + moved;
    }
    default:
        return -ENOSYS;
    }
}

/* ---- clone and exit ---- */
static void thread_main(void *p) {
    struct kthread *t = p;
    __cobalt_tp = t->tp;
    int r = t->fn(t->arg);
    (void)r;
    __cobalt_syscall(SYS_exit, 0, 0, 0, 0, 0, 0);
}

int __clone(int (*fn)(void *), void *stack, int flags, void *arg, ...) {
    __builtin_va_list ap;
    __builtin_va_start(ap, arg);
    int *ptid = __builtin_va_arg(ap, int *);
    void *tls = __builtin_va_arg(ap, void *);
    int *ctid = __builtin_va_arg(ap, int *);
    __builtin_va_end(ap);
    struct kthread *t = k_alloc(8, sizeof *t);
    k_memset(t, 0, sizeof *t);
    t->tid = next_tid++;
    t->fn = fn;
    t->arg = arg;
    t->tp = (flags & CLONE_SETTLS) ? (uintptr_t)tls : __cobalt_tp;
    if (flags & CLONE_CHILD_CLEARTID) t->ctid = ctid;
    if (flags & CLONE_PARENT_SETTID) *ptid = t->tid;
    t->handle = k_co_new((int)(uintptr_t)thread_main, t, (unsigned long)stack);
    t->next = threads;
    threads = t;
    return t->tid;
}

long k_thread_syscall(long n, long a, long b, long c, long d, long e, long f, int *handled) {
    (void)f;
    *handled = 1;
    switch (n) {
    case SYS_exit:
        if (cur == &main_thread) {
            k_flush();
            k_exit((int)a);
        }
        if (cur->ctid) {
            *cur->ctid = 0;
            futex_wake(cur->ctid, INT_MAX);
        }
        cur->dead = 1;
        for (;;) k_co_yield(); /* never resumed */
    case SYS_exit_group:
        k_flush();
        k_exit((int)a);
    case SYS_gettid:
        return cur->tid;
    case SYS_set_tid_address:
        cur->ctid = (volatile int *)a;
        return cur->tid;
    case SYS_tkill:
    case SYS_tgkill:
        return 0;
#ifdef SYS_futex_time64
    case SYS_futex_time64:
        return futex((volatile int *)a, (int)b, (int)c, (const void *)d, 1, (volatile int *)e, (int)f);
#endif
#ifdef SYS_futex
    case SYS_futex:
        return futex((volatile int *)a, (int)b, (int)c, (const void *)d, 0, (volatile int *)e, (int)f);
#endif
    case SYS_sched_yield:
        k_yield();
        return 0;
#ifdef SYS_nanosleep
    case SYS_nanosleep:
#endif
#ifdef SYS_clock_nanosleep_time64
    case SYS_clock_nanosleep_time64:
#endif
#ifdef SYS_clock_nanosleep
    case SYS_clock_nanosleep:
#endif
    {
        const void *ts = n == SYS_nanosleep ? (const void *)a : (const void *)c;
        int absolute = n != SYS_nanosleep && (b & 1); /* TIMER_ABSTIME */
        int time64 = 0;
#ifdef SYS_clock_nanosleep_time64
        time64 = n == SYS_clock_nanosleep_time64;
#endif
        struct fwait never = {0, 0, 0};
        k_block(fwait_done, &never, deadline_of(ts, time64, absolute));
        return 0;
    }
    default:
        *handled = 0;
        return 0;
    }
}
