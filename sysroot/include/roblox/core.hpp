// Roblox API for C++ compiled by Cobalt: handles, value types, signals, tasks.
// The classes and enums are in <roblox/api.hpp>, generated from Roblox's API dump.
#ifndef COBALT_ROBLOX_CORE_HPP
#define COBALT_ROBLOX_CORE_HPP

#include <cobalt.h>
#include <cmath>
#include <cstdlib>
#include <functional>
#include <string>
#include <string_view>
#include <type_traits>
#include <utility>
#include <vector>

namespace rbx {

namespace detail {
// Luau values are held through handles: numbers indexing a table in the runtime (0 is nil)
int h_clone(int h) LUAU_IMPORT("function(h) return rt_href(rt_hget(h)) end");
void h_drop(int h) LUAU_IMPORT("rt_hdrop");
bool h_eq(int a, int b) LUAU_IMPORT("function(a, b) return rt_hget(a) == rt_hget(b) end");
char *h_tostring(int h) LUAU_IMPORT("function(h) return rt_cstr(tostring(rt_hget(h))) end");
char *h_typeof(int h) LUAU_IMPORT("function(h) return rt_cstr(typeof(rt_hget(h))) end");
bool h_isa(int h, const char *p, int n)
    LUAU_IMPORT("function(h, p, n) local v = rt_hget(h) return typeof(v) == 'Instance' and v:IsA(rt_str(p, n)) end");
int h_new(const char *p, int n) LUAU_IMPORT("function(p, n) return rt_href(Instance.new(rt_str(p, n))) end");
int h_service(const char *p, int n) LUAU_IMPORT("function(p, n) return rt_href(game:GetService(rt_str(p, n))) end");
// globals by name, without getfenv (it would turn off Luau's optimizations for the module)
int h_global(const char *p, int n) LUAU_IMPORT(
    "(function() local G = { game = game, workspace = workspace, Enum = Enum, Instance = Instance, Vector3 = Vector3, "
    "Vector2 = Vector2, CFrame = CFrame, Color3 = Color3, UDim = UDim, UDim2 = UDim2, BrickColor = BrickColor, task = task, "
    "math = math, string = string, table = table, os = os, buffer = buffer } "
    "return function(p, n) local k = rt_str(p, n) local v = G[k] if v == nil then v = _G[k] end return rt_href(v) end end)()");
int h_get(int h, const char *p, int n) LUAU_IMPORT("function(h, p, n) return rt_href(rt_hget(h)[rt_str(p, n)]) end");
void h_set(int h, const char *p, int n, int v) LUAU_IMPORT("function(h, p, n, v) rt_hget(h)[rt_str(p, n)] = rt_hget(v) end");
int h_index(int h, int i) LUAU_IMPORT("function(h, i) return rt_href(rt_hget(h)[i]) end");
void h_set_index(int h, int i, int v) LUAU_IMPORT("function(h, i, v) rt_hget(h)[i] = rt_hget(v) end");
int h_len(int h) LUAU_IMPORT("function(h) local v = rt_hget(h) return if type(v) == 'table' and v.n then v.n else #v end");
int h_table() LUAU_IMPORT("function() return rt_href({}) end");
int h_from_num(double x) LUAU_IMPORT("rt_href");
int h_from_bool(bool b) LUAU_IMPORT("rt_href");
int h_from_str(const char *p, int n) LUAU_IMPORT("function(p, n) return rt_href(rt_str(p, n)) end");
double h_num(int h) LUAU_IMPORT("function(h) return tonumber(rt_hget(h)) or 0 end");
bool h_bool(int h) LUAU_IMPORT("function(h) return not not rt_hget(h) end");
char *h_str(int h) LUAU_IMPORT("function(h) local v = rt_hget(h) return rt_cstr(if type(v) == 'string' then v else tostring(v)) end");
void h_numbers(int h, double *out) LUAU_IMPORT("function(h, out) local v = rt_hget(h) local t = typeof(v) "
    "if t == 'Vector3' then rt_outf(out, v.X, v.Y, v.Z) elseif t == 'Vector2' then rt_outf(out, v.X, v.Y) "
    "elseif t == 'Color3' then rt_outf(out, v.R, v.G, v.B) elseif t == 'UDim' then rt_outf(out, v.Scale, v.Offset) "
    "elseif t == 'UDim2' then rt_outf(out, v.X.Scale, v.X.Offset, v.Y.Scale, v.Y.Offset) elseif t == 'CFrame' then rt_outf(out, v:GetComponents()) "
    "elseif t == 'EnumItem' then rt_outf(out, v.Value) elseif t == 'number' then rt_outf(out, v) end end");
int h_call(int f, int args) LUAU_IMPORT("function(f, a) local t = rt_hget(a) return rt_href(table.pack(rt_hget(f)(table.unpack(t, 1, t.n or #t)))) end");
int h_method(int o, const char *p, int n, int args)
    LUAU_IMPORT("function(o, p, n, a) local obj = rt_hget(o) local t = rt_hget(a) return rt_href(table.pack(obj[rt_str(p, n)](obj, table.unpack(t, 1, t.n or #t)))) end");
int sig_connect(int sig, int slot, void *ctx) LUAU_IMPORT(
    "function(sig, slot, ctx) local f = FN[slot] return rt_href(rt_hget(sig):Connect(function(...) "
    "local sp = SP local ok, err = pcall(f, ctx, rt_href(table.pack(...))) SP = sp if not ok then error(err, 0) end end)) end");
int sig_wait(int sig) LUAU_IMPORT("function(sig) local s = rt_hget(sig) return rt_href(table.pack(rt_yield(s.Wait, s))) end");
void conn_disconnect(int c) LUAU_IMPORT("function(c) rt_hget(c):Disconnect() end");
bool conn_connected(int c) LUAU_IMPORT("function(c) return rt_hget(c).Connected end");
double task_wait(double t) LUAU_IMPORT("function(t) return rt_yield(task.wait, t) end");
void task_spawn(int slot, void *ctx) LUAU_IMPORT("function(slot, ctx) local f = FN[slot] task.spawn(function() local sp = SP f(ctx) SP = sp end) end");
void task_delay(double t, int slot, void *ctx) LUAU_IMPORT("function(t, slot, ctx) local f = FN[slot] task.delay(t, function() local sp = SP f(ctx) SP = sp end) end");

inline std::string take(char *p) {
    std::string s(p ? p : "");
    std::free(p);
    return s;
}
// function pointers are numbers (slots in the module's function table)
template <class F> int slot(F *f) { return (int)(std::intptr_t)f; }
} // namespace detail

/// An owned reference to any Luau value (nil when empty).
class Value {
protected:
    int h_ = 0;
public:
    Value() = default;
    /// Take ownership of a handle.
    static Value adopt(int h) { Value v; v.h_ = h; return v; }
    Value(const Value &o) : h_(o.h_ ? detail::h_clone(o.h_) : 0) {}
    Value(Value &&o) noexcept : h_(o.h_) { o.h_ = 0; }
    Value &operator=(Value o) noexcept { std::swap(h_, o.h_); return *this; }
    ~Value() { if (h_) detail::h_drop(h_); }
    Value(double x) : h_(detail::h_from_num(x)) {}
    Value(int x) : h_(detail::h_from_num(x)) {}
    Value(bool b) : h_(detail::h_from_bool(b)) {}
    Value(std::string_view s) : h_(detail::h_from_str(s.data(), (int)s.size())) {}
    Value(const char *s) : Value(std::string_view(s)) {}
    Value(const std::string &s) : Value(std::string_view(s)) {}

    int handle() const { return h_; }
    /// Give up ownership of the handle.
    int release() { int h = h_; h_ = 0; return h; }
    bool IsNil() const { return h_ == 0; }
    explicit operator bool() const { return h_ != 0; }
    bool operator==(const Value &o) const { return h_ == o.h_ || (h_ && o.h_ && detail::h_eq(h_, o.h_)); }
    bool operator!=(const Value &o) const { return !(*this == o); }

    /// `tostring(v)` and `typeof(v)`
    std::string ToString() const { return detail::take(detail::h_tostring(h_)); }
    std::string TypeOf() const { return detail::take(detail::h_typeof(h_)); }
    double AsNumber() const { return detail::h_num(h_); }
    bool AsBool() const { return h_ && detail::h_bool(h_); }
    std::string AsString() const { return detail::take(detail::h_str(h_)); }
    template <class T> T As() const;

    /// `v[key]`, `v[key] = x`, `v[i]`, `#v`
    Value Get(std::string_view key) const { return adopt(detail::h_get(h_, key.data(), (int)key.size())); }
    void Set(std::string_view key, const Value &x) const { detail::h_set(h_, key.data(), (int)key.size(), x.h_); }
    Value operator[](int i) const { return adopt(detail::h_index(h_, i)); }
    void SetIndex(int i, const Value &x) const { detail::h_set_index(h_, i, x.h_); }
    int Length() const { return detail::h_len(h_); }

    /// `v(args...)` and `v:name(args...)`, returning all results as a table
    template <class... A> Value Call(A &&...args) const { return adopt(detail::h_call(h_, Pack(std::forward<A>(args)...).h_)); }
    template <class... A> Value Invoke(std::string_view name, A &&...args) const {
        return adopt(detail::h_method(h_, name.data(), (int)name.size(), Pack(std::forward<A>(args)...).h_));
    }

    static Value Table() { return adopt(detail::h_table()); }
    /// A global variable (`game`, `workspace`, `Enum`, `math`...).
    static Value Global(std::string_view name) { return adopt(detail::h_global(name.data(), (int)name.size())); }
    template <class... A> static Value Pack(A &&...args) {
        Value t = Table();
        int i = 1;
        (t.SetIndex(i++, ToValue(std::forward<A>(args))), ...);
        t.Set("n", Value(i - 1));
        return t;
    }
    template <class T> static Value ToValue(T &&x);
};

// ---------------------------------------------------------------- value types

struct Vector3 {
    double X = 0, Y = 0, Z = 0;
    Vector3() = default;
    Vector3(double x, double y, double z) : X(x), Y(y), Z(z) {}
    Vector3 operator+(const Vector3 &o) const { return {X + o.X, Y + o.Y, Z + o.Z}; }
    Vector3 operator-(const Vector3 &o) const { return {X - o.X, Y - o.Y, Z - o.Z}; }
    Vector3 operator-() const { return {-X, -Y, -Z}; }
    Vector3 operator*(double s) const { return {X * s, Y * s, Z * s}; }
    Vector3 operator*(const Vector3 &o) const { return {X * o.X, Y * o.Y, Z * o.Z}; }
    Vector3 operator/(double s) const { return {X / s, Y / s, Z / s}; }
    bool operator==(const Vector3 &o) const { return X == o.X && Y == o.Y && Z == o.Z; }
    double Dot(const Vector3 &o) const { return X * o.X + Y * o.Y + Z * o.Z; }
    Vector3 Cross(const Vector3 &o) const { return {Y * o.Z - Z * o.Y, Z * o.X - X * o.Z, X * o.Y - Y * o.X}; }
    double Magnitude() const { return std::sqrt(Dot(*this)); }
    Vector3 Unit() const { double m = Magnitude(); return m > 0 ? *this / m : Vector3(); }
    Vector3 Lerp(const Vector3 &o, double t) const { return *this + (o - *this) * t; }
    static Vector3 zero() { return {}; }
    static Vector3 one() { return {1, 1, 1}; }
    static Vector3 xAxis() { return {1, 0, 0}; }
    static Vector3 yAxis() { return {0, 1, 0}; }
    static Vector3 zAxis() { return {0, 0, 1}; }
};
struct Vector2 {
    double X = 0, Y = 0;
    Vector2() = default;
    Vector2(double x, double y) : X(x), Y(y) {}
    Vector2 operator+(const Vector2 &o) const { return {X + o.X, Y + o.Y}; }
    Vector2 operator-(const Vector2 &o) const { return {X - o.X, Y - o.Y}; }
    Vector2 operator*(double s) const { return {X * s, Y * s}; }
    bool operator==(const Vector2 &o) const { return X == o.X && Y == o.Y; }
    double Magnitude() const { return std::sqrt(X * X + Y * Y); }
};
struct Color3 {
    double R = 0, G = 0, B = 0;
    Color3() = default;
    Color3(double r, double g, double b) : R(r), G(g), B(b) {}
    static Color3 fromRGB(int r, int g, int b) { return {r / 255.0, g / 255.0, b / 255.0}; }
    static Color3 fromHSV(double h, double s, double v) {
        double i = std::floor(h * 6), f = h * 6 - i, p = v * (1 - s), q = v * (1 - f * s), t = v * (1 - (1 - f) * s);
        switch ((int)i % 6) {
        case 0: return {v, t, p};
        case 1: return {q, v, p};
        case 2: return {p, v, t};
        case 3: return {p, q, v};
        case 4: return {t, p, v};
        default: return {v, p, q};
        }
    }
    Color3 Lerp(const Color3 &o, double t) const { return {R + (o.R - R) * t, G + (o.G - G) * t, B + (o.B - B) * t}; }
};
struct UDim {
    double Scale = 0;
    int Offset = 0;
    UDim() = default;
    UDim(double s, int o) : Scale(s), Offset(o) {}
};
struct UDim2 {
    UDim X, Y;
    UDim2() = default;
    UDim2(double xs, int xo, double ys, int yo) : X(xs, xo), Y(ys, yo) {}
    UDim2(UDim x, UDim y) : X(x), Y(y) {}
    static UDim2 fromScale(double x, double y) { return {x, 0, y, 0}; }
    static UDim2 fromOffset(int x, int y) { return {0, x, 0, y}; }
};
struct Rect {
    Vector2 Min, Max;
    Rect() = default;
    Rect(double x0, double y0, double x1, double y1) : Min(x0, y0), Max(x1, y1) {}
};
struct NumberRange {
    double Min = 0, Max = 0;
    NumberRange() = default;
    NumberRange(double a, double b) : Min(a), Max(b) {}
};
struct BrickColor {
    int Number = 194;
    BrickColor() = default;
    explicit BrickColor(int n) : Number(n) {}
};
/// A coordinate frame: position plus a 3x3 rotation matrix (row-major, like GetComponents).
struct CFrame {
    double x = 0, y = 0, z = 0, R00 = 1, R01 = 0, R02 = 0, R10 = 0, R11 = 1, R12 = 0, R20 = 0, R21 = 0, R22 = 1;
    CFrame() = default;
    CFrame(double px, double py, double pz) : x(px), y(py), z(pz) {}
    explicit CFrame(const Vector3 &p) : x(p.X), y(p.Y), z(p.Z) {}
    CFrame(double px, double py, double pz, double r00, double r01, double r02, double r10, double r11, double r12,
           double r20, double r21, double r22)
        : x(px), y(py), z(pz), R00(r00), R01(r01), R02(r02), R10(r10), R11(r11), R12(r12), R20(r20), R21(r21), R22(r22) {}
    Vector3 Position() const { return {x, y, z}; }
    Vector3 RightVector() const { return {R00, R10, R20}; }
    Vector3 UpVector() const { return {R01, R11, R21}; }
    Vector3 LookVector() const { return {-R02, -R12, -R22}; }
    CFrame operator*(const CFrame &o) const {
        return {R00 * o.x + R01 * o.y + R02 * o.z + x, R10 * o.x + R11 * o.y + R12 * o.z + y, R20 * o.x + R21 * o.y + R22 * o.z + z,
                R00 * o.R00 + R01 * o.R10 + R02 * o.R20, R00 * o.R01 + R01 * o.R11 + R02 * o.R21, R00 * o.R02 + R01 * o.R12 + R02 * o.R22,
                R10 * o.R00 + R11 * o.R10 + R12 * o.R20, R10 * o.R01 + R11 * o.R11 + R12 * o.R21, R10 * o.R02 + R11 * o.R12 + R12 * o.R22,
                R20 * o.R00 + R21 * o.R10 + R22 * o.R20, R20 * o.R01 + R21 * o.R11 + R22 * o.R21, R20 * o.R02 + R21 * o.R12 + R22 * o.R22};
    }
    Vector3 operator*(const Vector3 &v) const {
        return {R00 * v.X + R01 * v.Y + R02 * v.Z + x, R10 * v.X + R11 * v.Y + R12 * v.Z + y, R20 * v.X + R21 * v.Y + R22 * v.Z + z};
    }
    CFrame operator+(const Vector3 &v) const { CFrame c = *this; c.x += v.X; c.y += v.Y; c.z += v.Z; return c; }
    CFrame Inverse() const {
        CFrame r(0, 0, 0, R00, R10, R20, R01, R11, R21, R02, R12, R22);
        Vector3 p = r * Vector3(-x, -y, -z);
        r.x = p.X; r.y = p.Y; r.z = p.Z;
        return r;
    }
    /// Rotation about X, then Y, then Z (CFrame.Angles).
    static CFrame Angles(double rx, double ry, double rz) {
        double cx = std::cos(rx), sx = std::sin(rx), cy = std::cos(ry), sy = std::sin(ry), cz = std::cos(rz), sz = std::sin(rz);
        CFrame X(0, 0, 0, 1, 0, 0, 0, cx, -sx, 0, sx, cx), Y(0, 0, 0, cy, 0, sy, 0, 1, 0, -sy, 0, cy), Z(0, 0, 0, cz, -sz, 0, sz, cz, 0, 0, 0, 1);
        return X * Y * Z;
    }
    static CFrame lookAt(const Vector3 &at, const Vector3 &target, const Vector3 &up = {0, 1, 0}) {
        Vector3 look = (target - at).Unit(), right = look.Cross(up).Unit(), u = right.Cross(look);
        return {at.X, at.Y, at.Z, right.X, u.X, -look.X, right.Y, u.Y, -look.Y, right.Z, u.Z, -look.Z};
    }
};

// ---------------------------------------------------------------- signals

class Connection : public Value {
public:
    Connection() = default;
    explicit Connection(Value v) : Value(std::move(v)) {}
    void Disconnect() const { if (h_) detail::conn_disconnect(h_); }
    bool Connected() const { return h_ && detail::conn_connected(h_); }
};

namespace detail {
template <class... A> struct Handler {
    std::function<void(A...)> f;
    static void invoke(void *ctx, int packed) {
        Value args = Value::adopt(packed);
        call(static_cast<Handler *>(ctx), args, std::index_sequence_for<A...>{});
    }
    template <std::size_t... I> static void call(Handler *h, const Value &args, std::index_sequence<I...>) {
        h->f(args[(int)I + 1].template As<std::decay_t<A>>()...);
    }
};
} // namespace detail

/// An RBXScriptSignal whose handlers are C++ functions.
template <class... A> class Signal : public Value {
public:
    Signal() = default;
    explicit Signal(Value v) : Value(std::move(v)) {}
    /// Connect a handler (it lives as long as the program).
    Connection Connect(std::function<void(A...)> f) const {
        auto *h = new detail::Handler<A...>{std::move(f)};
        return Connection(Value::adopt(detail::sig_connect(h_, detail::slot(&detail::Handler<A...>::invoke), h)));
    }
    /// `:Wait()` (yields); returns the event's arguments as a table.
    Value Wait() const { return Value::adopt(detail::sig_wait(h_)); }
};

// ---------------------------------------------------------------- tasks

namespace task {
/// `task.wait(t)` (yields); returns the time waited.
inline double wait(double t = 0) { return detail::task_wait(t); }
namespace detail_ {
struct Fn {
    std::function<void()> f;
    static void run(void *ctx) {
        Fn *p = static_cast<Fn *>(ctx);
        p->f();
        delete p;
    }
};
} // namespace detail_
/// `task.spawn(f)`
inline void spawn(std::function<void()> f) { detail::task_spawn(detail::slot(&detail_::Fn::run), new detail_::Fn{std::move(f)}); }
/// `task.delay(t, f)`
inline void delay(double t, std::function<void()> f) { detail::task_delay(t, detail::slot(&detail_::Fn::run), new detail_::Fn{std::move(f)}); }
} // namespace task

/// Read the components of a value type (Vector3, CFrame...) from a Luau value.
namespace detail {
template <class T> T numbers_to(const Value &v) {
    double o[12] = {0};
    h_numbers(v.handle(), o);
    if constexpr (std::is_same_v<T, Vector3>) return {o[0], o[1], o[2]};
    else if constexpr (std::is_same_v<T, Vector2>) return {o[0], o[1]};
    else if constexpr (std::is_same_v<T, Color3>) return {o[0], o[1], o[2]};
    else if constexpr (std::is_same_v<T, UDim>) return {o[0], (int)o[1]};
    else if constexpr (std::is_same_v<T, UDim2>) return {o[0], (int)o[1], o[2], (int)o[3]};
    else if constexpr (std::is_same_v<T, CFrame>) return {o[0], o[1], o[2], o[3], o[4], o[5], o[6], o[7], o[8], o[9], o[10], o[11]};
    else return T((int)o[0]);
}
int vec3_new(double x, double y, double z) LUAU_IMPORT("function(x, y, z) return rt_href(Vector3.new(x, y, z)) end");
int vec2_new(double x, double y) LUAU_IMPORT("function(x, y) return rt_href(Vector2.new(x, y)) end");
int color3_new(double r, double g, double b) LUAU_IMPORT("function(r, g, b) return rt_href(Color3.new(r, g, b)) end");
int udim2_new(double a, double b, double c, double d) LUAU_IMPORT("function(a, b, c, d) return rt_href(UDim2.new(a, b, c, d)) end");
int cframe_new(double a, double b, double c, double d, double e, double f, double g, double h, double i, double j, double k, double l)
    LUAU_IMPORT("function(...) return rt_href(CFrame.new(...)) end");
} // namespace detail

template <class T> T Value::As() const {
    if constexpr (std::is_same_v<T, Value>) return *this;
    else if constexpr (std::is_base_of_v<Value, T>) { T t; static_cast<Value &>(t) = *this; return t; }
    else if constexpr (std::is_same_v<T, bool>) return AsBool();
    else if constexpr (std::is_same_v<T, std::string>) return AsString();
    else if constexpr (std::is_enum_v<T>) return T((int)detail::numbers_to<NumberRange>(*this).Min);
    else if constexpr (std::is_arithmetic_v<T>) return (T)AsNumber();
    else return detail::numbers_to<T>(*this);
}

template <class T> Value Value::ToValue(T &&x) {
    using D = std::decay_t<T>;
    if constexpr (std::is_base_of_v<Value, D>) return Value(x);
    else if constexpr (std::is_same_v<D, Vector3>) return adopt(detail::vec3_new(x.X, x.Y, x.Z));
    else if constexpr (std::is_same_v<D, Vector2>) return adopt(detail::vec2_new(x.X, x.Y));
    else if constexpr (std::is_same_v<D, Color3>) return adopt(detail::color3_new(x.R, x.G, x.B));
    else if constexpr (std::is_same_v<D, UDim2>) return adopt(detail::udim2_new(x.X.Scale, x.X.Offset, x.Y.Scale, x.Y.Offset));
    else if constexpr (std::is_same_v<D, CFrame>) return adopt(detail::cframe_new(x.x, x.y, x.z, x.R00, x.R01, x.R02, x.R10, x.R11, x.R12, x.R20, x.R21, x.R22));
    else if constexpr (std::is_enum_v<D>) return Value((int)x);
    else return Value(x);
}

} // namespace rbx

#endif
