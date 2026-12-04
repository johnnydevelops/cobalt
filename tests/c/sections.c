/* Tables gathered by the linker: entries placed in a named section, found through the
 * __start_/__stop_ symbols GNU ld defines (as Linux initcalls and many plugin systems do). */
#include <stdio.h>

struct command {
    const char *name;
    int (*run)(int);
};

#define COMMAND(n, f) \
    static const struct command cmd_##n __attribute__((used, section("commands"), aligned(4))) = {#n, f}

static int twice(int x) { return 2 * x; }
static int square(int x) { return x * x; }
static int negate(int x) { return -x; }

COMMAND(twice, twice);
COMMAND(square, square);
COMMAND(negate, negate);

extern const struct command __start_commands[], __stop_commands[];

int main(void) {
    int n = (int)(__stop_commands - __start_commands);
    printf("%d commands\n", n);
    int total = 0;
    for (const struct command *c = __start_commands; c < __stop_commands; c++) total += c->run(7);
    printf("total %d\n", total);
    return 0;
}
