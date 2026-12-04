/* jump to pc on a new stack: only __unmapself uses this (a detached thread freeing its own
 * stack, then exiting). Calling pc on the current stack is fine: munmap returns the stack's
 * block to the heap, and no other thread runs (or allocates) before the thread exits. */
#define CRTJMP(pc,sp) ((void)(sp), ((void (*)(void))(pc))())
#define REL_SYMBOLIC 0
#define REL_GOT 0
#define REL_PLT 0
#define REL_RELATIVE 0
#define REL_OFFSET 0
#define REL_COPY 0
#define REL_DTPMOD 0
#define REL_DTPOFF 0
#define REL_TPOFF 0
#define REL_TLSDESC 0
