/* Shared definitions for Cobalt's C library headers. */
#ifndef _COBALT_DEFS_H
#define _COBALT_DEFS_H
#ifdef __cplusplus
#define _COBALT_BEGIN extern "C" {
#define _COBALT_END }
#define _COBALT_NOEXCEPT noexcept
#else
#define _COBALT_BEGIN
#define _COBALT_END
#define _COBALT_NOEXCEPT
#endif
#define _COBALT_NORETURN __attribute__((noreturn))
#endif
