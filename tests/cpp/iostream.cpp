#include <iomanip>
#include <iostream>
#include <sstream>
#include <string>
#include <vector>
#include <map>
#include <regex>

struct Point { int x, y; };
std::ostream &operator<<(std::ostream &os, const Point &p) { return os << "(" << p.x << ", " << p.y << ")"; }

int main() {
    std::cout << "ints " << 42 << ' ' << -7 << ' ' << 4000000000u << ' ' << -1234567890123LL << '\n';
    std::cout << "floats " << 3.5 << ' ' << 0.1 << ' ' << 1e20 << ' ' << 2.0 / 3 << '\n';
    std::cout << std::fixed << std::setprecision(2) << 3.14159 << ' ' << std::scientific << 12345.678 << std::defaultfloat << '\n';
    std::cout << std::hex << 255 << ' ' << std::showbase << 255 << std::dec << ' ' << std::oct << 8 << std::dec << '\n';
    std::cout << std::setw(8) << std::left << "left" << '|' << std::setw(8) << std::right << "right" << '|' << std::setfill('*') << std::setw(6) << 42 << '\n';
    std::cout << std::boolalpha << true << ' ' << false << std::noboolalpha << ' ' << true << '\n';
    std::cout << Point{3, -4} << std::endl;
    std::ostringstream os;
    for (int i = 0; i < 5; i++) os << i * i << (i < 4 ? "," : "");
    std::cout << "joined " << os.str() << '\n';
    std::istringstream in("10 20.5 hello 0x1F\nsecond line here");
    int a; double b; std::string w; int h;
    in >> a >> b >> w >> std::hex >> h;
    std::string line;
    std::getline(in >> std::ws, line);
    std::cout << a + 1 << ' ' << b * 2 << ' ' << w << ' ' << std::dec << h << " [" << line << "]\n";
    std::map<std::string, int> counts;
    std::istringstream text("a b a c b a");
    for (std::string t; text >> t;) counts[t]++;
    for (auto &[k, v] : counts) std::cout << k << ':' << v << ' ';
    std::cout << '\n';
    std::regex re("(\\w+)@(\\w+)\\.com");
    std::smatch m;
    std::string email = "contact: alice@example.com now";
    if (std::regex_search(email, m, re)) std::cout << "user=" << m[1] << " domain=" << m[2] << '\n';
    std::cout << std::regex_replace(std::string("a1b22c333"), std::regex("[0-9]+"), "#") << '\n';
    return 0;
}
