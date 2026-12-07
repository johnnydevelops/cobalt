// C++ on musl (--posix): libc++ containers and strings, exceptions, virtual calls, static init
#include <cstdio>
#include <map>
#include <memory>
#include <stdexcept>
#include <string>
#include <vector>
#include <algorithm>
#include <unistd.h>

struct Shape {
    virtual ~Shape() = default;
    virtual double area() const = 0;
};
struct Square : Shape {
    double s;
    explicit Square(double s) : s(s) {}
    double area() const override { return s * s; }
};
static std::string greeting = std::string("hello, ") + "musl";

int main() {
    std::vector<std::unique_ptr<Shape>> shapes;
    for (int i = 1; i <= 4; i++) shapes.push_back(std::make_unique<Square>(i));
    double total = 0;
    for (auto &s : shapes) total += s->area();
    std::map<std::string, int> counts;
    for (const char *w : {"b", "a", "b", "c", "b"}) counts[w]++;
    std::string out;
    for (auto &[k, v] : counts) out += k + "=" + std::to_string(v) + " ";
    std::vector<int> v = {5, 3, 9, 1};
    std::sort(v.begin(), v.end());
    try {
        throw std::runtime_error("caught");
    } catch (const std::exception &e) {
        printf("%s %s\n", greeting.c_str(), e.what());
    }
    printf("area %.0f, %s, sorted %d %d %d %d, pid>0 %d\n", total, out.c_str(), v[0], v[1], v[2], v[3], getpid() > 0);
    return 0;
}
