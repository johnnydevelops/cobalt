/* Cobalt's POSIX kernel: the system calls musl makes, implemented in C on Luau. */
#ifndef COBALT_KERNEL_H
#ifndef _GNU_SOURCE
#define _GNU_SOURCE 1
#endif
#define COBALT_KERNEL_H
#include <stddef.h>
#include <stdint.h>
#include <errno.h>
#include <sys/syscall.h>
#include <cobalt.h>

/* runtime (Luau) services */
void k_console(int fd, const void *p, int n) LUAU_IMPORT("rt_write");
void k_flush(void) LUAU_IMPORT("rt_flush");
_Noreturn void k_exit(int code) LUAU_IMPORT("rt_exit");
void *k_alloc(size_t align, size_t n) LUAU_IMPORT("rt_aligned_alloc");
void k_free(void *p) LUAU_IMPORT("rt_free");
double k_wall(void) LUAU_IMPORT("function() return os.time() end");
double k_clock(void) LUAU_IMPORT("function() return os.clock() end");
double k_random(void) LUAU_IMPORT("function() return math.random() end");

void *k_memset(void *d, int c, size_t n);
void *k_memcpy(void *d, const void *s, size_t n);
size_t k_strlen(const char *s);
void k_log(const char *s);

long k_fs_syscall(long n, long a, long b, long c, long d, long e, long f, int *handled);
/* read a file descriptor at an offset (for file mappings) */
long k_fs_pread(int fd, void *buf, size_t len, long long off);
long k_thread_syscall(long n, long a, long b, long c, long d, long e, long f, int *handled);
long __cobalt_syscall(long, long, long, long, long, long, long);
/* block the calling thread until cond(arg) holds or the deadline (k_clock seconds, 0 none) */
long k_block(int (*cond)(void *), void *arg, double deadline);
void k_yield(void);
/* a Luau coroutine that runs FN[slot](ctx) on a shadow stack starting at sp */
int k_co_new(int slot, void *ctx, unsigned long sp) LUAU_IMPORT(
    "function(slot, ctx, sp) local f = FN[slot] return rt_href(coroutine.create(function() SP = sp f(ctx) end)) end");
int k_co_resume(int h) LUAU_IMPORT(
    "function(h) local co = rt_hget(h) local sp = SP local ok, err = coroutine.resume(co) SP = sp "
    "if not ok then error(err, 0) end return if coroutine.status(co) == 'dead' then 1 else 0 end");
void k_co_drop(int h) LUAU_IMPORT("rt_hdrop");
#endif
