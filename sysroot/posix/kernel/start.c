#include <stddef.h>
/* Program entry: musl's __libc_start_main expects argv, the environment and the auxiliary
 * vector laid out one after another, as the Linux kernel leaves them on the initial stack. */
int __libc_start_main(int (*)(int, char **, char **), int, char **, void (*)(void), void (*)(void), void (*)(void));

static char prog[] = "program";
static char *initial[] = {prog, 0, /* environment */ 0, /* auxv: AT_NULL */ 0, 0};

int __cobalt_start_main(int (*main)(int, char **, char **)) {
    return __libc_start_main(main, 1, initial, 0, 0, 0);
}
