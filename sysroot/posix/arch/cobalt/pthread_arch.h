/* The thread pointer lives in a variable the kernel switches with the running thread. */
extern uintptr_t __cobalt_tp;
static inline uintptr_t __get_tp(void) { return __cobalt_tp; }

#define MC_PC gregs[0]
