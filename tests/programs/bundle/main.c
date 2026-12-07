/* A bundle (cobalt ld -r, then objcopy -G) keeps using the library it was bundled with, even
 * where the rest of the program defines the same names. */
#include <stdio.h>
int f(void) { return 2; }
int inner_entry(void);
int main(void) {
    printf("program's f: %d, the bundle's: %d\n", f(), inner_entry());
    return 0;
}
