// A longjmp that passes through a C++ call made inside a try block (an invoke) on its way to a
// setjmp further out, and a C++ exception through the same call: the invoke's protected call
// raises the longjmp again itself, and enters the landing pad for the exception.
#include <csetjmp>
#include <cstdio>
struct Oops { const char *what() const { return "thrown"; } };

static std::jmp_buf env;
static int depth = 0;

__attribute__((noinline)) void leaf(int how) {
    if (how == 1) std::longjmp(env, 42);
    if (how == 2) throw Oops();
    printf("leaf returned normally\n");
}

__attribute__((noinline)) int middle(int how) {
    try {
        depth++;
        leaf(how);
        depth--;
        return 1;
    } catch (const Oops &e) {
        depth--;
        printf("caught: %s\n", e.what());
        return 2;
    }
}

int main() {
    for (int how = 0; how < 3; how++) {
        depth = 0;
        int r = setjmp(env);
        if (r == 0) {
            int m = middle(how);
            printf("how %d: middle returned %d\n", how, m);
        } else {
            printf("how %d: longjmp landed with %d (depth %d)\n", how, r, depth);
        }
    }
    return 0;
}
