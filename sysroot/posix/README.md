# Cobalt POSIX layer

`--posix` builds link [musl](https://musl.libc.org) (MIT; fetched by `cobalt setup`) instead of
Cobalt's own small C library, for programs that need a POSIX environment.

- `arch/cobalt/`: musl's architecture files for Cobalt (ILP32, `long double` is `double`,
  system calls go to the kernel below, cooperative threads).
- `kernel/`: the kernel those system calls reach, written in C and compiled by Cobalt: an
  in-memory file system, file descriptors, pipes, `poll`, `mmap`, clocks, signals, and
  threads and coroutines on Luau coroutines.

Threads are cooperative: each `pthread` is a Luau coroutine with its own shadow stack and
thread pointer, and a thread gives up the CPU only in a blocking system call (`futex`,
`nanosleep`, `sched_yield`). When the main thread blocks, the kernel runs the other threads
until main can continue. Thread stacks default to 8 MiB, as with glibc on Linux, and a
thread that outgrows its stack stops with `stack overflow` instead of overwriting the heap
below it. `thread_local` variables work: Cobalt lays them out as one image,
which musl copies for each thread below its thread pointer.

The host passes the command line in `_G.COBALT_ARGS` (a table of strings; `cobalt run file.c
--posix -- args` sets it) and can provide files in `_G.COBALT_FILES` (path → contents), which
appear in the in-memory file system when the program starts. Console input comes from
`_G.COBALT_READ(fd, max)`, if the host defines it: the next bytes, `nil` for none yet, or `""`
at the end of the input.

POSIX timers work for timers that notify a thread: musl runs `SIGEV_THREAD` callbacks on a
helper thread that waits for the expiry in `sigwaitinfo`, and the kernel delivers expiries
there (there are no asynchronous signals). Memory from `mmap` is freed when a whole mapping is
unmapped, so threads' stacks are reused, detached threads' too.

A program can define `long __cobalt_syscall_hook(long n, long a, ..., long f, int *handled)` to
see every system call first; setting `*handled` makes its return value the result. It can
also define `void __cobalt_thread_resumed(void)`, called in a thread when it runs again after
others did, to swap state that each thread keeps in shared memory, and `void
__cobalt_thread_yielding(void)`, called in a thread before it lets others run. When a thread fails, the
error carries that thread's Luau traceback.

Only the main thread may call host functions that yield (`task.wait`, Lune's `stdio`): the
host resumes the coroutine that yielded by itself, so a thread that does is stopped with an
error. With a host scheduler (`task`, or `_G.task`), the kernel sleeps with `task.wait` on the
main thread when nothing can run, and while threads work it gives the host a turn at least
every 12 ms, so a Roblox frame is never held up for long.

`<cobalt/fiber.h>` provides fibers (symmetric coroutines, like `ucontext`) on Luau coroutines,
for programs that bring their own coroutine layer.

The headers in `arch/cobalt/bits/` (and `kstat.h`) are adapted from musl's i386 port and are
under musl's MIT license; see `arch/cobalt/COPYRIGHT.musl`.
