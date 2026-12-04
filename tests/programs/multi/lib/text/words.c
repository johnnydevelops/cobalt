#include <ctype.h>
#include <string.h>
#include "words.h"
int count_words(const char *s) {
    int n = 0, in = 0;
    for (; *s; s++) { if (isspace((unsigned char)*s)) in = 0; else if (!in) { in = 1; n++; } }
    return n;
}
static void rev(char *a, char *b) { while (a < b) { char t = *a; *a++ = *b; *b-- = t; } }
void reverse_words(char *s) {
    size_t n = strlen(s);
    if (!n) return;
    rev(s, s + n - 1);
    for (char *w = s; *w;) {
        while (*w == ' ') w++;
        char *e = w;
        while (*e && *e != ' ') e++;
        if (e > w) rev(w, e - 1);
        w = e;
    }
}
