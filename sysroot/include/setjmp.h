#ifndef _SETJMP_H
#define _SETJMP_H
#include <_cobalt_defs.h>
_COBALT_BEGIN
/* Cobalt implements setjmp/longjmp with Luau errors: the buffer holds a token that identifies
 * the setjmp call it was filled by. */
typedef int jmp_buf[4];
typedef int sigjmp_buf[4];
int setjmp(jmp_buf) __attribute__((returns_twice));
_COBALT_NORETURN void longjmp(jmp_buf, int);
int _setjmp(jmp_buf) __attribute__((returns_twice));
_COBALT_NORETURN void _longjmp(jmp_buf, int);
int sigsetjmp(sigjmp_buf, int) __attribute__((returns_twice));
_COBALT_NORETURN void siglongjmp(sigjmp_buf, int);
_COBALT_END
#define setjmp setjmp
#endif
