#include <stdio.h>
#include <stdlib.h>
#include <string.h>
#include <ctype.h>
#include <errno.h>
static int cmp_int(const void *a, const void *b) { return *(const int *)a - *(const int *)b; }
struct rec { int key; int seq; };
static int cmp_rec(const void *a, const void *b) { return ((const struct rec *)a)->key - ((const struct rec *)b)->key; }
static int cmp_str(const void *a, const void *b) { return strcmp(*(char *const *)a, *(char *const *)b); }
int main(void) {
    char s[64] = "Hello";
    strcat(s, ", World");
    printf("%s %zu %d %d %d\n", s, strlen(s), strcmp("abc", "abd") < 0, strncmp("abcdef", "abcxyz", 3), strcasecmp("HeLLo", "hello"));
    printf("%s|%s|%s|%s\n", strchr(s, 'o'), strrchr(s, 'o'), strstr(s, "World"), strpbrk(s, " ,"));
    printf("%zu %zu\n", strspn("aabbcc", "ab"), strcspn("hello world", " "));
    char t[] = "a,b,,c;d";
    for (char *tok = strtok(t, ",;"); tok; tok = strtok(0, ",;")) printf("[%s]", tok);
    putchar('\n');
    char *d = strdup("duplicate"); d[0] = 'D'; printf("%s %s\n", d, strndup("truncate", 5)); free(d);
    char m[16]; memset(m, 'x', 15); m[15] = 0; memcpy(m + 2, "ab", 2); memmove(m + 4, m, 6); printf("%s\n", m);
    printf("%d %d %d\n", memcmp("abc", "abd", 3) < 0, memcmp("abc", "abc", 3), memchr("hello", 'l', 5) != 0);
    for (const char *c = "aZ9 \t!x"; *c; c++) printf("%d%d%d%d%d%c ", !!isalpha(*c), !!isdigit(*c), !!isspace(*c), !!isupper(*c), !!ispunct(*c), toupper(*c));
    putchar('\n');
    char *end;
    printf("%ld %ld %ld %lu\n", strtol("  -0x1fZ", &end, 16), strtol("0777", 0, 0), strtol("101", 0, 2), strtoul("4294967295", 0, 10));
    printf("rest=[%s] %lld %llu\n", end, strtoll("-9223372036854775808", 0, 10), strtoull("18446744073709551615", 0, 10));
    errno = 0; long big = strtol("999999999999999999999", 0, 10); printf("%d %d\n", big > 0, errno == ERANGE);
    const char *ds[] = {"3.25", "-1e-5", "  12abc", "0x1.8p1", "inf", "-nan", ".5", "1e400", "abc", "6.02214076e23"};
    for (int i = 0; i < 10; i++) { double v = strtod(ds[i], &end); printf("%g:[%s] ", v, end); }
    putchar('\n');
    printf("%d %ld %lld %g\n", atoi("42abc"), atol("-17"), atoll("123456789012"), atof("2.5e2"));
    int arr[] = {9, 3, 7, 1, 8, 2, 6, 4, 5, 0};
    qsort(arr, 10, sizeof(int), cmp_int);
    for (int i = 0; i < 10; i++) printf("%d ", arr[i]);
    int key = 7; int *found = bsearch(&key, arr, 10, sizeof(int), cmp_int);
    printf("found=%d\n", found ? (int)(found - arr) : -1);
    struct rec rs[12];
    for (int i = 0; i < 12; i++) { rs[i].key = (i * 7) % 4; rs[i].seq = i; }
    qsort(rs, 12, sizeof rs[0], cmp_rec);
    for (int i = 0; i < 12; i++) printf("%d:%d ", rs[i].key, rs[i].seq);
    putchar('\n');
    char *words[] = {"pear", "apple", "fig", "banana", "cherry"};
    qsort(words, 5, sizeof(char *), cmp_str);
    for (int i = 0; i < 5; i++) printf("%s ", words[i]);
    putchar('\n');
    srand(12345);
    for (int i = 0; i < 6; i++) printf("%d ", rand());
    srand(1);
    printf("%d\n", rand() % 1000);
    div_t q = div(-17, 5); printf("%d %d %d %ld\n", q.quot, q.rem, abs(-9), labs(-100000L));
    return 0;
}
