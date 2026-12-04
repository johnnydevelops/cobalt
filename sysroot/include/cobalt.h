/* Cobalt: C/C++ to Luau. Exports and Luau interop. */
#ifndef COBALT_H
#define COBALT_H

/* Export a function as a field of the module table returned by the ModuleScript:
 *     COBALT_EXPORT(fib) int fib(int n) { ... }
 * Exported functions take and return numbers, booleans and pointers. Integers are passed
 * as signed numbers; 64-bit integers are converted to and from Luau numbers. */
#define COBALT_EXPORT(name) __attribute__((export_name(#name), used))

/* Declare a function implemented by a Luau expression. Every call to it calls that Luau
 * function directly:
 *     double noise(double x) LUAU_IMPORT("math.noise");
 *     void say(int n) LUAU_IMPORT("function(n) print('n =', n) end");
 * Arguments follow the same conventions as exports. */
#define LUAU_IMPORT(code) __asm__("luau::" code)

#endif
