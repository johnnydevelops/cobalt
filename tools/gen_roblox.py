"""Generate C++ bindings for the Roblox API (sysroot/include/roblox/api.hpp) from the API dump.

usage: python3 tools/gen_roblox.py API-Dump.json
The dump is published at
https://raw.githubusercontent.com/MaximumADHD/Roblox-Client-Tracker/roblox/API-Dump.json
"""
import json, os, re, sys

dump = json.load(open(sys.argv[1]))
here = os.path.dirname(os.path.abspath(__file__))
out_path = os.path.join(here, "..", "sysroot", "include", "roblox", "api.hpp")

classes = {c["Name"]: c for c in dump["Classes"]}
enums = {e["Name"]: e for e in dump["Enums"]}

CPP_KEYWORDS = set("""alignas alignof and and_eq asm auto bitand bitor bool break case catch char char8_t char16_t char32_t
class compl concept const consteval constexpr constinit const_cast continue co_await co_return co_yield decltype default
delete do double dynamic_cast else enum explicit export extern false float for friend goto if inline int long mutable
namespace new noexcept not not_eq nullptr operator or or_eq private protected public register reinterpret_cast requires
return short signed sizeof static static_assert static_cast struct switch template this thread_local throw true try
typedef typeid typename union unsigned using virtual void volatile wchar_t while xor xor_eq NULL EOF""".split())
# names used by the core classes
RESERVED = {"Get", "Set", "New", "Cast", "As", "AsNumber", "AsBool", "AsString", "ToString", "TypeOf", "IsNil", "Length",
            "SetIndex", "Call", "Invoke", "Table", "Global", "Pack", "ToValue", "adopt", "release", "handle", "IsA"}

def ident(name, cls=None):
    s = re.sub(r"[^A-Za-z0-9_]", "_", name)
    if s[0].isdigit():
        s = "_" + s
    if s in CPP_KEYWORDS or s == cls:
        s += "_"
    return s

def cstr(s):
    return '"' + s.replace("\\", "\\\\").replace('"', '\\"') + '"'

# ---- types ---------------------------------------------------------------------------------
# A spec maps a Roblox type to C++:
#   cpp: C++ type; arg(x): list of glue arguments; gparams: glue parameter types;
#   lin(names): Luau expression from glue params; ret: how a returned value comes back
class T:
    def __init__(self, **k):
        self.__dict__.update(k)

def num(cpp, glue):
    return T(cpp=cpp, pin=cpp, gparams=[glue], arg=lambda x: [x], lin=lambda n: n[0],
             gret=glue, lout="v", conv=lambda r: r, out=None)

VALUE = T(cpp="::rbx::Value", pin="const ::rbx::Value &", gparams=["int"], arg=lambda x: [x + ".handle()"],
          lin=lambda n: f"rt_hget({n[0]})", gret="int", lout="rt_href(v)", conv=lambda r: f"::rbx::Value::adopt({r})", out=None)

VALUE_TYPES = {
    "Vector3": (["X", "Y", "Z"], "Vector3.new({0}, {1}, {2})", "v.X, v.Y, v.Z", "{0}, {1}, {2}"),
    "Vector2": (["X", "Y"], "Vector2.new({0}, {1})", "v.X, v.Y", "{0}, {1}"),
    "Color3": (["R", "G", "B"], "Color3.new({0}, {1}, {2})", "v.R, v.G, v.B", "{0}, {1}, {2}"),
    "UDim": (["Scale", "Offset"], "UDim.new({0}, {1})", "v.Scale, v.Offset", "{0}, (int){1}"),
    "UDim2": (["X.Scale", "X.Offset", "Y.Scale", "Y.Offset"], "UDim2.new({0}, {1}, {2}, {3})",
              "v.X.Scale, v.X.Offset, v.Y.Scale, v.Y.Offset", "{0}, (int){1}, {2}, (int){3}"),
    "CFrame": (["x", "y", "z", "R00", "R01", "R02", "R10", "R11", "R12", "R20", "R21", "R22"],
               "CFrame.new(" + ", ".join("{%d}" % i for i in range(12)) + ")", "v:GetComponents()",
               ", ".join("{%d}" % i for i in range(12))),
    "Rect": (["Min.X", "Min.Y", "Max.X", "Max.Y"], "Rect.new({0}, {1}, {2}, {3})", "v.Min.X, v.Min.Y, v.Max.X, v.Max.Y",
             "{0}, {1}, {2}, {3}"),
    "NumberRange": (["Min", "Max"], "NumberRange.new({0}, {1})", "v.Min, v.Max", "{0}, {1}"),
}

def value_type(name):
    fields, lin, lout, ctor = VALUE_TYPES[name]
    n = len(fields)
    return T(cpp=f"::rbx::{name}", pin=f"const ::rbx::{name} &", gparams=["double"] * n,
             arg=lambda x: [f"{x}.{f}" for f in fields], lin=lambda ns: lin.format(*ns),
             gret=None, lout=lout, conv=None, out=(n, f"::rbx::{name}(" + ctor.format(*[f"o[{i}]" for i in range(n)]) + ")"))

def spec(t):
    cat, name = t["Category"], t["Name"]
    if cat == "Primitive":
        if name == "bool": return num("bool", "bool")
        if name in ("float", "double"): return num("double", "double")
        if name == "int": return num("int", "int")
        if name == "int64": return num("long long", "long long")
        if name == "string": return STRING
        if name == "null": return None
        return VALUE
    if cat == "DataType":
        if name in ("ContentId", "ProtectedString", "Content"):
            return STRING
        if name in VALUE_TYPES:
            return value_type(name)
        if name == "BrickColor":
            return T(cpp="::rbx::BrickColor", pin="::rbx::BrickColor", gparams=["int"], arg=lambda x: [x + ".Number"],
                     lin=lambda n: f"BrickColor.new({n[0]})", gret="int", lout="v.Number",
                     conv=lambda r: f"::rbx::BrickColor({r})", out=None)
        if name == "Instances":
            return INSTANCES
        return VALUE
    if cat == "Enum":
        if name not in enums:
            return VALUE
        e = f"::rbx::Enum::{ident(name)}"
        return T(cpp=e, pin=e, gparams=["int"], arg=lambda x: [f"(int){x}"], lin=lambda n: f"rt_enum(Enum.{name}, {n[0]})",
                 gret="int", lout="v.Value", conv=lambda r: f"{e}({r})", out=None)
    if cat == "Class":
        if name not in classes:
            return VALUE
        c = f"::rbx::{ident(name)}"
        return T(cpp=c, pin=f"const {c} &", gparams=["int"], arg=lambda x: [x + ".handle()"],
                 lin=lambda n: f"rt_hget({n[0]})", gret="int", lout="rt_href(v)",
                 conv=lambda r: f"{c}(::rbx::Value::adopt({r}))", out=None)
    if cat == "Group" and name == "Objects":
        return INSTANCES
    return VALUE

STRING = T(cpp="std::string", pin="std::string_view", gparams=["const char *", "int"],
           arg=lambda x: [f"{x}.data()", f"(int){x}.size()"], lin=lambda n: f"rt_str({n[0]}, {n[1]})",
           gret="char *", lout="rt_cstr(v)", conv=lambda r: f"::rbx::detail::take({r})", out=None)
INSTANCES = T(cpp="std::vector<::rbx::Instance>", pin=None, gparams=None, arg=None, lin=None, gret="int",
              lout="rt_href(v)", conv=lambda r: f"::rbx::detail::instances({r})", out=None)

def default_cpp(p, s):
    d = p.get("Default")
    if d is None:
        return None
    if s.cpp == "bool" and d in ("true", "false"):
        return d
    if s.cpp in ("int", "double", "long long") and re.fullmatch(r"-?[0-9.]+(e-?[0-9]+)?", d or ""):
        return d
    if s.cpp == "std::string" and not d.startswith("Enum"):
        return cstr(d.strip('"'))
    # (class types are still incomplete where the defaults are declared)
    if d == "nil" and s.cpp == "::rbx::Value":
        return "{}"
    return None

def allowed(m, write=False):
    tags = set(m.get("Tags") or [])
    if tags & {"Deprecated", "NotScriptable"}:
        return False
    sec = m.get("Security")
    if isinstance(sec, dict):
        sec = sec["Write" if write else "Read"]
    return sec == "None"

# ---- output -------------------------------------------------------------------------------
glue = []          # glue declarations
counter = [0]

def new_glue(ret, params, code):
    name = f"g{counter[0]}"
    counter[0] += 1
    glue.append(f"{ret} {name}({', '.join(params)}) LUAU_IMPORT({cstr(code)});")
    return "::rbx::detail::api::" + name

defs = []         # out-of-line member definitions (all classes are complete by then)
stats = {"classes": 0, "props": 0, "setters": 0, "methods": 0, "events": 0, "skipped": 0}

def gen_class(c):
    cname = ident(c["Name"])
    lines = []
    used = set()

    def member(decl_ret, name, params_decl, params_def, body, doc):
        lines.append(f"    /// {doc}")
        lines.append(f"    {decl_ret} {name}({params_decl}) const;")
        defs.append(f"inline {decl_ret} {cname}::{name}({params_def}) const {{ " + " ".join(body) + " }")

    def getter(s, mname, call_code_v, gparams, gargs):
        """Body lines returning value `v` (Luau) as C++ type s.cpp."""
        if s.out:
            n, ctor = s.out
            g = new_glue("void", gparams + ["double *"], call_code_v.replace("@RET@", f"rt_outf(out, {s.lout})").replace("@OUT@", ", out"))
            return [f"double o[{n}] = {{0}};", f"{g}({', '.join(gargs + ['o'])});", f"return {ctor};"]
        g = new_glue(s.gret, gparams, call_code_v.replace("@RET@", f"return {s.lout}").replace("@OUT@", ""))
        return [f"return {s.conv(g + '(' + ', '.join(gargs) + ')')};"]

    for m in c["Members"]:
        mt, raw = m["MemberType"], m["Name"]
        name = ident(raw, cname)
        if name in RESERVED or name in used:
            stats["skipped"] += 1
            continue
        if mt == "Property":
            if not allowed(m):
                continue
            s = spec(m["ValueType"])
            if s is None:
                continue
            body = getter(s, raw, f"function(h@OUT@) local v = rt_hget(h).{raw} @RET@ end", ["int"], ["h_"])
            member(s.cpp, name, "", "", body, f"`{c['Name']}.{raw}`")
            stats["props"] += 1
            tags = set(m.get("Tags") or [])
            if "ReadOnly" not in tags and allowed(m, write=True) and s.pin:
                pn = [f"p{i}" for i in range(len(s.gparams))]
                g = new_glue("void", ["int"] + s.gparams, f"function(h, {', '.join(pn)}) rt_hget(h).{raw} = {s.lin(pn)} end")
                member("void", name, f"{s.pin} x", f"{s.pin} x", [f"{g}({', '.join(['h_'] + s.arg('x'))});"], f"set `{c['Name']}.{raw}`")
                stats["setters"] += 1
            used.add(name)
        elif mt == "Function":
            if not allowed(m):
                continue
            ret = m["ReturnType"]
            multi = isinstance(ret, list) or (ret.get("Category") == "Group" and ret.get("Name") == "Tuple")
            rs = VALUE if multi else spec(ret)
            params, gparams, gargs, lparams, largs, defaults = [], ["int"], ["h_"], ["h"], [], []
            ok = True
            k = 0
            pnames = set()
            for p in m["Parameters"]:
                ps = spec(p["Type"])
                if ps is None or ps.pin is None:
                    ok = False
                    break
                pn = ident(p["Name"])
                while pn in pnames or pn in ("h", "h_", "o"):
                    pn += "_"
                pnames.add(pn)
                params.append((ps, pn, default_cpp(p, ps)))
                gparams += ps.gparams
                gargs += ps.arg(pn)
                names = [f"p{k + i}" for i in range(len(ps.gparams))]
                lparams += names
                largs.append(ps.lin(names))
                k += len(ps.gparams)
            if not ok:
                stats["skipped"] += 1
                continue
            # defaults only for a trailing run of parameters
            cut = len(params)
            while cut > 0 and params[cut - 1][2] is not None:
                cut -= 1
            plist, pdef = [], []
            for i, (ps, pn, d) in enumerate(params):
                plist.append(f"{ps.pin} {pn}" + (f" = {d}" if i >= cut else ""))
                pdef.append(f"{ps.pin} {pn}")
            yields = "Yields" in (m.get("Tags") or [])
            call = (f"rt_yield(o.{raw}, o{''.join(', ' + a for a in largs)})" if yields
                    else f"o:{raw}({', '.join(largs)})")
            lp = ", ".join(lparams)
            if rs is None:
                g = new_glue("void", gparams, f"function({lp}) local o = rt_hget(h) {call} end")
                body = [f"{g}({', '.join(gargs)});"]
                rtype = "void"
            elif multi:
                g = new_glue("int", gparams, f"function({lp}) local o = rt_hget(h) return rt_href(table.pack({call})) end")
                body = [f"return ::rbx::Value::adopt({g}({', '.join(gargs)}));"]
                rtype = "::rbx::Value"
            else:
                code = f"function({lp}@OUT@) local o = rt_hget(h) local v = {call} @RET@ end"
                body = getter(rs, raw, code, gparams, gargs)
                rtype = rs.cpp
            member(rtype, name, ", ".join(plist), ", ".join(pdef), body, f"`{c['Name']}:{raw}()`" + (" (yields)" if yields else ""))
            used.add(name)
            stats["methods"] += 1
        elif mt == "Event":
            if not allowed(m):
                continue
            args = []
            for p in m["Parameters"]:
                t = p["Type"]
                if t.get("Category") == "Group" and t.get("Name") == "Tuple":
                    args.append("::rbx::Value")
                    continue
                ps = spec(t)
                args.append(ps.cpp if ps is not None and ps.cpp != "std::vector<::rbx::Instance>" else "::rbx::Value")
            sig = f"::rbx::Signal<{', '.join(args)}>"
            g = new_glue("int", ["int"], f"function(h) return rt_href(rt_hget(h).{raw}) end")
            member(sig, name, "", "", [f"return {sig}(::rbx::Value::adopt({g}(h_)));"], f"`{c['Name']}.{raw}` event")
            used.add(name)
            stats["events"] += 1
    return lines

# classes in hierarchy order
order, seen = [], set()
def visit(n):
    if n in seen or n not in classes:
        return
    seen.add(n)
    sup = classes[n].get("Superclass")
    if sup in classes:
        visit(sup)
    order.append(n)
for n in sorted(classes):
    visit(n)

class_out = []
for n in order:
    c = classes[n]
    tags = set(c.get("Tags") or [])
    cn = ident(n)
    sup = c.get("Superclass")
    base = f"::rbx::{ident(sup)}" if sup in classes else "::rbx::Value"
    class_out.append(f"/// `{n}`" + (f" (inherits `{sup}`)" if sup in classes else ""))
    class_out.append(f"class {cn} : public {base} {{")
    class_out.append("public:")
    class_out.append(f"    static constexpr const char *kClassName = {cstr(n)};")
    class_out.append(f"    {cn}() = default;")
    class_out.append(f"    explicit {cn}(::rbx::Value v) : {base}(std::move(v)) {{}}")
    if "NotCreatable" not in tags and "Service" not in tags and "Deprecated" not in tags:
        class_out.append(f"    /// `Instance.new(\"{n}\")`")
        class_out.append(f"    static {cn} New() {{ return {cn}(::rbx::Value::adopt(::rbx::detail::h_new({cstr(n)}, {len(n)}))); }}")
    if "Service" in tags:
        class_out.append(f"    /// `game:GetService(\"{n}\")`")
        class_out.append(f"    static {cn} Get() {{ return {cn}(::rbx::Value::adopt(::rbx::detail::h_service({cstr(n)}, {len(n)}))); }}")
    if n == "Instance":
        class_out.append("    /// `instance:IsA(name)`, and a checked cast (empty when the instance isn't a T)")
        class_out.append("    bool IsA(std::string_view name) const { return h_ && ::rbx::detail::h_isa(h_, name.data(), (int)name.size()); }")
        class_out.append("    template <class T> bool IsA() const { return IsA(T::kClassName); }")
        class_out.append("    template <class T> T Cast() const { return IsA<T>() ? T(::rbx::Value(*this)) : T(); }")
    class_out.extend(gen_class(c))
    class_out.append("};")
    class_out.append("")
    stats["classes"] += 1

enum_out = []
for n in sorted(enums):
    e = enums[n]
    items, names = [], set()
    for it in e["Items"]:
        if "Deprecated" in (it.get("Tags") or []):
            continue
        iname = ident(it["Name"])
        if iname in names:
            continue
        names.add(iname)
        items.append(f"{iname} = {it['Value']}")
    enum_out.append(f"enum class {ident(n)} : int {{ {', '.join(items)} }};")

hdr = [
    "// Roblox classes and enums: generated by tools/gen_roblox.py from the API dump. Do not edit.",
    "#ifndef COBALT_ROBLOX_API_HPP",
    "#define COBALT_ROBLOX_API_HPP",
    "#include <roblox/core.hpp>",
    "",
    "namespace rbx {",
    "namespace Enum {",
    *enum_out,
    "} // namespace Enum",
    "",
    *[f"class {ident(n)};" for n in order],
    "",
    "namespace detail {",
    "std::vector<::rbx::Instance> instances(int table);",
    "namespace api {",
    *glue,
    "} // namespace api",
    "} // namespace detail",
    "",
    *class_out,
    *defs,
    "",
    "namespace detail {",
    "inline std::vector<::rbx::Instance> instances(int table) {",
    "    ::rbx::Value t = ::rbx::Value::adopt(table);",
    "    std::vector<::rbx::Instance> out;",
    "    for (int i = 1, n = t.Length(); i <= n; i++) out.push_back(::rbx::Instance(t[i]));",
    "    return out;",
    "}",
    "} // namespace detail",
    "",
    "/// `game` and `workspace`",
    "inline DataModel game() { return DataModel(::rbx::Value::Global(\"game\")); }",
    "inline Workspace workspace() { return Workspace(::rbx::Value::Global(\"workspace\")); }",
    "} // namespace rbx",
    "#endif",
]
open(out_path, "w").write("\n".join(hdr) + "\n")
print(f"{len(enums)} enums, {len(glue)} glue functions; {stats}")
