#include <algorithm>
#include <array>
#include <cstdio>
#include <cstring>
#include <deque>
#include <functional>
#include <list>
#include <map>
#include <memory>
#include <numeric>
#include <optional>
#include <queue>
#include <set>
#include <stack>
#include <stdexcept>
#include <string>
#include <string_view>
#include <tuple>
#include <unordered_map>
#include <unordered_set>
#include <utility>
#include <variant>
#include <vector>

struct Animal {
    virtual ~Animal() = default;
    virtual std::string speak() const = 0;
};
struct Dog : Animal { std::string speak() const override { return "woof"; } };
struct Cat : Animal { std::string speak() const override { return "meow"; } };

template <typename C> static void show(const char *label, const C &c) {
    printf("%s:", label);
    for (const auto &x : c) printf(" %d", (int)x);
    printf("\n");
}

static std::string join(const std::vector<std::string> &v, const std::string &sep) {
    std::string out;
    for (size_t i = 0; i < v.size(); i++) { if (i) out += sep; out += v[i]; }
    return out;
}

int main() {
    std::vector<int> v(20);
    std::iota(v.begin(), v.end(), -5);
    std::reverse(v.begin(), v.end());
    std::stable_sort(v.begin(), v.end(), [](int a, int b) { return (a & 3) < (b & 3); });
    show("sorted by low bits", v);
    v.erase(std::remove_if(v.begin(), v.end(), [](int x) { return x % 3 == 0; }), v.end());
    show("removed", v);
    printf("sum %d max %d count>4 %ld\n", std::accumulate(v.begin(), v.end(), 0), *std::max_element(v.begin(), v.end()),
           (long)std::count_if(v.begin(), v.end(), [](int x) { return x > 4; }));
    std::sort(v.begin(), v.end());
    printf("binary_search %d lower_bound %d\n", std::binary_search(v.begin(), v.end(), 7), (int)(std::lower_bound(v.begin(), v.end(), 8) - v.begin()));

    std::string s = "The quick brown fox";
    std::string up = s;
    std::transform(up.begin(), up.end(), up.begin(), [](char c) { return (char)toupper(c); });
    printf("%s | %s | find %zu | substr %s | %d\n", s.c_str(), up.c_str(), s.find("brown"), s.substr(4, 5).c_str(), s < up);
    std::string_view sv(s);
    sv.remove_prefix(4);
    printf("view %.*s %zu\n", (int)sv.size(), sv.data(), sv.find('o'));
    std::vector<std::string> words;
    for (size_t i = 0, j; i < s.size(); i = j + 1) { j = s.find(' ', i); if (j == std::string::npos) j = s.size(); words.push_back(s.substr(i, j - i)); }
    std::sort(words.begin(), words.end());
    printf("%s\n", join(words, ",").c_str());
    printf("to_string %s %s stoi %d stod %.2f\n", std::to_string(-42).c_str(), std::to_string(1234567890123LL).c_str(), std::stoi("  77abc"), std::stod("2.5e1"));

    std::map<std::string, int> freq;
    for (char c : std::string("mississippi")) freq[std::string(1, c)]++;
    for (auto &[k, n] : freq) printf("%s=%d ", k.c_str(), n);
    printf("\n");
    std::unordered_map<int, int> sq;
    for (int i = 0; i < 100; i++) sq[i * 7 % 101] = i;
    long total = 0;
    for (auto &p : sq) total += p.first * p.second;
    printf("unordered %zu %ld %d\n", sq.size(), total, sq.count(50) ? sq[50] : -1);
    std::set<int> st{5, 1, 9, 3, 7, 3};
    std::unordered_set<std::string> us{"a", "b", "a"};
    show("set", st);
    printf("uset %zu\n", us.size());

    std::deque<int> dq;
    for (int i = 0; i < 5; i++) { dq.push_back(i); dq.push_front(-i); }
    show("deque", dq);
    std::list<int> lst{4, 1, 3};
    lst.sort();
    lst.push_front(0);
    show("list", lst);
    std::priority_queue<int> pq;
    for (int x : {3, 1, 4, 1, 5, 9, 2, 6}) pq.push(x);
    printf("pq:");
    while (!pq.empty()) { printf(" %d", pq.top()); pq.pop(); }
    printf("\n");
    std::stack<int> stk;
    stk.push(1); stk.push(2);
    printf("stack top %d size %zu\n", stk.top(), stk.size());

    std::vector<std::unique_ptr<Animal>> zoo;
    zoo.push_back(std::make_unique<Dog>());
    zoo.push_back(std::make_unique<Cat>());
    for (auto &a : zoo) printf("%s ", a->speak().c_str());
    std::shared_ptr<Animal> shared = std::make_shared<Dog>();
    std::weak_ptr<Animal> weak = shared;
    printf("use_count %ld expired %d\n", (long)shared.use_count(), weak.expired());
    shared.reset();
    printf("expired after reset %d\n", weak.expired());

    std::function<int(int)> fact = [&](int n) { return n <= 1 ? 1 : n * fact(n - 1); };
    auto add = std::bind([](int a, int b) { return a + b; }, std::placeholders::_1, 100);
    printf("fact %d bind %d\n", fact(10), add(5));
    std::optional<std::string> maybe;
    printf("optional %d %s\n", maybe.has_value(), maybe.value_or("none").c_str());
    std::variant<int, std::string, double> var = std::string("text");
    printf("variant %zu %s\n", var.index(), std::get<std::string>(var).c_str());
    var = 3.5;
    std::visit([](auto &&x) { printf("visit %s\n", std::is_same_v<std::decay_t<decltype(x)>, double> ? "double" : "other"); }, var);
    auto [a, b, c] = std::make_tuple(1, std::string("two"), 3.0);
    printf("tuple %d %s %.1f\n", a, b.c_str(), c);
    std::array<int, 4> arr{4, 2, 8, 6};
    std::sort(arr.begin(), arr.end(), std::greater<int>());
    show("array", arr);

    try {
        std::vector<int> small(3);
        (void)small.at(10);
    } catch (const std::out_of_range &e) {
        printf("out_of_range caught\n");
    }
    try {
        throw std::runtime_error("custom failure");
    } catch (const std::exception &e) {
        printf("exception: %s\n", e.what());
    }
    std::vector<std::vector<int>> grid(5, std::vector<int>(5));
    for (int i = 0; i < 5; i++) for (int j = 0; j < 5; j++) grid[i][j] = i * j;
    int diag = 0;
    for (int i = 0; i < 5; i++) diag += grid[i][i];
    printf("grid %d\n", diag);
    return 0;
}
