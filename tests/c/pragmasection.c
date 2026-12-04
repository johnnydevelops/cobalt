/* #pragma clang section puts the globals after it in named sections (zero-initialized ones
 * in the bss section); __start_/__stop_ find them. A program can snapshot and restore its
 * own state this way. */
#include <stdio.h>
#include <string.h>

#pragma clang section bss="appbss" data="appdata"
static int counter;
static int limit = 10;
static char name[16] = "start";
static int zeros[8];
#pragma clang section bss="" data=""

extern char __start_appdata[], __stop_appdata[], __start_appbss[], __stop_appbss[];

static void work(void) {
    counter += 3;
    limit -= 1;
    strcpy(name, "changed");
    zeros[5] = 7;
}

int main(void) {
    static char data_copy[64], bss_copy[64];
    size_t nd = (size_t)(__stop_appdata - __start_appdata), nb = (size_t)(__stop_appbss - __start_appbss);
    printf("data %d, bss %d\n", nd >= sizeof limit + sizeof name, nb >= sizeof counter + sizeof zeros);
    memcpy(data_copy, __start_appdata, nd);
    memcpy(bss_copy, __start_appbss, nb);
    work();
    printf("after: %d %d %s %d\n", counter, limit, name, zeros[5]);
    memcpy(__start_appdata, data_copy, nd);
    memcpy(__start_appbss, bss_copy, nb);
    printf("restored: %d %d %s %d\n", counter, limit, name, zeros[5]);
    return 0;
}
