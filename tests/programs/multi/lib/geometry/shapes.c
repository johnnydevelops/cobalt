#include <math.h>
#include "shapes.h"
double polygon_area(const point *p, int n) {
    double a = 0;
    for (int i = 0; i < n; i++) { const point *q = &p[(i + 1) % n]; a += p[i].x * q->y - q->x * p[i].y; }
    return fabs(a) / 2;
}
double perimeter(const point *p, int n) {
    double s = 0;
    for (int i = 0; i < n; i++) { const point *q = &p[(i + 1) % n]; s += hypot(q->x - p[i].x, q->y - p[i].y); }
    return s;
}
