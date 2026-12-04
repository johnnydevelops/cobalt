#include <stdio.h>
/* Loops whose exit test compares a narrow wrapped value (`c - '0'` in 8 bits overflows
 * before the wrap), with the comparison's value also carried into the next iteration. */
static __attribute__((noinline)) int digits(const char *s) {
    int i = 0, total = 0, last = 7;
    unsigned char d;
    do {
        d = (unsigned char)(s[i] - '0');
        total += last;
        last = d < 10;
        i++;
    } while (d < 10);
    return total * 100 + i;
}
static __attribute__((noinline)) int wrapexit(unsigned char start, unsigned char step, unsigned char lim, int max) {
    unsigned char j = start;
    int steps = 0, below, seen = 0, carried = 3;
    do {
        j += step;
        steps++;
        seen += carried;
        below = j < lim;
        carried = below;
    } while (below && steps < max);
    return seen * 100000 + steps * 1000 + j * 2 + below;
}
static volatile int V[] = {250, 9, 40, 5, 200, 100, 30, 7};
int main(void) {
    const char *in[] = {"12345x", "0", "x", "9876543210", ""};
    for (int i = 0; i < 5; i++) printf("%d ", digits(in[i]));
    printf("\n");
    for (int i = 0; i < 4; i++)
        for (int m = 1; m < 6; m++) printf("%d ", wrapexit((unsigned char)V[i * 2], (unsigned char)V[i * 2 + 1], (unsigned char)V[(i * 2 + 2) % 8], m * 7));
    printf("\n");
    return 0;
}
