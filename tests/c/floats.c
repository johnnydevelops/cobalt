#include "test.h"
double sqrt(double); double sin(double); double floor(double); double fabs(double); double pow(double, double); double fmod(double, double);
static volatile double vd[] = {0.5, -1.25, 3.0, 1e-3, 123.456, -0.0};
static volatile float vf[] = {0.1f, 3.5f, -2.25f, 16777217.0f};
int main(void) {
    double acc = 0;
    for (int i = 0; i < 6; i++) {
        double a = vd[i];
        acc += a * a - a / 3.0;
        put_f64(a * 2); putchar(' '); put_f64(sqrt(fabs(a))); putchar(' '); put_f64(floor(a)); putchar(' ');
        put_f64(fmod(a * 10, 3)); putchar(' '); put_i64((int)a); putchar(' '); put_i64((long long)(a * 1000)); putchar(' ');
        put_i64(a < 1.0); put_i64(a == 0.0); put_i64(a != a);
        nl();
    }
    SHOWF("acc", acc);
    float f = 0;
    for (int i = 0; i < 4; i++) { f += vf[i] * 0.3f; put_f64(f); nl(); }
    float g = vf[3]; SHOWF("f32 round", g + 1.0f);
    SHOWF("pow", pow(2.0, 10.5));
    SHOWF("sin", sin(1.0));
    double x = 1.0; for (int i = 0; i < 50; i++) x = x * 1.1 + 0.01;
    SHOWF("x", x);
    SHOW("cast", (unsigned)(double)4000000000.0);
    SHOW("cast2", (int)(float)-123.9f);
    union { double d; unsigned long long u; } un; un.d = vd[4]; put_hex(un.u); nl();
    union { float f; unsigned u; } uf; uf.f = vf[0]; put_hex(uf.u); nl();
    return 0;
}
