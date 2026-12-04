#pragma once
typedef struct { double x, y; } point;
double polygon_area(const point *pts, int n);
double perimeter(const point *pts, int n);
