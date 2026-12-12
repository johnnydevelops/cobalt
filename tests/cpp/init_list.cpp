// Containers built from initializer lists of {int, pointer} pairs, as globals and locals. The
// list is a stack array copied from a constant and walked by a pointer that starts a constant
// past another object of the frame: promotion once took that array for unread (only the
// other object escaped), and dropped the copy.
#include <cstdio>
#include <map>
#include <string>
#include <vector>

static const std::map<int, const char *> NAMES = {
    {0, "none"}, {1, "linear"}, {2, "yarn"}, {3, "longrope"},
};

int main() {
    for (auto &kv : NAMES) printf("global %d %s\n", kv.first, kv.second);
    std::map<int, const char *> local = {{5, "five"}, {6, "six"}, {7, "seven"}};
    for (auto &kv : local) printf("local %d %s\n", kv.first, kv.second);
    std::vector<std::pair<int, const char *>> v = {{1, "a"}, {2, "b"}, {3, "c"}, {4, "d"}};
    for (auto &p : v) printf("vector %d %s\n", p.first, p.second);
    std::map<std::string, int> s = {{"x", 1}, {"y", 2}};
    for (auto &kv : s) printf("strings %s %d\n", kv.first.c_str(), kv.second);
    return 0;
}
