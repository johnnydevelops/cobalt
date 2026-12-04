#include <stdio.h>
#include <stdlib.h>
#include <string.h>

struct Shape {
    virtual ~Shape() { printf("~Shape %s\n", name()); }
    virtual double area() const = 0;
    virtual const char *name() const { return "shape"; }
};
struct Rect : Shape {
    double w, h;
    Rect(double w, double h) : w(w), h(h) {}
    double area() const override { return w * h; }
    const char *name() const override { return "rect"; }
};
struct Square : Rect {
    explicit Square(double s) : Rect(s, s) {}
    const char *name() const override { return "square"; }
};
struct Circle : Shape {
    double r;
    explicit Circle(double r) : r(r) {}
    double area() const override { return 3.14159 * r * r; }
    ~Circle() override { printf("~Circle\n"); }
};

template <typename T, int N> struct Array {
    T data[N];
    int size() const { return N; }
    T &operator[](int i) { return data[i]; }
    template <typename F> void each(F f) { for (int i = 0; i < N; i++) f(data[i]); }
};
template <typename T> T maxof(T a, T b) { return a > b ? a : b; }

struct Counter {
    static int live;
    int id;
    Counter(int id) : id(id) { live++; printf("Counter(%d)\n", id); }
    Counter(const Counter &o) : id(o.id + 100) { live++; printf("copy %d\n", id); }
    ~Counter() { live--; printf("~Counter(%d)\n", id); }
};
int Counter::live = 0;
static Counter global_counter(7);

struct Vec2 {
    double x, y;
    Vec2 operator+(const Vec2 &o) const { return {x + o.x, y + o.y}; }
    Vec2 operator*(double s) const { return {x * s, y * s}; }
    bool operator==(const Vec2 &o) const { return x == o.x && y == o.y; }
};

namespace geo { int twice(int x) { return x * 2; } }

static int sum_lambda(int n) {
    int total = 0;
    auto add = [&total](int v) { total += v; };
    for (int i = 0; i < n; i++) add(i);
    auto sq = [](int v) { return v * v; };
    return total + sq(n);
}

int main() {
    Shape *shapes[] = {new Rect(2, 3), new Square(4), new Circle(1)};
    double total = 0;
    for (Shape *s : shapes) { printf("%s %.3f\n", s->name(), s->area()); total += s->area(); }
    printf("total %.3f\n", total);
    for (Shape *s : shapes) delete s;
    Array<int, 5> arr;
    for (int i = 0; i < arr.size(); i++) arr[i] = i * i;
    int acc = 0;
    arr.each([&](int v) { acc += v; });
    printf("acc %d max %d %.1f %c\n", acc, maxof(3, 9), maxof(2.5, -1.0), maxof('a', 'z'));
    {
        Counter a(1);
        Counter b = a;
        printf("live %d\n", Counter::live);
    }
    printf("live after %d\n", Counter::live);
    Vec2 v = (Vec2{1, 2} + Vec2{3, 4}) * 2;
    printf("vec %.1f %.1f %d\n", v.x, v.y, v == Vec2{8, 12});
    printf("ns %d lambda %d\n", geo::twice(21), sum_lambda(10));
    int *nums = new int[10];
    for (int i = 0; i < 10; i++) nums[i] = 10 - i;
    printf("arr %d %d\n", nums[0], nums[9]);
    delete[] nums;
    return 0;
}
