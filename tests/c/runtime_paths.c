/* runtime paths: small memcpy/memmove/memset (expanded inline), malloc size classes, realloc in
 * place and moving, aligned allocations, strlen/memcmp word loops, 64-bit division */
#include <stdio.h>
#include <stdlib.h>
#include <string.h>
#include <stdint.h>

static volatile int K = 0;
static unsigned char buf[64];

static void dump(const char *tag) {
    unsigned h = 2166136261u;
    for (int i = 0; i < 64; i++) h = (h ^ buf[i]) * 16777619u;
    printf("%s %08x\n", tag, h);
}

int main(void) {
    for (int i = 0; i < 64; i++) buf[i] = (unsigned char)(i * 37 + 11);
    /* constant small lengths, overlapping both ways */
    memmove(buf + 1, buf, 16); dump("mm+1");
    memmove(buf, buf + 3, 15); dump("mm-3");
    memmove(buf + 5, buf + 7, 7); dump("mm7");
    memcpy(buf + 40, buf + 2, 13); dump("mc13");
    memcpy(buf + K + 20, buf + K + 30, 4); dump("mc4");
    memset(buf + 3, 0, 29); dump("ms0");
    memset(buf + 33, 0xAB, 11); dump("msab");
    memset(buf + K + 50, -1, 14); dump("msff");
    memset(buf + 9, 7, 0); memcpy(buf + 9, buf, 0); dump("zero");

    /* malloc: every size class up to 5000 bytes, written end to end, then freed in a shuffle */
    enum { N = 700 };
    unsigned char *p[N];
    size_t sz[N];
    unsigned long sum = 0;
    for (int i = 0; i < N; i++) {
        sz[i] = (size_t)(i * 7 + (i % 3)) % 5000;
        p[i] = malloc(sz[i]);
        if (((uintptr_t)p[i] & 7) != 0) printf("misaligned %d\n", i);
        memset(p[i], i & 255, sz[i]);
    }
    for (int i = 0; i < N; i++) {
        for (size_t k = 0; k < sz[i]; k++) if (p[i][k] != (i & 255)) { printf("clobbered %d\n", i); break; }
        sum += sz[i];
    }
    for (int i = 0; i < N; i += 2) free(p[i]);
    for (int i = 0; i < N; i += 2) { p[i] = calloc(sz[i] + 1, 1); for (size_t k = 0; k <= sz[i]; k++) if (p[i][k]) { printf("calloc %d\n", i); break; } }
    for (int i = 1; i < N; i += 2) free(p[i]);
    for (int i = 0; i < N; i += 2) free(p[i]);
    printf("sum %lu\n", sum);

    /* realloc: growing a buffer a byte at a time keeps its contents */
    char *s = 0;
    for (int i = 0; i < 3000; i++) {
        s = realloc(s, (size_t)i + 2);
        s[i] = (char)('a' + i % 26);
        s[i + 1] = 0;
    }
    printf("len %zu %c%c%c\n", strlen(s), s[0], s[1500], s[2999]);
    s = realloc(s, 10); s[9] = 0;
    printf("shrunk %s\n", s);
    free(s);

    /* aligned allocations */
    for (int a = 16; a <= 8192; a *= 2) {
        void *q = aligned_alloc((size_t)a, 24);
        if ((uintptr_t)q % (uintptr_t)a) printf("aligned_alloc %d\n", a);
        free(q);
    }

    /* strlen and memcmp around word boundaries */
    char str[40];
    for (int n = 0; n < 33; n++) {
        for (int off = 0; off < 4; off++) {
            memset(str, 'x', sizeof str);
            str[off + n] = 0;
            if (strlen(str + off) != (size_t)n) printf("strlen %d %d\n", n, off);
        }
    }
    char a1[24] = "abcdefghijklmnopqrstuvw", a2[24] = "abcdefghijklmnopqrstuvw";
    for (int i = 0; i < 23; i++) {
        a2[i] ^= 1;
        int c = memcmp(a1, a2, 23), c0 = memcmp(a1, a2, (size_t)i);
        printf("%d%d ", c < 0 ? -1 : c > 0, c0);
        a2[i] ^= 1;
    }
    printf("\n");

    /* 64-bit division: 32-bit divisors, wide divisors, quotients near 2^32 */
    uint64_t xs[] = {0, 1, 0xFFFFFFFFull, 0x100000000ull, 0x123456789ABCDEFull, 0xFFFFFFFFFFFFFFFFull, 0x8000000000000000ull, 0xFFFFFFFF00000001ull};
    uint64_t ds[] = {1, 3, 7, 0xFFFFFFFFull, 0x100000000ull, 0x100000001ull, 0xFFFFFFFFFFFFull, 0x8000000000000001ull, 0xFFFFFFFFFFFFFFFFull, 10};
    uint64_t acc = 0;
    for (unsigned i = 0; i < sizeof xs / sizeof *xs; i++)
        for (unsigned j = 0; j < sizeof ds / sizeof *ds; j++) {
            uint64_t x = xs[i] + (uint64_t)K, d = ds[j] + (uint64_t)K;
            acc = acc * 31 + x / d;
            acc = acc * 31 + x % d;
            int64_t sx = (int64_t)x, sd = (int64_t)d;
            if (sd != 0 && !(sx == INT64_MIN && sd == -1)) acc = acc * 31 + (uint64_t)(sx / sd) + (uint64_t)(sx % sd);
        }
    printf("div %llx\n", (unsigned long long)acc);
    return 0;
}
