# Builds app.luau with Cobalt: cmake -DCMAKE_C_COMPILER=cobalt-cc
cmake_minimum_required(VERSION 3.16)
project(multi C)
add_library(shapes STATIC lib/geometry/shapes.c lib/text/words.c)
target_include_directories(shapes PUBLIC lib/geometry lib/text include)
add_executable(app app/main.c)
target_link_libraries(app PRIVATE shapes m)
set_target_properties(app PROPERTIES SUFFIX ".luau")
