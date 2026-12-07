/* Cobalt: C/C++ to Luau. Exports and Luau interop. */
#ifndef COBALT_H
#define COBALT_H

/* Export a function as a field of the module table returned by the ModuleScript:
 *     COBALT_EXPORT(fib) int fib(int n) { ... }
 * Exported functions take and return numbers, booleans and pointers. Integers are passed
 * as signed numbers; 64-bit integers are converted to and from Luau numbers. */
#define COBALT_EXPORT(name) __attribute__((export_name(#name), used))

/* Declare a function implemented by a Luau expression. Every call to it calls that Luau
 * function directly:
 *     double noise(double x) LUAU_IMPORT("math.noise");
 *     void say(int n) LUAU_IMPORT("function(n) print('n =', n) end");
 * Arguments follow the same conventions as exports. */
#define LUAU_IMPORT(code) __asm__("luau::" code)

/* Stack unwinding, for fork. __cobalt_unwind_call(fn, arg, u) calls fn(arg). When code it
 * calls calls __cobalt_unwind(tag), the stack unwinds back to __cobalt_unwind_call, which
 * returns with u->state set (and u->tag); the frames in between are kept in that state.
 * Calling __cobalt_unwind_call again with u->state set rewinds them: the same functions are
 * re-entered with the same variables, and __cobalt_unwind returns u->value. A state can be
 * rewound any number of times, on any thread, until __cobalt_unwind_free. Memory is not part
 * of it: the stack (the frames' memory, from where the unwind was up) and whatever the frames
 * point to must hold what they did at the unwind, as with fork's copy of the memory.
 * (`cobalt --unwind=<input>` limits the code that takes part to those inputs.) */
struct cobalt_unwind {
    int state, tag, value;
};
int __cobalt_unwind(int tag) LUAU_IMPORT("rt_uw_unwind");
int __cobalt_unwind_call(int (*fn)(void *), void *arg, struct cobalt_unwind *u) LUAU_IMPORT("function(f, a, u) return rt_uw_call(FN[f], a, u) end");
void __cobalt_unwind_free(int state) LUAU_IMPORT("rt_uw_free");

/* Heaps, for fork. Heap 0 is the program's. Another heap allocates in chunks it takes from
 * heap 0, so everything in it lies in ranges (__cobalt_heap_chunks) that can be copied and
 * swapped as a whole: a forked process's own memory. malloc and free use the calling
 * thread's heap (__cobalt_heap_use, which returns the one it replaces); free of a block of
 * heap 0 returns it there, and of another heap's leaves it alone. A clone holds the same
 * blocks at the same addresses, with free lists of its own: giving each its own copy of the
 * chunks' contents is the caller's part. A dropped heap's chunks that no clone holds go
 * back to heap 0. */
int __cobalt_heap_new(void) LUAU_IMPORT("rt_heap_new");
int __cobalt_heap_clone(int heap) LUAU_IMPORT("rt_heap_clone");
void __cobalt_heap_drop(int heap) LUAU_IMPORT("rt_heap_drop");
int __cobalt_heap_use(int heap) LUAU_IMPORT("function(h) local p = rt_heap_get() rt_heap_set(h) return p end");
/* the heap's chunks, as (start, bytes in use) pairs: up to max of them; returns how many */
int __cobalt_heap_chunks(int heap, unsigned *out, int max) LUAU_IMPORT("rt_heap_chunks");

#endif
