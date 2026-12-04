// std::sort of pseudo-random data (the comparison inlines)
#include <cobalt.h>
#include <algorithm>
#include <cstdint>
#include <vector>
extern "C" COBALT_EXPORT(bench) unsigned bench(unsigned n) {
    std::vector<uint32_t> v(n);
    for (uint32_t i = 0; i < n; i++) v[i] = (i * 2654435761u) ^ (i >> 3);
    std::sort(v.begin(), v.end());
    return v[n / 2];
}
