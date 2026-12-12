// memcpy, memset, strlen, strcmp on short and medium strings
#include <cobalt.h>
#include <stdint.h>
#include <string.h>
static char buf[4096];
static char dst[4096];
COBALT_EXPORT(bench) unsigned bench(unsigned n) {
    for (int i = 0; i < 4095; i++) buf[i] = 'a' + (i * 7) % 26;
    buf[4095] = 0;
    uint32_t r = 0;
    for (unsigned i = 0; i < n; i++) {
        unsigned len = 8 + (i * 37) % 200;
        unsigned off = (i * 13) % 1000;
        memcpy(dst, buf + off, len);
        dst[len] = 0;
        r += strlen(dst);
        memset(dst + 4, 'z', len / 2);
        r += strcmp(dst, buf + off) > 0;
        char *c = strchr(dst, 'q');
        if (c) r += c - dst;
    }
    return r;
}
