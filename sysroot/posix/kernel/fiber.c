/* Fibers (see <cobalt/fiber.h>).
 *
 * Luau coroutines are asymmetric: a coroutine can only yield back to whoever resumed it. Here
 * the thread's own (root) context runs a dispatcher while any fiber runs: a fiber switching to
 * another fiber yields "switch to X" to the dispatcher, which resumes X; switching back to the
 * root ends the dispatcher. A plain yield from a fiber (a cooperative thread blocking) is
 * passed on up to the thread scheduler. */
#include "kernel.h"
#include <cobalt/fiber.h>


/* run fibers from the root context until one switches back to it; a fiber's thread blocking
 * (a 'cobalt.thread' yield) passes through to the thread scheduler */
void k_fiber_run(int h) LUAU_IMPORT(
    "function(h) local sp, lim = SP, SP_LIMIT local target = h "
    "while target ~= 0 do "
    "  local co = rt_hget(target) "
    "  local ok, tag, nxt = coroutine.resume(co) "
    "  SP = sp SP_LIMIT = lim "
    "  if not ok then error(if type(tag) == 'string' then debug.traceback(co, tag) else tag, 0) end "
    "  if tag == 'cobalt.fiber' then target = nxt "
    "  elseif coroutine.status(co) == 'dead' then error('cobalt: a fiber returned', 0) "
    "  else coroutine.yield(tag) SP = sp SP_LIMIT = lim end "
    "end end");
/* from a fiber: switch to fiber h (0: the root) */
void k_fiber_yield_to(int h) LUAU_IMPORT(
    "function(h) local sp, lim = SP, SP_LIMIT coroutine.yield('cobalt.fiber', h) SP = sp SP_LIMIT = lim end");

void cobalt_fiber_init(cobalt_fiber *f, void (*entry)(void *), void *arg, void *stack, size_t size) {
    unsigned long top = ((unsigned long)stack + size) & ~15ul;
    f->root = 0;
    f->handle = k_co_new((int)(unsigned long)entry, arg, top, (unsigned long)stack, (int)(unsigned long)k_yield);
}

void cobalt_fiber_init_current(cobalt_fiber *f) {
    f->handle = 0;
    f->root = 1;
}

void cobalt_fiber_swap(cobalt_fiber *from, cobalt_fiber *to) {
    if (from == to) return;
    if (from->root) {
        if (!to->root) k_fiber_run(to->handle);
    } else {
        k_fiber_yield_to(to->root ? 0 : to->handle);
    }
}

void cobalt_fiber_destroy(cobalt_fiber *f) {
    if (f->handle) k_co_drop(f->handle);
    f->handle = 0;
}
