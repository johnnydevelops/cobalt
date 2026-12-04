#include "test.h"
typedef unsigned long size_t;
void *malloc(size_t); void free(void *); void *realloc(void *, size_t); void *memcpy(void *, const void *, size_t); void *memset(void *, int, size_t);
struct Point { int x, y; };
struct Shape { char tag; double w; struct Point pts[3]; short id; };
struct Node { int v; struct Node *next; };
static struct Shape g_shapes[4] = {{'a', 1.5, {{1, 2}, {3, 4}, {5, 6}}, 7}, {'b', 2.5, {{7, 8}}, 9}};
static const char *g_names[] = {"zero", "one", "two", "three"};
static int g_counter = 10;
static int *g_ptr = &g_counter;
static struct Point mkpt(int x, int y) { struct Point p = {x, y}; return p; }
static struct Shape mod(struct Shape s) { s.w *= 2; s.pts[1].y = 99; return s; }
static int sum_list(struct Node *n) { int s = 0; for (; n; n = n->next) s += n->v; return s; }
static volatile int SZ = 50;
/* memory accesses around calls that grow the heap (the Luau buffer is replaced) */
/* (recursive, so that Cobalt doesn't inline it) */
static __attribute__((noinline)) int *grow_alloc(int n, int depth) {
    if (depth > 0) { int *p = grow_alloc(n, depth - 1); p[depth] += depth; return p; }
    int *p = malloc(n * sizeof(int)); p[0] = p[1] = p[2] = 0; p[n - 1] = n; return p;
}
static __attribute__((noinline)) int grow_mix(int *a) {
    a[0] = 11; a[1] = 22;
    int *big = grow_alloc(2000000, 2);
    a[2] = a[0] + a[1];
    big[0] = a[2];
    int *big2 = grow_alloc(3000000, 2);
    big2[5] = big[0] + big[1999999];
    int r = a[0] + a[1] + a[2] + big2[5] + big2[2999999] + big2[2] + big[1];
    free(big); free(big2);
    return r;
}
int main(void) {
    SHOW("sizeof shape", sizeof(struct Shape));
    for (int i = 0; i < 2; i++) { struct Shape *s = &g_shapes[i]; putchar(s->tag); put_f64(s->w); SHOW(" id", s->id + s->pts[0].x + s->pts[2].y); }
    struct Shape m = mod(g_shapes[0]);
    SHOWF("m.w", m.w); SHOW("m.pts", m.pts[1].y); SHOWF("orig.w", g_shapes[0].w);
    for (int i = 0; i < 4; i++) { put_str(g_names[i]); nl(); }
    *g_ptr += 5; SHOW("counter", g_counter);
    struct Point p = mkpt(3, -4); SHOW("p", p.x * 10 + p.y);
    int n = SZ;
    int *arr = malloc(n * sizeof(int));
    for (int i = 0; i < n; i++) arr[i] = (i * 37) % 101;
    /* insertion sort */
    for (int i = 1; i < n; i++) { int v = arr[i], j = i - 1; while (j >= 0 && arr[j] > v) { arr[j + 1] = arr[j]; j--; } arr[j + 1] = v; }
    for (int i = 0; i < n; i += 7) { put_i64(arr[i]); putchar(' '); } nl();
    arr = realloc(arr, 2 * n * sizeof(int));
    memcpy(arr + n, arr, n * sizeof(int));
    SHOW("copied", arr[n + 10] + arr[2 * n - 1]);
    memset(arr, 0, n * sizeof(int));
    SHOW("zeroed", arr[5] + arr[n + 5]);
    free(arr);
    struct Node *head = 0;
    for (int i = 1; i <= 10; i++) { struct Node *nd = malloc(sizeof *nd); nd->v = i * i; nd->next = head; head = nd; }
    SHOW("list", sum_list(head));
    char buf[32]; int k = 0;
    for (const char *s = "hello, world"; *s; s++) buf[k++] = (*s >= 'a' && *s <= 'z') ? (char)(*s - 32) : *s;
    buf[k] = 0; put_str(buf); nl();
    int vla[n]; for (int i = 0; i < n; i++) vla[i] = i * 3; SHOW("vla", vla[n - 1] + vla[n / 2]);
    unsigned char bytes[8] = {1, 2, 3, 4, 5, 6, 7, 8};
    unsigned u; memcpy(&u, bytes + 1, 4); put_hex(u); nl();
    unsigned long long ull; memcpy(&ull, bytes, 8); put_hex(ull); nl();
    int small[4]; SHOW("grow", grow_mix(small));
    return 0;
}
