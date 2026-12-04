/* Cobalt C library internals. */
#ifndef _COBALT_INTERNAL_H
#define _COBALT_INTERNAL_H
#include <cobalt.h>
#include <stddef.h>

/* Runtime (Luau) entry points */
void __cobalt_write(int fd, const char *p, int n) LUAU_IMPORT("rt_write");
void __cobalt_flush(void) LUAU_IMPORT("rt_flush");
/* format one floating-point conversion with Luau's string.format; returns the full length */
int __cobalt_fmt_double(char *buf, int cap, const char *spec, double v) LUAU_IMPORT(
    "function(buf, cap, spec, v) local s = string.format(buffer.readstring(MEM, spec, rt_strlen(spec)), v) "
    "local n = #s if n > cap then n = cap end if n > 0 then buffer.writestring(MEM, buf, s, n) end return #s end");
/* parse a decimal floating-point literal of n bytes */
double __cobalt_parse_double(const char *s, int n) LUAU_IMPORT(
    "function(s, n) return tonumber(buffer.readstring(MEM, s, n)) or 0 end");

struct _cobalt_file {
    int fd;            /* 0 stdin, 1 stdout, 2 stderr, -1 memory stream */
    int eof, err;
    int ungot;         /* pushed-back character or -1 */
    unsigned char *mem; /* memory streams */
    size_t pos, len, cap;
    int growable, owned;
    char **outp; size_t *outsize; /* open_memstream */
    void *vf;          /* in-memory file backing this stream */
};
#endif
