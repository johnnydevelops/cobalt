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
until main can continue. `thread_local` variables work: Cobalt lays them out as one image,
which musl copies for each thread below its thread pointer.

The host passes the command line in `_G.COBALT_ARGS` (a table of strings; `cobalt run file.c
--posix -- args` sets it) and can provide files in `_G.COBALT_FILES` (path → contents), which
appear in the in-memory file system when the program starts.

`<cobalt/fiber.h>` provides fibers (symmetric coroutines, like `ucontext`) on Luau coroutines,
for programs that bring their own coroutine layer.

The headers in `arch/cobalt/bits/` (and `kstat.h`) are adapted from musl's i386 port and are
under musl's MIT license; see `arch/cobalt/COPYRIGHT.musl`.
