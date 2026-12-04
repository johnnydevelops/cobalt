/* A program can intercept system calls by defining __cobalt_syscall_hook: here uname reports
 * another system name and getpid a fixed number, and everything else goes to the kernel. */
#include <stdio.h>
#include <string.h>
#include <sys/syscall.h>
#include <sys/utsname.h>
#include <unistd.h>

long __cobalt_syscall_hook(long n, long a, long b, long c, long d, long e, long f, int *handled) {
    (void)b, (void)c, (void)d, (void)e, (void)f;
#ifdef __COBALT__
    if (n == SYS_uname) {
        struct utsname *u = (struct utsname *)a;
        memset(u, 0, sizeof *u);
        strcpy(u->sysname, "Linux");
        strcpy(u->machine, "hooked");
        *handled = 1;
        return 0;
    }
    if (n == SYS_getpid) {
        *handled = 1;
        return 4242;
    }
#else
    (void)n, (void)a, (void)handled;
#endif
    return 0;
}

int main(void) {
    struct utsname u;
    uname(&u);
#ifdef __COBALT__
    printf("%s %s %d\n", u.sysname, u.machine, (int)getpid());
#else
    printf("Linux hooked 4242\n"); /* what the hook makes Cobalt report */
#endif
    printf("write still works\n");
    return 0;
}
