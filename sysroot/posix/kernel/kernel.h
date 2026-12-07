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
/* (from heap 0: see __cobalt_heap_new) */
void *k_alloc(size_t align, size_t n) LUAU_IMPORT("rt_kalloc");
void k_free(void *p) LUAU_IMPORT("rt_kfree");
/* the lowest address a thread stack whose top is sp may use (from its mapping) */
unsigned long k_stack_limit(unsigned long sp);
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
/* a Luau coroutine that runs FN[slot](ctx) on a shadow stack from sp down to limit. Code
 * that must wait inside it (a split program loading part of itself) lets other threads run
 * with FN[yield_slot] (k_yield): CO_THREADS maps the coroutine to it */
int k_co_new(int slot, void *ctx, unsigned long sp, unsigned long limit, int yield_slot) LUAU_IMPORT(
    "function(slot, ctx, sp, lim, ys) local f = FN[slot] "
    "local co = coroutine.create(function() SP = sp SP_LIMIT = lim rt_heap_set(0) f(ctx) end) "
    "CO_THREADS[co] = FN[ys] return rt_href(co) end");
/* (each thread keeps its stack pointer, and the heap it uses, across a switch) */
/* resume a thread until it blocks (it yields 'cobalt.thread') or ends. A host function that
 * yields (task.wait, Lune's stdio...) resumes the coroutine that called it by itself, so only
 * the main thread may call one: a thread that does is stopped with an error */
int k_co_resume(int h) LUAU_IMPORT(
    "function(h) local co = rt_hget(h) local sp, lim, hp = SP, SP_LIMIT, rt_heap_get() "
    "local ok, tag = coroutine.resume(co) "
    "SP = sp SP_LIMIT = lim rt_heap_set(hp) "
    "if not ok then error(if type(tag) == 'string' then debug.traceback(co, tag) else tag, 0) end "
    "if tag ~= 'cobalt.thread' and coroutine.status(co) == 'suspended' then "
    "  error(debug.traceback(co, 'cobalt: a thread called a host function that yields; only the main thread may'), 0) end "
    "return if coroutine.status(co) == 'dead' then 1 else 0 end");
void k_co_drop(int h) LUAU_IMPORT("rt_hdrop");
/* console input from the host's _G.COBALT_READ(fd, max): bytes read, 0 at the end of the
 * input, -2 when nothing has arrived yet, -1 when the host provides no input */
int k_console_read(void *p, int max) LUAU_IMPORT(
    "function(p, max) local r = _G.COBALT_READ if not r then return -1 end "
    "local s = r(0, max) if s == nil then return -2 end s = string.sub(s, 1, max) "
    "buffer.writestring(MEM, p, s) return #s end");
int k_has_input(void) LUAU_IMPORT("function() return if _G.COBALT_READ then 1 else 0 end");
#endif
