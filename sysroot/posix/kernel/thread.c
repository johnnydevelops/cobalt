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
#include <signal.h>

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

void k_co_yield(void) LUAU_IMPORT("function() local sp, lim, hp = SP, SP_LIMIT, rt_heap_get() coroutine.yield('cobalt.thread') SP = sp SP_LIMIT = lim rt_heap_set(hp) end");
/* with a host scheduler (task, as on Roblox), the main thread gives the host a turn at least
 * every frame while threads work: a host frame is never blocked for long */
void k_host_turn(void) LUAU_IMPORT(
    "function() local t = task or _G.task if t then local now = os.clock() "
    "if now - (_G.__cobalt_turn or 0) > 0.012 then rt_yield(t.wait) _G.__cobalt_turn = os.clock() end end end");
void k_sleep(double t) LUAU_IMPORT("function(t) local tk = task or _G.task local tw = tk and tk.wait if tw then rt_yield(tw, t) end end");

struct kthread {
    int tid, handle, dead;
    /* a signal was sent to it (tkill): its wait ends with EINTR (handling the signal is the
     * program's, see __cobalt_syscall_hook) */
    int interrupted;
    uintptr_t tp;
    int (*fn)(void *);
    void *arg;
    void *token; /* __cobalt_thread_spawning's, for __cobalt_thread_started */
    volatile int *ctid;
    /* what it waits for: a condition, or none */
    int (*cond)(void *);
    void *cond_arg;
    double deadline; /* 0: none */
    struct kthread *next;
};

static struct kthread main_thread = {1, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0};
static struct kthread *cur = &main_thread;
static struct kthread *threads; /* the others */
static int next_tid = 2;

static double timers_next_any(void);

static int ready(struct kthread *t, double now) {
    if (t->dead) return 0;
    if (!t->cond || t->interrupted) return 1;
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

/* A program may define this to learn when one of its threads runs again after others ran
 * (to keep per-thread state that lives in memory shared by all of them, say). It runs in the
 * resumed thread. */
void __cobalt_thread_resumed(void) __attribute__((__weak__));
static void resumed(void) {
    if (__cobalt_thread_resumed) __cobalt_thread_resumed();
}
/* ... and this, in a thread about to let others run (where its stack ends, say) */
void __cobalt_thread_yielding(void) __attribute__((__weak__));
static void yielding(void) {
    if (__cobalt_thread_yielding) __cobalt_thread_yielding();
}

/* Block the current thread until cond(arg) holds or the deadline (seconds on k_clock, 0 for
 * none) passes. Returns 0, or -ETIMEDOUT. */
long k_block(int (*cond)(void *), void *arg, double deadline) {
    if (cond(arg)) return 0;
    if (cur->interrupted) {
        cur->interrupted = 0;
        return -EINTR;
    }
    if (cur != &main_thread) {
        cur->cond = cond;
        cur->cond_arg = arg;
        cur->deadline = deadline;
        while (!cond(arg) && !(deadline > 0 && k_clock() >= deadline) && !cur->interrupted) {
            uintptr_t tp = __cobalt_tp;
            yielding();
            k_co_yield();
            __cobalt_tp = tp;
            resumed();
        }
        cur->cond = 0;
        if (cond(arg)) return 0;
        if (cur->interrupted) {
            cur->interrupted = 0;
            return -EINTR;
        }
        return -ETIMEDOUT;
    }
    int others = 0;
    long r;
    for (;;) {
        if (cond(arg)) { r = 0; break; }
        if (main_thread.interrupted) { main_thread.interrupted = 0; r = -EINTR; break; }
        double now = k_clock();
        if (deadline > 0 && now >= deadline) { r = -ETIMEDOUT; break; }
        yielding();
        if (run_others()) {
            others = 1;
            k_host_turn();
            continue;
        }
        /* nothing can run: sleep until the earliest deadline */
        double wake = deadline;
        for (struct kthread *t = threads; t; t = t->next)
            if (!t->dead && t->cond && t->deadline > 0 && (wake <= 0 || t->deadline < wake)) wake = t->deadline;
        /* an armed timer can make a waiting thread ready */
        double tn = timers_next_any();
        if (tn > 0 && (wake <= 0 || tn < wake)) wake = tn;
        if (wake <= 0 && k_has_input()) wake = now + 0.01; /* input may yet arrive from the host */
        if (wake <= 0) {
            k_log("cobalt kernel: deadlock (every thread is waiting)\n");
            r = -ETIMEDOUT;
            break;
        }
        k_sleep(wake - now > 0 ? wake - now : 0);
    }
    if (others) resumed();
    return r;
}

/* Let other threads run (from any thread). */
void k_yield(void) {
    yielding();
    if (cur == &main_thread) {
        if (run_others()) {
            k_host_turn();
            resumed();
        }
    } else {
        uintptr_t tp = __cobalt_tp;
        k_co_yield();
        __cobalt_tp = tp;
        resumed();
    }
}

/* musl runs set*id calls in every thread (__synccall: it signals each and waits for them).
 * Cobalt's threads share one set of credentials, kept by no one per thread: once is enough */
void __synccall(void (*func)(void *), void *ctx) { func(ctx); }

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

/* Preemption (cobalt --preempt-lazy): a program's loop yields its thread now and then, as at
 * a system call, so that a host with a script timeout gets its turn */
void k_set_preempt(void (*f)(void)) LUAU_IMPORT("function(f) rt_set_preempt(FN[f]) end");
/* a host may act on it, as Linux does at the end of a time slice (signals, for one) */
void __cobalt_preempted(void) __attribute__((__weak__));
static void preempt(void) {
    k_yield();
    if (__cobalt_preempted) __cobalt_preempted();
}
__attribute__((constructor)) static void preempt_init(void) { k_set_preempt(preempt); }

/* ---- clone and exit ---- */
/* Hooks for a host that runs several programs (as processes) in one Luau VM: a thread's
 * creator says what the new thread belongs to (__cobalt_thread_spawning, in the creator), and
 * the new thread takes it up before its function runs (__cobalt_thread_started). */
void *__cobalt_thread_spawning(void) __attribute__((__weak__));
void __cobalt_thread_started(void *token) __attribute__((__weak__));

static void thread_main(void *p) {
    struct kthread *t = p;
    __cobalt_tp = t->tp;
    if (__cobalt_thread_started) __cobalt_thread_started(t->token);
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
    t->token = __cobalt_thread_spawning ? __cobalt_thread_spawning() : 0;
    t->tp = (flags & CLONE_SETTLS) ? (uintptr_t)tls : __cobalt_tp;
    if (flags & CLONE_CHILD_CLEARTID) t->ctid = ctid;
    if (flags & CLONE_PARENT_SETTID) *ptid = t->tid;
    /* like the architectures' clone, align the new stack (musl only aligns it to a word) */
    t->handle = k_co_new((int)(uintptr_t)thread_main, t, (unsigned long)stack & ~15ul, k_stack_limit((unsigned long)stack), (int)(uintptr_t)k_yield);
    t->next = threads;
    threads = t;
    return t->tid;
}

/* ---- POSIX timers ----
 * There are no signals, but a timer that notifies a thread (SIGEV_THREAD_ID, which musl uses
 * for SIGEV_THREAD timers: a helper thread waits in sigwaitinfo and runs the callback) works:
 * an expiry becomes pending on its timer, and rt_sigtimedwait in the target thread takes it. */
#define MAX_TIMERS 64
struct ktimer {
    int used, clock, signo, notify, tid, pending, overrun;
    void *value;
    double next, interval; /* k_clock seconds; next 0: disarmed */
};
static struct ktimer ktimers[MAX_TIMERS];

/* {sec, nsec} from a system call, in seconds (see deadline_of for the two layouts) */
static double ts_secs(const void *ts, int time64) {
    return time64 ? (double)((const long long *)ts)[0] + (double)((const long long *)ts)[1] * 1e-9
                  : (double)((const long *)ts)[0] + (double)((const long *)ts)[1] * 1e-9;
}
static void ts_put(void *ts, int time64, double t) {
    if (t < 0) t = 0;
    long long sec = (long long)t;
    long long nsec = (long long)((t - (double)sec) * 1e9);
    if (time64) { ((long long *)ts)[0] = sec; ((long long *)ts)[1] = nsec; }
    else { ((long *)ts)[0] = (long)sec; ((long *)ts)[1] = (long)nsec; }
}

static void timers_tick(void) {
    double now = k_clock();
    for (int i = 0; i < MAX_TIMERS; i++) {
        struct ktimer *t = &ktimers[i];
        if (!t->used || t->next <= 0 || now < t->next) continue;
        if (t->pending) t->overrun++;
        else t->pending = 1;
        if (t->interval > 0) {
            double missed = (double)(long long)((now - t->next) / t->interval);
            t->overrun += (int)missed;
            t->next += (missed + 1) * t->interval;
        } else {
            t->next = 0;
        }
    }
}

/* the earliest expiry of the timers that notify thread tid (0: none armed) */
static double timers_next(int tid) {
    double d = 0;
    for (int i = 0; i < MAX_TIMERS; i++) {
        struct ktimer *t = &ktimers[i];
        if (t->used && t->tid == tid && t->next > 0 && (d <= 0 || t->next < d)) d = t->next;
    }
    return d;
}

static double timers_next_any(void) {
    double d = 0;
    for (int i = 0; i < MAX_TIMERS; i++) {
        struct ktimer *t = &ktimers[i];
        if (t->used && t->tid && t->next > 0 && (d <= 0 || t->next < d)) d = t->next;
    }
    return d;
}

static int timer_signal_ready(void *p) {
    int tid = *(int *)p;
    timers_tick();
    for (int i = 0; i < MAX_TIMERS; i++)
        if (ktimers[i].used && ktimers[i].tid == tid && ktimers[i].pending) return 1;
    return 0;
}

static long timer_create_(int clock, const int *ksev, int *id) {
    for (int i = 0; i < MAX_TIMERS; i++) {
        struct ktimer *t = &ktimers[i];
        if (t->used) continue;
        k_memset(t, 0, sizeof *t);
        t->used = 1;
        t->clock = clock;
        t->signo = ksev ? ksev[1] : SIGALRM;
        t->notify = ksev ? ksev[2] : SIGEV_SIGNAL;
        t->value = ksev ? *(void *const *)ksev : (void *)(long)i;
        t->tid = ksev && ksev[2] == 4 /* SIGEV_THREAD_ID */ ? ksev[3] : 0;
        *id = i;
        return 0;
    }
    return -EAGAIN;
}

static long timer_settime_(int id, int flags, const void *nv, void *ov, int time64) {
    if (id < 0 || id >= MAX_TIMERS || !ktimers[id].used) return -EINVAL;
    struct ktimer *t = &ktimers[id];
    int half = time64 ? 16 : 8; /* itimerspec: interval, then value */
    if (ov) {
        ts_put(ov, time64, t->interval);
        ts_put((char *)ov + half, time64, t->next > 0 ? t->next - k_clock() : 0);
    }
    double interval = ts_secs(nv, time64), value = ts_secs((const char *)nv + half, time64);
    t->interval = interval;
    t->pending = 0;
    t->overrun = 0;
    if (value <= 0) t->next = 0;
    else if (flags & 1 /* TIMER_ABSTIME */)
        t->next = t->clock == CLOCK_REALTIME ? k_clock() + (value - k_wall()) : value;
    else t->next = k_clock() + value;
    if (t->next < 0) t->next = 1e-9;
    return 0;
}

static long sigtimedwait_(void *info, const void *timeout, int time64) {
    int tid = cur->tid;
    double until = timeout ? k_clock() + ts_secs(timeout, time64) : 0;
    for (;;) {
        timers_tick();
        for (int i = 0; i < MAX_TIMERS; i++) {
            struct ktimer *t = &ktimers[i];
            if (!t->used || t->tid != tid || !t->pending) continue;
            t->pending = 0;
            if (info) {
                siginfo_t *si = info;
                k_memset(si, 0, sizeof *si);
                si->si_signo = t->signo;
                si->si_code = SI_TIMER;
                si->si_timerid = i;
                si->si_overrun = t->overrun;
                si->si_value.sival_ptr = t->value;
            }
            t->overrun = 0;
            return t->signo;
        }
        if (until > 0 && k_clock() >= until) return -EAGAIN;
        double dl = timers_next(tid);
        if (until > 0 && (dl <= 0 || until < dl)) dl = until;
        if (k_block(timer_signal_ready, &tid, dl) == -EINTR) return -EINTR;
    }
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
    case SYS_tgkill: {
        /* no signal handling here, but the target's wait ends (EINTR) so that it gets to
         * handle the signal, as it would in Linux */
        int tid = (int)(n == SYS_tkill ? a : b);
        struct kthread *t = tid == main_thread.tid ? &main_thread : 0;
        for (struct kthread *u = threads; u && !t; u = u->next)
            if (u->tid == tid && !u->dead) t = u;
        if (!t) return -ESRCH;
        if (t != cur) t->interrupted = 1;
        return 0;
    }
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
        return k_block(fwait_done, &never, deadline_of(ts, time64, absolute)) == -EINTR ? -EINTR : 0;
    }
    case SYS_timer_create:
        return timer_create_((int)a, (const int *)b, (int *)c);
#ifdef SYS_timer_settime64
    case SYS_timer_settime64:
        return timer_settime_((int)a, (int)b, (const void *)c, (void *)d, 1);
#endif
#ifdef SYS_timer_settime32
    case SYS_timer_settime32:
#endif
#ifdef SYS_timer_settime
    case SYS_timer_settime:
#endif
        return timer_settime_((int)a, (int)b, (const void *)c, (void *)d, 0);
#ifdef SYS_timer_gettime64
    case SYS_timer_gettime64:
#endif
#ifdef SYS_timer_gettime32
    case SYS_timer_gettime32:
#endif
#ifdef SYS_timer_gettime
    case SYS_timer_gettime:
#endif
    {
        if (a < 0 || a >= MAX_TIMERS || !ktimers[a].used) return -EINVAL;
        int time64 = 0;
#ifdef SYS_timer_gettime64
        time64 = n == SYS_timer_gettime64;
#endif
        struct ktimer *t = &ktimers[a];
        ts_put((void *)b, time64, t->interval);
        ts_put((char *)b + (time64 ? 16 : 8), time64, t->next > 0 ? t->next - k_clock() : 0);
        return 0;
    }
    case SYS_timer_getoverrun:
        if (a < 0 || a >= MAX_TIMERS || !ktimers[a].used) return -EINVAL;
        return ktimers[a].overrun;
    case SYS_timer_delete:
        if (a < 0 || a >= MAX_TIMERS || !ktimers[a].used) return -EINVAL;
        ktimers[a].used = 0;
        return 0;
#ifdef SYS_rt_sigtimedwait_time64
    case SYS_rt_sigtimedwait_time64:
        return sigtimedwait_((void *)b, (const void *)c, 1);
#endif
#ifdef SYS_rt_sigtimedwait
    case SYS_rt_sigtimedwait:
        return sigtimedwait_((void *)b, (const void *)c, 0);
#endif
    default:
        *handled = 0;
        return 0;
    }
}
