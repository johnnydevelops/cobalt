#include <stdio.h>
#include "config.h"
#include "shapes.h"
#include "words.h"
int main(void) {
    point sq[] = {{0, 0}, {SCALE, 0}, {SCALE, SCALE}, {0, SCALE}};
    point tri[] = {{0, 0}, {4, 0}, {0, 3}};
    printf("%s: square area %.2f perimeter %.2f\n", APP_NAME, polygon_area(sq, 4), perimeter(sq, 4));
    printf("triangle area %.2f perimeter %.2f\n", polygon_area(tri, 3), perimeter(tri, 3));
    char text[] = "the quick brown fox jumps";
    printf("%d words\n", count_words(text));
    reverse_words(text);
    printf("%s\n", text);
    return 0;
}
