#include "kernel.h"
#include <time.h>
#include <sys/uio.h>
#include <sys/mman.h>
#include <sys/utsname.h>
#include <sys/ioctl.h>
#include <signal.h>
#include <string.h>

uintptr_t __cobalt_tp;

void *k_memset(void *d, int c, size_t n) { return memset(d, c, n); }
void *k_memcpy(void *d, const void *s, size_t n) { return memcpy(d, s, n); }
size_t k_strlen(const char *s) { return strlen(s); }
void k_log(const char *s) { k_console(2, s, (int)k_strlen(s)); }

static void k_lognum(const char *pre, long v) {
    char buf[64];
    int n = 0;
    unsigned long u = v < 0 ? -(unsigned long)v : (unsigned long)v;
    char tmp[24];
    int t = 0;
    do { tmp[t++] = (char)('0' + u % 10); u /= 10; } while (u);
    while (*pre && n < 40) buf[n++] = *pre++;
    if (v < 0) buf[n++] = '-';
    while (t) buf[n++] = tmp[--t];
    buf[n++] = '\n';
    k_console(2, buf, n);
}

/* Mappings. Each comes from the heap and is freed when it is unmapped as a whole (partial
 * unmaps leave memory in place).
 *
 * Thread stacks: musl maps a thread's stack PROT_NONE and then makes all but its lowest pages
 * (the guard) accessible. A new thread's shadow stack stops at that guard: functions check SP
 * against SP_LIMIT when they push a frame, since nothing would otherwise stop an overflow from
 * overwriting the heap below. */
struct mapping { unsigned long start, len, guard; };
static struct mapping *maps;
static int nmaps, capmaps;

static void note_mapping(void *p, size_t len, int inaccessible) {
    if (nmaps == capmaps) {
        int cap = capmaps ? capmaps * 2 : 64;
        struct mapping *m = k_alloc(8, (size_t)cap * sizeof *m);
        if (!m) return;
        if (maps) {
            k_memcpy(m, maps, (size_t)nmaps * sizeof *m);
            k_free(maps);
        }
        maps = m;
        capmaps = cap;
    }
    maps[nmaps++] = (struct mapping){(unsigned long)p, len, inaccessible ? len : 0};
}

static void made_accessible(unsigned long p, size_t len) {
    for (int i = 0; i < nmaps; i++) {
        unsigned long s = maps[i].start;
        if (p > s && p + len <= s + maps[i].len && p - s < maps[i].guard) maps[i].guard = p - s;
    }
}

static long unmap(unsigned long p) {
    for (int i = 0; i < nmaps; i++) {
        if (maps[i].start == p) {
            k_free((void *)p);
            maps[i] = maps[--nmaps];
            return 0;
        }
    }
    return 0;
}

unsigned long k_stack_limit(unsigned long sp) {
    for (int i = 0; i < nmaps; i++) {
        unsigned long s = maps[i].start;
        if (sp > s && sp <= s + maps[i].len) return s + maps[i].guard;
    }
    return 16; /* a stack the program supplied: no bound known */
}

/* anonymous mappings: heap blocks */
static long k_mmap(long addr, long len, long prot, long flags, long fd, long off) {
    (void)addr;
    if (len <= 0) return -EINVAL;
    void *p = k_alloc(4096, (size_t)len);
    if (!p) return -ENOMEM;
    k_memset(p, 0, (size_t)len);
    if (!(flags & MAP_ANONYMOUS)) {
        /* a file mapping is a private copy of the file (writes through MAP_SHARED do not
         * reach the file) */
        long r = k_fs_pread((int)fd, p, (size_t)len, (long long)(unsigned long)off);
        if (r < 0) {
            k_free(p);
            return r;
        }
    }
    note_mapping(p, (size_t)len, prot == PROT_NONE);
    return (long)p;
}

static long k_clock_gettime(long clk, struct timespec *ts) {
    double t = clk == CLOCK_REALTIME || clk == CLOCK_REALTIME_COARSE ? k_wall() : k_clock();
    ts->tv_sec = (time_t)t;
    ts->tv_nsec = (long)((t - (double)ts->tv_sec) * 1e9);
    return 0;
}

static int warned[512];

/* A program may define this to intercept system calls (to virtualize them, or pass them to
 * another kernel): set *handled to return its result instead of the kernel's. */
long __cobalt_syscall_hook(long n, long a, long b, long c, long d, long e, long f, int *handled) __attribute__((__weak__));

long __cobalt_syscall(long n, long a, long b, long c, long d, long e, long f) {
    int handled = 0;
    if (__cobalt_syscall_hook) {
        long r = __cobalt_syscall_hook(n, a, b, c, d, e, f, &handled);
        if (handled) return r;
    }
    long r = k_fs_syscall(n, a, b, c, d, e, f, &handled);
    if (handled) return r;
    r = k_thread_syscall(n, a, b, c, d, e, f, &handled);
    if (handled) return r;
    switch (n) {
    case SYS_getpid:
        return 1;
    case SYS_getppid:
        return 0;
#ifdef SYS_getuid32
    case SYS_getuid32: case SYS_geteuid32: case SYS_getgid32: case SYS_getegid32:
#endif
    case SYS_getuid: case SYS_geteuid: case SYS_getgid: case SYS_getegid:
        return 0;
    /* one user (root): setting the ids to it succeeds, and others are not permitted */
#ifdef SYS_setuid32
    case SYS_setuid32: case SYS_setgid32:
        return a == 0 ? 0 : -EPERM;
    case SYS_setreuid32: case SYS_setregid32:
        return ((long)a == -1 || a == 0) && ((long)b == -1 || b == 0) ? 0 : -EPERM;
    case SYS_setresuid32: case SYS_setresgid32:
        return ((long)a == -1 || a == 0) && ((long)b == -1 || b == 0) && ((long)c == -1 || c == 0) ? 0 : -EPERM;
#endif
    case SYS_setuid: case SYS_setgid:
        return a == 0 ? 0 : -EPERM;
    case SYS_set_thread_area:
        __cobalt_tp = (uintptr_t)a;
        return 0;
    case SYS_brk:
        return 0;
#ifdef SYS_mmap2
    case SYS_mmap2:
        return k_mmap(a, b, c, d, e, f * 4096);
#endif
    case SYS_mmap:
        return k_mmap(a, b, c, d, e, f);
    case SYS_munmap:
        /* mappings come from the heap; whole mappings are freed by their start */
        return unmap((unsigned long)a);
    case SYS_mprotect:
        if (c != PROT_NONE) made_accessible((unsigned long)a, (size_t)b);
        return 0;
    case SYS_madvise:
    case SYS_mlock:
    case SYS_munlock:
        return 0;
#ifdef SYS_clock_gettime64
    case SYS_clock_gettime64:
#endif
#ifdef SYS_clock_gettime
    case SYS_clock_gettime:
#endif
        return k_clock_gettime(a, (struct timespec *)b);
#ifdef SYS_clock_getres_time64
    case SYS_clock_getres_time64:
#endif
#ifdef SYS_clock_getres
    case SYS_clock_getres:
#endif
        if (b) { ((struct timespec *)b)->tv_sec = 0; ((struct timespec *)b)->tv_nsec = 1000; }
        return 0;
    case SYS_rt_sigprocmask:
        if (c) k_memset((void *)c, 0, 8);
        return 0;
    case SYS_rt_sigaction:
        if (c) k_memset((void *)c, 0, 20);
        return 0;
    case SYS_sigaltstack:
        return 0;
    case SYS_getrandom: {
        unsigned char *p = (unsigned char *)a;
        for (long i = 0; i < b; i++) p[i] = (unsigned char)(k_random() * 256);
        return b;
    }
    case SYS_uname: {
        struct utsname *u = (struct utsname *)a;
        k_memset(u, 0, sizeof *u);
        k_memcpy(u->sysname, "Cobalt", 7);
        k_memcpy(u->nodename, "roblox", 7);
        k_memcpy(u->release, "1.0", 4);
        k_memcpy(u->version, "1", 2);
        k_memcpy(u->machine, "luau", 5);
        return 0;
    }
#ifdef SYS_prlimit64
    case SYS_prlimit64:
        if (d) { ((long long *)d)[0] = ((long long *)d)[1] = 8 << 20; }
        return 0;
#endif
    case SYS_membarrier:
    case SYS_prctl: /* thread names and the like */
        return 0;
    case SYS_sysinfo: {
        struct sysinfo_k {
            long uptime;
            unsigned long loads[3], totalram, freeram, sharedram, bufferram, totalswap, freeswap;
            unsigned short procs, pad;
            unsigned long totalhigh, freehigh;
            unsigned mem_unit;
            char reserved[256];
        } *si = (void *)a;
        k_memset(si, 0, sizeof *si);
        si->uptime = (long)k_clock();
        si->totalram = 1u << 30; /* the buffer can grow to 1 GiB */
        si->freeram = 1u << 29;
        si->procs = 1;
        si->mem_unit = 1;
        return 0;
    }
#ifdef SYS_statx
    case SYS_statx: /* musl falls back to fstatat */
        return -ENOSYS;
#endif
    default:
        if (n >= 0 && n < 512 && !warned[n]) {
            warned[n] = 1;
            k_lognum("cobalt kernel: unsupported system call ", n);
        }
        return -ENOSYS;
    }
}
