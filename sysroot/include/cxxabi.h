// C++ ABI runtime interface (implemented by Cobalt's cxxrt).
#ifndef _COBALT_CXXABI_H
#define _COBALT_CXXABI_H
#include <stddef.h>
#ifdef __cplusplus
namespace std { class type_info; }
namespace __cxxabiv1 {
extern "C" {
void *__cxa_allocate_exception(size_t) noexcept;
void __cxa_free_exception(void *) noexcept;
[[noreturn]] void __cxa_throw(void *, std::type_info *, void (*)(void *));
void *__cxa_get_exception_ptr(void *) noexcept;
void *__cxa_begin_catch(void *) noexcept;
void __cxa_end_catch();
[[noreturn]] void __cxa_rethrow();
std::type_info *__cxa_current_exception_type();
int __cxa_uncaught_exceptions() noexcept;
[[noreturn]] void __cxa_bad_cast();
[[noreturn]] void __cxa_bad_typeid();
[[noreturn]] void __cxa_throw_bad_array_new_length();
int __cxa_guard_acquire(unsigned long long *);
void __cxa_guard_release(unsigned long long *);
void __cxa_guard_abort(unsigned long long *);
int __cxa_atexit(void (*)(void *), void *, void *);
void __cxa_pure_virtual();
void __cxa_deleted_virtual();
void *__dynamic_cast(const void *, const void *, const void *, ptrdiff_t);
char *__cxa_demangle(const char *, char *, size_t *, int *);
void __cxa_increment_exception_refcount(void *) noexcept;
void __cxa_decrement_exception_refcount(void *) noexcept;
void *__cxa_current_primary_exception() noexcept;
[[noreturn]] void __cxa_rethrow_primary_exception(void *);
}
}
namespace abi = __cxxabiv1;
#endif
#endif
