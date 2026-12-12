// Cobalt's C++ ABI runtime: RTTI, dynamic_cast and exceptions (Itanium C++ ABI layouts).
// Exceptions are Luau errors: __cxa_throw raises one carrying the exception object, and
// protected calls in the generated code catch it and enter the landing pad.
#include <stddef.h>
#include <stdint.h>
#include <stdlib.h>
#include <string.h>
#include <stdio.h>
#include <cobalt.h>

extern "C" void __cobalt_raise(void *exn) LUAU_IMPORT("rt_throw");
extern "C" void __cobalt_write(int fd, const char *p, int n) LUAU_IMPORT("rt_write");

namespace std {
class type_info {
public:
    virtual ~type_info();
    const char *name() const noexcept { return __type_name; }
    bool operator==(const type_info &o) const noexcept { return __type_name == o.__type_name || strcmp(__type_name, o.__type_name) == 0; }
    bool operator!=(const type_info &o) const noexcept { return !(*this == o); }
    bool before(const type_info &o) const noexcept { return strcmp(__type_name, o.__type_name) < 0; }
protected:
    const char *__type_name;
};
type_info::~type_info() {}

class exception {
public:
    exception() noexcept {}
    virtual ~exception() noexcept;
    virtual const char *what() const noexcept;
};
exception::~exception() noexcept {}
const char *exception::what() const noexcept { return "std::exception"; }
class bad_alloc : public exception { public: bad_alloc() noexcept; ~bad_alloc() noexcept override; const char *what() const noexcept override; };
bad_alloc::bad_alloc() noexcept {}
bad_alloc::~bad_alloc() noexcept {}
const char *bad_alloc::what() const noexcept { return "std::bad_alloc"; }
class bad_array_new_length : public bad_alloc { public: bad_array_new_length() noexcept; ~bad_array_new_length() noexcept override; const char *what() const noexcept override; };
bad_array_new_length::bad_array_new_length() noexcept {}
bad_array_new_length::~bad_array_new_length() noexcept {}
const char *bad_array_new_length::what() const noexcept { return "bad_array_new_length"; }
[[noreturn]] void __throw_bad_alloc() { throw bad_alloc(); }
class bad_cast : public exception { public: bad_cast() noexcept; ~bad_cast() noexcept override; const char *what() const noexcept override; };
bad_cast::bad_cast() noexcept {}
bad_cast::~bad_cast() noexcept {}
const char *bad_cast::what() const noexcept { return "std::bad_cast"; }
class bad_typeid : public exception { public: bad_typeid() noexcept; ~bad_typeid() noexcept override; const char *what() const noexcept override; };
bad_typeid::bad_typeid() noexcept {}
bad_typeid::~bad_typeid() noexcept {}
const char *bad_typeid::what() const noexcept { return "std::bad_typeid"; }

struct nothrow_t { explicit nothrow_t() = default; };
extern const nothrow_t nothrow;
const nothrow_t nothrow{};

typedef void (*terminate_handler)();
static terminate_handler term_handler;
terminate_handler set_terminate(terminate_handler h) noexcept { terminate_handler o = term_handler; term_handler = h; return o; }
terminate_handler get_terminate() noexcept { return term_handler; }
[[noreturn]] void terminate() noexcept {
    if (term_handler) term_handler();
    __cobalt_write(2, "terminate called\n", 17);
    abort();
}
int uncaught_exceptions() noexcept;
bool uncaught_exception() noexcept { return uncaught_exceptions() > 0; }
} // namespace std

namespace __cxxabiv1 {
using std::type_info;
enum Kind { K_OTHER, K_FUNDAMENTAL, K_CLASS, K_SI, K_VMI, K_POINTER, K_MEMBER_POINTER };

class __shim_type_info : public type_info {
public:
    ~__shim_type_info() override;
    virtual int kind() const { return K_OTHER; }
};
__shim_type_info::~__shim_type_info() {}

class __fundamental_type_info : public __shim_type_info { public: ~__fundamental_type_info() override; int kind() const override { return K_FUNDAMENTAL; } };
__fundamental_type_info::~__fundamental_type_info() {} // key function: clang emits the fundamental typeinfos here
class __array_type_info : public __shim_type_info { public: ~__array_type_info() override; };
__array_type_info::~__array_type_info() {}
class __function_type_info : public __shim_type_info { public: ~__function_type_info() override; };
__function_type_info::~__function_type_info() {}
class __enum_type_info : public __shim_type_info { public: ~__enum_type_info() override; };
__enum_type_info::~__enum_type_info() {}

class __class_type_info : public __shim_type_info { public: ~__class_type_info() override; int kind() const override { return K_CLASS; } };
__class_type_info::~__class_type_info() {}
class __si_class_type_info : public __class_type_info {
public:
    const __class_type_info *__base_type;
    ~__si_class_type_info() override;
    int kind() const override { return K_SI; }
};
__si_class_type_info::~__si_class_type_info() {}
struct __base_class_type_info {
    const __class_type_info *__base_type;
    long __offset_flags;
    enum { __virtual_mask = 1, __public_mask = 2, __offset_shift = 8 };
};
class __vmi_class_type_info : public __class_type_info {
public:
    unsigned int __flags;
    unsigned int __base_count;
    __base_class_type_info __base_info[1];
    ~__vmi_class_type_info() override;
    int kind() const override { return K_VMI; }
};
__vmi_class_type_info::~__vmi_class_type_info() {}
class __pbase_type_info : public __shim_type_info {
public:
    unsigned int __flags;
    const type_info *__pointee;
    ~__pbase_type_info() override;
    enum { __const_mask = 1, __volatile_mask = 2, __restrict_mask = 4, __incomplete_mask = 8, __incomplete_class_mask = 16, __noexcept_mask = 64 };
};
__pbase_type_info::~__pbase_type_info() {}
class __pointer_type_info : public __pbase_type_info { public: ~__pointer_type_info() override; int kind() const override { return K_POINTER; } };
__pointer_type_info::~__pointer_type_info() {}
class __pointer_to_member_type_info : public __pbase_type_info {
public:
    const __class_type_info *__context;
    ~__pointer_to_member_type_info() override;
    int kind() const override { return K_MEMBER_POINTER; }
};
__pointer_to_member_type_info::~__pointer_to_member_type_info() {}

static int kind_of(const type_info *t) { return static_cast<const __shim_type_info *>(t)->kind(); }
static bool same(const type_info *a, const type_info *b) { return a == b || *a == *b; }

// Search `target` among the public bases of the class `t` at object `obj`; adjusts obj.
static bool find_base(const type_info *t, const type_info *target, void *&obj, bool public_only) {
    if (same(t, target)) return true;
    int k = kind_of(t);
    if (k == K_SI) {
        return find_base(static_cast<const __si_class_type_info *>(t)->__base_type, target, obj, public_only);
    }
    if (k == K_VMI) {
        auto *v = static_cast<const __vmi_class_type_info *>(t);
        for (unsigned i = 0; i < v->__base_count; i++) {
            const __base_class_type_info &b = v->__base_info[i];
            if (public_only && !(b.__offset_flags & __base_class_type_info::__public_mask)) continue;
            long off = b.__offset_flags >> __base_class_type_info::__offset_shift;
            char *base = static_cast<char *>(obj);
            if (obj && (b.__offset_flags & __base_class_type_info::__virtual_mask)) {
                char *vtable = *reinterpret_cast<char **>(obj);
                off = *reinterpret_cast<const ptrdiff_t *>(vtable + off);
            }
            void *sub = obj ? base + off : nullptr;
            if (find_base(b.__base_type, target, sub, public_only)) { obj = sub; return true; }
        }
    }
    return false;
}

// Can a handler for `catch_t` catch an exception of type `thrown_t` at `adj`? Adjusts adj.
static bool can_catch(const type_info *catch_t, const type_info *thrown_t, void *&adj) {
    if (!catch_t) return true;
    if (same(catch_t, thrown_t)) {
        if (kind_of(thrown_t) == K_POINTER) adj = *static_cast<void **>(adj);
        return true;
    }
    int ck = kind_of(catch_t), tk = kind_of(thrown_t);
    if ((ck == K_CLASS || ck == K_SI || ck == K_VMI) && (tk == K_SI || tk == K_VMI || tk == K_CLASS)) {
        return find_base(thrown_t, catch_t, adj, true);
    }
    if (ck == K_POINTER && tk == K_POINTER) {
        auto *cp = static_cast<const __pbase_type_info *>(catch_t);
        auto *tp = static_cast<const __pbase_type_info *>(thrown_t);
        // qualification conversions only add const/volatile
        if (tp->__flags & ~cp->__flags & (__pbase_type_info::__const_mask | __pbase_type_info::__volatile_mask)) return false;
        void *obj = *static_cast<void **>(adj);
        if (same(cp->__pointee, tp->__pointee)) { adj = obj; return true; }
        if (kind_of(cp->__pointee) == K_FUNDAMENTAL && !strcmp(cp->__pointee->name(), "v")) { adj = obj; return true; }
        int pk = kind_of(tp->__pointee);
        if (pk == K_CLASS || pk == K_SI || pk == K_VMI) {
            if (find_base(tp->__pointee, cp->__pointee, obj, true)) { adj = obj; return true; }
        }
    }
    return false;
}
} // namespace __cxxabiv1

using namespace __cxxabiv1;

// ---------------------------------------------------------------- dynamic_cast
extern "C" void *__dynamic_cast(const void *sub, const __class_type_info *src, const __class_type_info *dst, ptrdiff_t src2dst) {
    (void)src; (void)src2dst;
    if (!sub) return nullptr;
    void *const *vtable = *static_cast<void *const *const *>(sub);
    ptrdiff_t to_top = reinterpret_cast<const ptrdiff_t *>(vtable)[-2];
    const type_info *dyn = static_cast<const type_info *const *>(static_cast<const void *>(vtable))[-1];
    void *whole = const_cast<char *>(static_cast<const char *>(sub)) + to_top;
    void *obj = whole;
    if (find_base(dyn, dst, obj, true)) return obj;
    return nullptr;
}

// ---------------------------------------------------------------- exceptions
struct __cobalt_exception {
    const type_info *type;
    void (*dtor)(void *);
    int handlers;
    int rethrown;
    void *adjusted;
    __cobalt_exception *next_caught;
    int refs; /* exception_ptr references */
    char pad[4];
};
static_assert(sizeof(__cobalt_exception) % 16 == 0, "exception header alignment");
static __cobalt_exception *header(void *obj) { return static_cast<__cobalt_exception *>(obj) - 1; }
static __cobalt_exception *caught;
static int uncaught;

int std::uncaught_exceptions() noexcept { return uncaught; }

extern "C" {
void *__cxa_allocate_exception(size_t size) noexcept {
    void *p = aligned_alloc(16, sizeof(__cobalt_exception) + size);
    if (!p) std::terminate();
    memset(p, 0, sizeof(__cobalt_exception));
    return static_cast<__cobalt_exception *>(p) + 1;
}
void __cxa_free_exception(void *obj) noexcept { free(header(obj)); }
[[noreturn]] void __cxa_throw(void *obj, std::type_info *type, void (*dtor)(void *)) {
    __cobalt_exception *h = header(obj);
    h->type = type;
    h->dtor = dtor;
    h->adjusted = obj;
    uncaught++;
    __cobalt_raise(obj);
    __builtin_unreachable();
}
// called by landing pads: does a handler for `catch_t` take this exception?
int __cobalt_eh_can_catch(const std::type_info *catch_t, void *obj) {
    __cobalt_exception *h = header(obj);
    void *adj = obj;
    if (!can_catch(catch_t, h->type, adj)) return 0;
    h->adjusted = adj;
    return 1;
}
void *__cxa_get_exception_ptr(void *obj) noexcept { return header(obj)->adjusted; }
void *__cxa_begin_catch(void *obj) noexcept {
    __cobalt_exception *h = header(obj);
    if (h->handlers++ == 0 || h->rethrown) {
        h->rethrown = 0;
        uncaught--;
        if (caught != h) { h->next_caught = caught; caught = h; }
    }
    return h->adjusted;
}
static void destroy(__cobalt_exception *h) {
    void *obj = h + 1;
    if (h->dtor) h->dtor(obj);
    free(h);
}
void __cxa_end_catch() {
    __cobalt_exception *h = caught;
    if (!h) return;
    if (--h->handlers <= 0) {
        caught = h->next_caught;
        if (!h->rethrown && h->refs == 0) destroy(h);
    }
}
// std::exception_ptr support
void __cxa_increment_exception_refcount(void *obj) noexcept {
    if (obj) header(obj)->refs++;
}
void __cxa_decrement_exception_refcount(void *obj) noexcept {
    if (!obj) return;
    __cobalt_exception *h = header(obj);
    if (--h->refs == 0 && h->handlers <= 0 && caught != h) destroy(h);
}
void *__cxa_current_primary_exception() noexcept {
    if (!caught) return nullptr;
    void *obj = caught + 1;
    __cxa_increment_exception_refcount(obj);
    return obj;
}
[[noreturn]] void __cxa_rethrow_primary_exception(void *obj) {
    __cobalt_exception *h = header(obj);
    h->refs++;
    uncaught++;
    __cobalt_raise(obj);
    __builtin_unreachable();
}
void *__cxa_init_primary_exception(void *obj, std::type_info *type, void (*dtor)(void *)) noexcept {
    __cobalt_exception *h = header(obj);
    h->type = type;
    h->dtor = dtor;
    h->adjusted = obj;
    return obj;
}
[[noreturn]] void __cxa_rethrow() {
    __cobalt_exception *h = caught;
    if (!h) std::terminate();
    h->rethrown = 1;
    h->handlers = 0;
    caught = h->next_caught;
    uncaught++;
    __cobalt_raise(h + 1);
    __builtin_unreachable();
}
std::type_info *__cxa_current_exception_type() { return caught ? const_cast<std::type_info *>(caught->type) : nullptr; }
int __cxa_uncaught_exceptions() noexcept { return uncaught; }
[[noreturn]] void __cxa_call_terminate(void *) noexcept { std::terminate(); }
[[noreturn]] void __cxa_bad_cast() { throw std::bad_cast(); }
[[noreturn]] void __cxa_bad_typeid() { throw std::bad_typeid(); }
[[noreturn]] void __cxa_throw_bad_array_new_length() { throw std::bad_array_new_length(); }
// (here, not in the C library: POSIX mode's is musl, which has none)
[[noreturn]] void __cxa_pure_virtual() {
    __cobalt_write(2, "pure virtual method called\n", 27);
    abort();
}
[[noreturn]] void __cxa_deleted_virtual() {
    __cobalt_write(2, "deleted virtual method called\n", 30);
    abort();
}
int __cxa_guard_acquire(uint64_t *g) { return !*reinterpret_cast<char *>(g); }
void __cxa_guard_release(uint64_t *g) { *reinterpret_cast<char *>(g) = 1; }
void __cxa_guard_abort(uint64_t *g) { (void)g; }
// the personality routine is never called: landing pads are entered by the generated code
int __gxx_personality_v0(...) { return 0; }
}
