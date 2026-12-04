#include <stdio.h>
#include <string.h>

struct Base { virtual ~Base() {} virtual const char *who() const { return "Base"; } int code = 1; };
struct Derived : Base { const char *who() const override { return "Derived"; } Derived() { code = 2; } };
struct Other { virtual ~Other() {} int z = 5; };
struct Multi : Other, Derived { Multi() { code = 3; } const char *who() const override { return "Multi"; } };

struct Guard {
    const char *name;
    explicit Guard(const char *n) : name(n) { printf("enter %s\n", n); }
    ~Guard() { printf("leave %s\n", name); }
};

static int depth = 0;
static void thrower(int kind) {
    Guard g("thrower");
    depth++;
    switch (kind) {
    case 0: throw 42;
    case 1: throw Derived();
    case 2: throw "a string";
    case 3: throw Multi();
    case 4: throw 2.5;
    case 5: { static Derived d; throw &d; }
    default: break;
    }
    printf("no throw\n");
}

static int catcher(int kind) {
    try {
        Guard g("catcher");
        thrower(kind);
        return 0;
    } catch (int v) {
        printf("caught int %d\n", v);
        return 1;
    } catch (const Base &b) {
        printf("caught Base& %s code=%d\n", b.who(), b.code);
        return 2;
    } catch (const char *s) {
        printf("caught string %s\n", s);
        return 3;
    } catch (Base *p) {
        printf("caught Base* %s\n", p->who());
        return 5;
    } catch (...) {
        printf("caught something else\n");
        return 4;
    }
}

static void rethrower() {
    try {
        thrower(1);
    } catch (Derived &d) {
        printf("rethrowing %s\n", d.who());
        d.code = 77;
        throw;
    }
}

static int nested() {
    try {
        try {
            throw 1;
        } catch (int x) {
            printf("inner %d\n", x);
            throw x + 1;
        }
    } catch (int y) {
        printf("outer %d\n", y);
        return y;
    }
    return 0;
}

int main() {
    for (int k = 0; k <= 6; k++) printf("-> %d\n", catcher(k));
    try { rethrower(); } catch (Base &b) { printf("after rethrow %s %d\n", b.who(), b.code); }
    printf("nested %d\n", nested());
    Base *b = new Multi();
    Derived *d = dynamic_cast<Derived *>(b);
    Other *o = dynamic_cast<Other *>(b);
    Multi *m = dynamic_cast<Multi *>(o);
    printf("dynamic_cast %s %d %d %d\n", d ? d->who() : "null", o ? o->z : -1, m == b, dynamic_cast<Multi *>(new Base()) == nullptr);
    printf("depth %d\n", depth);
    return 0;
}
