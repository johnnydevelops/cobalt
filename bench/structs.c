// small struct copies and zeroing (memcpy and memset of a few bytes)
#include <cobalt.h>
#include <stdint.h>
#include <string.h>
struct v3 { float x, y, z; };
struct item { uint32_t key; struct v3 pos; uint32_t tag[3]; };
static struct item items[256];
__attribute__((noinline)) static void reset(struct item *it, uint32_t k) {
    memset(it, 0, sizeof *it);
    it->key = k;
}
COBALT_EXPORT(bench) unsigned bench(unsigned n) {
    uint32_t r = 0;
    for (unsigned i = 0; i < 256; i++) reset(&items[i], i * 2654435761u);
    for (unsigned i = 0; i < n; i++) {
        unsigned a = (i * 7) & 255, b = (i * 13 + 5) & 255;
        struct item t = items[a];
        items[a] = items[b];
        items[b] = t;
        struct v3 p = items[a].pos;
        p.x += 1.0f;
        items[b].pos = p;
        if ((i & 1023) == 0) reset(&items[i & 255], i);
        r += items[a].key ^ items[b].tag[1];
    }
    return r;
}
