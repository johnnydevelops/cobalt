//! LLVM intrinsics, and C library functions that the runtime provides when the program
//! doesn't define them (allocation, memory, math, `luau::` imports).

use cobalt_ll::Type;
use crate::Sym;
use luau_lir::ir::{self as l, Bin, IntKind, Mem, Operand, Rv, Stmt, Un};

use crate::layout::Leaf;
use crate::lower::{ArgV, Lower, R};

const N: fn(f64) -> Operand = Operand::Num;

type Out = R<Option<(Vec<Operand>, bool)>>;

fn some(v: Vec<Operand>, signed: bool) -> Out {
    Ok(Some((v, signed)))
}

/// Base name of an intrinsic: `llvm.smax.i32` -> `smax`, `llvm.memcpy.p0.p0.i32` -> `memcpy`.
/// An intrinsic's name without `llvm.` and its type suffixes (`umin` for `llvm.umin.v16i8`).
pub fn base_name(name: &str) -> &str {
    base(name)
}

fn base(name: &str) -> &str {
    let n = name.strip_prefix("llvm.").unwrap_or(name);
    // the type suffixes start at the first component that is a type mangling
    let mut end = n.len();
    for (i, part) in n.split('.').enumerate().skip(1) {
        let is_ty = part.starts_with('i') && part[1..].chars().all(|c| c.is_ascii_digit()) && part.len() > 1
            || part.starts_with('p') && part[1..].chars().all(|c| c.is_ascii_digit()) && part.len() > 1
            || matches!(part, "f16" | "f32" | "f64" | "f80" | "f128" | "bf16")
            || part.starts_with('v') && part[1..].chars().next().is_some_and(|c| c.is_ascii_digit());
        if is_ty {
            let off: usize = n.split('.').take(i).map(|p| p.len() + 1).sum();
            end = off - 1;
            break;
        }
    }
    &n[..end]
}

fn bits_of(lw: &Lower, t: &Type) -> u32 {
    match lw.lay().resolve(t) {
        Type::Int(b) => *b,
        _ => 0,
    }
}

fn is_f32(lw: &Lower, t: &Type) -> bool {
    matches!(lw.lay().resolve(t), Type::Float | Type::Half | Type::BFloat)
}

/// Unsigned u32 form of a (≤32-bit) integer argument, or its low limb.
fn u(lw: &mut Lower, a: &ArgV) -> Operand {
    lw.arg_as(a, false)[0]
}
fn s(lw: &mut Lower, a: &ArgV) -> Operand {
    lw.arg_as(a, true)[0]
}
fn ptr_len(lw: &mut Lower, a: &ArgV) -> Operand {
    let v = lw.arg_as(a, false);
    v[0]
}

pub fn intrinsic(lw: &mut Lower, name: &str, a: &[ArgV], ret: &Type, _want: bool) -> Out {
    let b = base(name);
    let f32r = |lw: &mut Lower, x: Operand| if is_f32(lw, ret) { lw.un(Un::F32Round, x) } else { x };
    let x0 = || a[0].ops[0];
    match b {
        "memcpy" | "memmove" | "memcpy.inline" => {
            let dst = x0();
            let src = a[1].ops[0];
            let len = ptr_len(lw, &a[2]);
            lw.push(Stmt::Copy { dst, src, len });
            Ok(None)
        }
        "memset" | "memset.inline" => {
            let dst = x0();
            let v = u(lw, &a[1]);
            let len = ptr_len(lw, &a[2]);
            lw.push(Stmt::Fill { dst, val: v, len });
            Ok(None)
        }
        "lifetime.start" | "lifetime.end" | "assume" | "experimental.noalias.scope.decl" | "sideeffect" | "donothing"
        | "invariant.end" | "prefetch" | "var.annotation" | "pseudoprobe" | "dbg.value" | "dbg.declare" | "dbg.label"
        | "dbg.assign" | "va_end" | "codeview.annotation" | "allow.runtime.check" | "allow.ubsan.check" | "clear_cache" => {
            if *ret == Type::Void {
                Ok(None)
            } else {
                some(lw.const_ops(ret, &cobalt_ll::Const::Int(1))?, false)
            }
        }
        "invariant.start" => some(vec![N(0.0)], false),
        // no return addresses here (as on targets that cannot unwind): callers use them for
        // diagnostics only, such as the kernel's _RET_IP_
        "returnaddress" => some(vec![N(0.0)], false),
        // With the POSIX kernel, each thread has its own copy of the thread-local image, below
        // its thread pointer: the address is @g + __cobalt_tls_k + __cobalt_tp. Otherwise there
        // is one thread and the image itself is used.
        "threadlocal.address" => {
            let mi = lw.mi;
            let k = lw.cx.resolve_sym(mi, "__cobalt_tls_k");
            let tp = lw.cx.resolve_sym(mi, "__cobalt_tp");
            match (k, tp) {
                (Some((ks @ Sym::Global(..), 0)), Some((ts @ Sym::Global(..), 0))) => {
                    let ka = lw.cx.sym_value(ks);
                    let ta = lw.cx.sym_value(ts);
                    let kv = lw.num(Rv::Load { mem: Mem::U32, addr: N(ka), off: 0 });
                    let tv = lw.num(Rv::Load { mem: Mem::U32, addr: N(ta), off: 0 });
                    let s1 = lw.num(Rv::Bin(Bin::Add, a[0].ops[0].clone(), kv));
                    let s2 = lw.num(Rv::Bin(Bin::Add, s1, tv));
                    // modulo 2^32 (the offset is stored unsigned)
                    let w = lw.num(Rv::Un(Un::Wrap(IntKind { bits: 32, signed: false }), s2));
                    some(vec![w], false)
                }
                _ => some(a[0].ops.clone(), a[0].signed),
            }
        }
        "expect" | "expect.with.probability" | "launder.invariant.group" | "strip.invariant.group"
        | "ptr.annotation" | "annotation" | "ssa.copy" | "arithmetic.fence" | "canonicalize" => {
            some(a[0].ops.clone(), a[0].signed)
        }
        "objectsize" => {
            let min = a.get(1).map(|x| x.ops[0] == Operand::Bool(true)).unwrap_or(false);
            let bits = bits_of(lw, ret);
            let v = if min { 0.0 } else { IntKind { bits: bits.min(32) as u8, signed: false }.max() };
            if bits > 32 { some(vec![N(v), N(if min { 0.0 } else { 4294967295.0 })], false) } else { some(vec![N(v)], false) }
        }
        "is.constant" => some(vec![Operand::Bool(false)], false),
        // the selector of a landing pad is the matched typeinfo's address
        "eh.typeid.for" => some(vec![x0()], false),
        "get.rounding" | "flt.rounds" => some(vec![N(1.0)], false),
        // the shadow stack pointer stands in for the frame: it grows down as calls nest
        "frameaddress" | "sponentry" => {
            let v = lw.var(l::Ty::Num);
            lw.push(Stmt::GetSp(v));
            some(vec![Operand::Var(v)], false)
        }
        "stacksave" => {
            let v = lw.var(l::Ty::Num);
            lw.push(Stmt::GetSp(v));
            some(vec![Operand::Var(v)], false)
        }
        "stackrestore" => {
            lw.push(Stmt::SetSp(x0()));
            Ok(None)
        }
        "trap" | "debugtrap" | "ubsantrap" => {
            lw.trap("trap (__builtin_trap)");
            Ok(None)
        }
        "va_start" => {
            let Some(va) = lw.va_param() else { return Err("va_start in a function without varargs".into()) };
            lw.push(Stmt::Store { mem: Mem::U32, addr: x0(), off: 0, val: Operand::Var(va) });
            Ok(None)
        }
        "va_copy" => {
            let v = lw.num(Rv::Load { mem: Mem::U32, addr: a[1].ops[0], off: 0 });
            lw.push(Stmt::Store { mem: Mem::U32, addr: x0(), off: 0, val: v });
            Ok(None)
        }
        "smax" | "smin" | "umax" | "umin" => {
            let bits = bits_of(lw, &a[0].ty);
            let signed = b.starts_with('s');
            let op = if b.ends_with("max") { Bin::Max } else { Bin::Min };
            if bits <= 32 && bits > 1 {
                let x = lw.arg_as(&a[0], signed)[0];
                let y = lw.arg_as(&a[1], signed)[0];
                some(vec![lw.bin(op, x, y)], signed)
            } else {
                let x = a[0].ops.clone();
                let y = a[1].ops.clone();
                let pred = match (signed, op) {
                    (true, Bin::Max) => cobalt_ll::ICmp::Sgt,
                    (true, _) => cobalt_ll::ICmp::Slt,
                    (false, Bin::Max) => cobalt_ll::ICmp::Ugt,
                    _ => cobalt_ll::ICmp::Ult,
                };
                let c = lw.cmp_values(pred, bits, x.clone(), y.clone());
                let r = x.iter().zip(&y).map(|(p, q)| lw.select(lw.ty_of(*p), c, *p, *q)).collect();
                some(r, false)
            }
        }
        "abs" => {
            let bits = bits_of(lw, &a[0].ty);
            if bits <= 32 {
                let x = s(lw, &a[0]);
                // |INT_MIN| = 2^31: correct as the unsigned form of the wrapped result
                some(vec![lw.un(Un::Abs, x)], false)
            } else {
                let v = lw.sext_limbs(bits, a[0].ops.clone());
                let neg = lw.bin(Bin::Le, N(2147483648.0), *v.last().unwrap());
                let z: Vec<Operand> = vec![N(0.0); v.len()];
                let n = lw.wide(cobalt_ll::BinOp::Sub, bits, z, v.clone())?;
                let r = v.iter().zip(&n).map(|(p, q)| lw.select(l::Ty::Num, neg, *q, *p)).collect();
                some(lw.norm_limbs(bits, r), false)
            }
        }
        "ctpop" => {
            let bits = bits_of(lw, &a[0].ty);
            let v = lw.arg_as(&a[0], false);
            let r = match v.len() {
                1 => lw.un(Un::Popcnt, v[0]),
                2 => lw.call_ext("popcnt64", v, &[l::Ty::Num])[0],
                _ => {
                    let p0 = lw.call_ext("popcnt64", vec![v[0], v[1]], &[l::Ty::Num])[0];
                    let p1 = lw.call_ext("popcnt64", vec![v[2], v[3]], &[l::Ty::Num])[0];
                    lw.bin(Bin::Add, p0, p1)
                }
            };
            let _ = bits;
            some(widen(lw, r, ret), false)
        }
        "ctlz" | "cttz" => {
            let bits = bits_of(lw, &a[0].ty);
            let v = lw.arg_as(&a[0], false);
            let lead = b == "ctlz";
            let r = match v.len() {
                1 => {
                    if lead {
                        let c = lw.un(Un::Clz, v[0]);
                        if bits < 32 { lw.bin(Bin::Sub, c, N((32 - bits) as f64)) } else { c }
                    } else {
                        let c = lw.un(Un::Ctz, v[0]);
                        if bits < 32 { lw.bin(Bin::Min, c, N(bits as f64)) } else { c }
                    }
                }
                _ => {
                    // over limbs: first non-zero limb from the top (clz) or bottom (ctz)
                    let n = v.len();
                    let order: Vec<usize> = if lead { (0..n).rev().collect() } else { (0..n).collect() };
                    let mut acc = N((32 * n) as f64);
                    for (k, &i) in order.iter().enumerate().rev() {
                        let c = lw.un(if lead { Un::Clz } else { Un::Ctz }, v[i]);
                        let c = lw.bin(Bin::Add, c, N((32 * k) as f64));
                        let z = lw.bin(Bin::Eq, v[i], N(0.0));
                        acc = lw.select(l::Ty::Num, z, acc, c);
                    }
                    let total = 32 * n as u32;
                    if lead && bits < total { lw.bin(Bin::Sub, acc, N((total - bits) as f64)) } else if !lead && bits < total { lw.bin(Bin::Min, acc, N(bits as f64)) } else { acc }
                }
            };
            some(widen(lw, r, ret), false)
        }
        "bswap" => {
            let bits = bits_of(lw, &a[0].ty);
            let v = lw.arg_as(&a[0], false);
            match bits {
                16 => {
                    let t = lw.un(Un::BSwap, v[0]);
                    some(vec![lw.bin(Bin::Shr, t, N(16.0))], false)
                }
                32 => some(vec![lw.un(Un::BSwap, v[0])], false),
                64 => {
                    let lo = lw.un(Un::BSwap, v[1]);
                    let hi = lw.un(Un::BSwap, v[0]);
                    some(vec![lo, hi], false)
                }
                128 => {
                    let r = (0..4).rev().map(|i| lw.un(Un::BSwap, v[i])).collect();
                    some(r, false)
                }
                _ => Err(format!("bswap of i{bits}")),
            }
        }
        "bitreverse" => {
            let bits = bits_of(lw, &a[0].ty);
            let v = lw.arg_as(&a[0], false);
            if bits <= 32 {
                let t = lw.call_ext("bitrev32", vec![v[0]], &[l::Ty::Num])[0];
                some(vec![if bits < 32 { lw.bin(Bin::Shr, t, N((32 - bits) as f64)) } else { t }], false)
            } else if bits == 64 {
                let lo = lw.call_ext("bitrev32", vec![v[1]], &[l::Ty::Num])[0];
                let hi = lw.call_ext("bitrev32", vec![v[0]], &[l::Ty::Num])[0];
                some(vec![lo, hi], false)
            } else {
                Err(format!("bitreverse of i{bits}"))
            }
        }
        "fshl" | "fshr" => {
            let bits = bits_of(lw, &a[0].ty);
            let left = b == "fshl";
            if bits == 32 {
                let x = u(lw, &a[0]);
                let y = u(lw, &a[1]);
                let c = u(lw, &a[2]);
                let sh = lw.bin(Bin::BAnd, c, N(31.0));
                if a[0].ops == a[1].ops {
                    return some(vec![lw.bin(if left { Bin::Rol } else { Bin::Ror }, x, sh)], false);
                }
                // the other part shifts by 32 - sh, done as 1 then 31 - sh: a bit32 shift by 32
                // would leave native code (see shift64_var)
                let inv = lw.bin(Bin::Sub, N(31.0), sh);
                let r = if left {
                    let p = lw.bin(Bin::Shl, x, sh);
                    let y1 = lw.bin(Bin::Shr, y, N(1.0));
                    let q = lw.bin(Bin::Shr, y1, inv);
                    lw.bin(Bin::BOr, p, q)
                } else {
                    let p = lw.bin(Bin::Shr, y, sh);
                    let x1 = lw.bin(Bin::Shl, x, N(1.0));
                    let q = lw.bin(Bin::Shl, x1, inv);
                    lw.bin(Bin::BOr, p, q)
                };
                some(vec![r], false)
            } else if bits < 32 && bits * 2 <= 32 {
                let x = u(lw, &a[0]);
                let y = u(lw, &a[1]);
                let c = u(lw, &a[2]);
                let m = (1u64 << bits) as f64;
                let sh = lw.bin(Bin::Mod, c, N(bits as f64));
                let t = lw.bin(Bin::Mul, x, N(m));
                let t = lw.bin(Bin::Add, t, y);
                let p = lw.bin(Bin::Pow, N(2.0), sh);
                let r = if left {
                    let t = lw.bin(Bin::Mul, t, p);
                    let t = lw.bin(Bin::FloorDiv, t, N(m));
                    lw.bin(Bin::Mod, t, N(m))
                } else {
                    let t = lw.bin(Bin::FloorDiv, t, p);
                    lw.bin(Bin::Mod, t, N(m))
                };
                some(vec![r], false)
            } else if bits == 64 {
                let x = a[0].ops.clone();
                let y = a[1].ops.clone();
                let c = lw.bin(Bin::BAnd, a[2].ops[0], N(63.0));
                let inv = lw.bin(Bin::Sub, N(64.0), c);
                let (p, q) = if left {
                    (lw.wide(cobalt_ll::BinOp::Shl, 64, x.clone(), vec![c, N(0.0)])?, lw.wide(cobalt_ll::BinOp::LShr, 64, y, vec![inv, N(0.0)])?)
                } else {
                    (lw.wide(cobalt_ll::BinOp::LShr, 64, y.clone(), vec![c, N(0.0)])?, lw.wide(cobalt_ll::BinOp::Shl, 64, x, vec![inv, N(0.0)])?)
                };
                let z = lw.bin(Bin::Eq, c, N(0.0));
                let keep = if left { a[0].ops.clone() } else { a[1].ops.clone() };
                let r = (0..2)
                    .map(|i| {
                        let o = lw.bin(Bin::BOr, p[i], q[i]);
                        lw.select(l::Ty::Num, z, keep[i], o)
                    })
                    .collect();
                some(r, false)
            } else {
                Err(format!("{b} on i{bits}"))
            }
        }
        "sqrt" => {
            let r = lw.un(Un::Sqrt, x0());
            some(vec![f32r(lw, r)], false)
        }
        "fabs" => some(vec![lw.un(Un::Abs, x0())], false),
        "floor" => some(vec![lw.un(Un::Floor, x0())], false),
        "ceil" => some(vec![lw.un(Un::Ceil, x0())], false),
        "trunc" => some(vec![lw.un(Un::Trunc, x0())], false),
        "round" => some(lw.call_ext("roundaway", vec![x0()], &[l::Ty::Num]), false),
        "rint" | "nearbyint" | "roundeven" => some(lw.call_ext("roundeven", vec![x0()], &[l::Ty::Num]), false),
        "lround" | "llround" | "lrint" | "llrint" => {
            let r = lw.call_ext(if b.contains("rint") { "roundeven" } else { "roundaway" }, vec![x0()], &[l::Ty::Num])[0];
            some(int_from_float(lw, r, ret), true)
        }
        "copysign" => some(lw.call_ext("copysign", vec![x0(), a[1].ops[0]], &[l::Ty::Num]), false),
        "minnum" | "minimumnum" => some(lw.call_ext("fmin", vec![x0(), a[1].ops[0]], &[l::Ty::Num]), false),
        "maxnum" | "maximumnum" => some(lw.call_ext("fmax", vec![x0(), a[1].ops[0]], &[l::Ty::Num]), false),
        "minimum" => some(vec![lw.bin(Bin::Min, x0(), a[1].ops[0])], false),
        "maximum" => some(vec![lw.bin(Bin::Max, x0(), a[1].ops[0])], false),
        "pow" => {
            let r = lw.bin(Bin::Pow, x0(), a[1].ops[0]);
            some(vec![f32r(lw, r)], false)
        }
        "powi" => {
            let e = s(lw, &a[1]);
            let r = lw.bin(Bin::Pow, x0(), e);
            some(vec![f32r(lw, r)], false)
        }
        "exp2" => {
            let r = lw.bin(Bin::Pow, N(2.0), x0());
            some(vec![f32r(lw, r)], false)
        }
        "exp" | "log" | "sin" | "cos" | "tan" | "asin" | "acos" | "atan" | "sinh" | "cosh" | "tanh" => {
            let r = lw.num(Rv::Builtin(math_fn(b), vec![x0()]));
            some(vec![f32r(lw, r)], false)
        }
        "atan2" => {
            let r = lw.num(Rv::Builtin("math.atan2", vec![x0(), a[1].ops[0]]));
            some(vec![f32r(lw, r)], false)
        }
        "log2" | "log10" => {
            let r = lw.num(Rv::Builtin("math.log", vec![x0(), N(if b == "log2" { 2.0 } else { 10.0 })]));
            some(vec![f32r(lw, r)], false)
        }
        "fma" | "fmuladd" => {
            let m = lw.bin(Bin::Mul, x0(), a[1].ops[0]);
            let r = lw.bin(Bin::Add, m, a[2].ops[0]);
            some(vec![f32r(lw, r)], false)
        }
        "ldexp" => {
            let e = s(lw, &a[1]);
            let r = lw.num(Rv::Builtin("math.ldexp", vec![x0(), e]));
            some(vec![f32r(lw, r)], false)
        }
        "is.fpclass" => {
            let x = x0();
            let mask = match a[1].ops[0] {
                Operand::Num(m) => m as u32,
                _ => return Err("non-constant is.fpclass mask".into()),
            };
            let min_normal = if is_f32(lw, &a[0].ty) { 1.1754943508222875e-38 } else { 2.2250738585072014e-308 };
            let ax = lw.un(Un::Abs, x);
            // sign: x < 0, or negative zero (1/x == -inf)
            let inv = lw.bin(Bin::Div, N(1.0), x);
            let neg0 = lw.bin(Bin::Lt, inv, N(0.0));
            let negx = lw.bin(Bin::Lt, x, N(0.0));
            let neg = lw.bin(Bin::Or, negx, neg0);
            let pos = lw.un(Un::Not, neg);
            let nan = lw.bin(Bin::Ne, x, x);
            let inf = lw.bin(Bin::Eq, ax, N(f64::INFINITY));
            let zero = lw.bin(Bin::Eq, x, N(0.0));
            let small = lw.bin(Bin::Lt, ax, N(min_normal));
            let nz = lw.un(Un::Not, zero);
            let sub = lw.bin(Bin::And, small, nz);
            let big = lw.bin(Bin::Le, N(min_normal), ax);
            let ninf = lw.un(Un::Not, inf);
            let normal = lw.bin(Bin::And, big, ninf);
            let mut acc = Operand::Bool(false);
            let classes: [(u32, Operand, Option<Operand>); 9] = [
                (0b11, nan, None),
                (1 << 2, inf, Some(neg)),
                (1 << 3, normal, Some(neg)),
                (1 << 4, sub, Some(neg)),
                (1 << 5, zero, Some(neg)),
                (1 << 6, zero, Some(pos)),
                (1 << 7, sub, Some(pos)),
                (1 << 8, normal, Some(pos)),
                (1 << 9, inf, Some(pos)),
            ];
            for (bit, c, sign) in classes {
                if mask & bit == 0 {
                    continue;
                }
                let t = match sign {
                    Some(sg) => lw.bin(Bin::And, c, sg),
                    None => c,
                };
                acc = lw.bin(Bin::Or, acc, t);
            }
            some(vec![acc], false)
        }
        "modf" => {
            let t = lw.un(Un::Trunc, x0());
            let f = lw.bin(Bin::Sub, x0(), t);
            // modf(±inf) = (±0, ±inf)
            let inf = lw.un(Un::Abs, x0());
            let is_inf = lw.bin(Bin::Eq, inf, N(f64::INFINITY));
            let f = lw.select(l::Ty::Num, is_inf, N(0.0), f);
            let f = lw.call_ext("copysign", vec![f, x0()], &[l::Ty::Num])[0];
            some(vec![f, t], false)
        }
        "sincos" => {
            let s = lw.num(Rv::Builtin("math.sin", vec![x0()]));
            let c = lw.num(Rv::Builtin("math.cos", vec![x0()]));
            some(vec![f32r(lw, s), f32r(lw, c)], false)
        }
        "frexp" => {
            let r = lw.call_ext("math.frexp", vec![x0()], &[l::Ty::Num, l::Ty::Num]);
            some(r, false)
        }
        "sadd.with.overflow" | "uadd.with.overflow" | "ssub.with.overflow" | "usub.with.overflow" | "smul.with.overflow"
        | "umul.with.overflow" => {
            let bits = bits_of(lw, &a[0].ty);
            let signed = b.starts_with('s');
            let kind = &b[1..4];
            if bits <= 32 {
                let x = lw.arg_as(&a[0], signed)[0];
                let y = lw.arg_as(&a[1], signed)[0];
                let k = IntKind { bits: bits as u8, signed };
                let (exact, wrapped) = match kind {
                    "add" | "sub" => {
                        let e = lw.bin(if kind == "add" { Bin::Add } else { Bin::Sub }, x, y);
                        (e, lw.wrap(e, bits, false))
                    }
                    _ => {
                        let e = lw.bin(Bin::Mul, x, y);
                        let xu = lw.conv(x, bits, signed, false);
                        let yu = lw.conv(y, bits, signed, false);
                        let w = if bits <= 16 { lw.wrap(e, bits, false) } else { lw.bin(Bin::IMul32, xu, yu) };
                        (e, w)
                    }
                };
                let lo = lw.bin(Bin::Lt, exact, N(k.min()));
                let hi = lw.bin(Bin::Lt, N(k.max()), exact);
                let ov = lw.bin(Bin::Or, lo, hi);
                some(vec![wrapped, ov], false)
            } else if bits <= 64 {
                let name = match kind {
                    "add" => "addo64",
                    "sub" => "subo64",
                    _ => "mulo64",
                };
                let (x, y) = if signed {
                    (lw.sext_limbs(bits, a[0].ops.clone()), lw.sext_limbs(bits, a[1].ops.clone()))
                } else {
                    (a[0].ops.clone(), a[1].ops.clone())
                };
                // (zero-extended already when unsigned: the top limb is canonical)
                let (x, y) = if signed || bits == 64 { (x, y) } else { (vec![x[0], x[1]], vec![y[0], y[1]]) };
                let r = lw.call_ext(name, vec![x[0], x[1], y[0], y[1], Operand::Bool(signed)], &[l::Ty::Num; 3]);
                let ov = lw.un(Un::NumToBool, r[2]);
                if bits == 64 {
                    return some(vec![r[0], r[1], ov], false);
                }
                // narrower (i33 and up): the 64-bit result, cut to the width; it overflows too
                // when cutting changes it
                let cut = lw.norm_limbs(bits, vec![r[0], r[1]]);
                let back = if signed { lw.sext_limbs(bits, cut.clone()) } else { cut.clone() };
                let same = lw.cmp_values(cobalt_ll::ICmp::Eq, 64, back, vec![r[0], r[1]]);
                let changed = lw.un(Un::Not, same);
                let ov = lw.bin(Bin::Or, ov, changed);
                some(vec![cut[0], cut[1], ov], false)
            } else {
                let name = match kind {
                    "add" => "addo128",
                    "sub" => "subo128",
                    _ => "mulo128",
                };
                let mut args = a[0].ops.clone();
                args.extend(a[1].ops.clone());
                args.push(Operand::Bool(signed));
                let r = lw.call_ext(name, args, &[l::Ty::Num; 5]);
                let ov = lw.un(Un::NumToBool, r[4]);
                some(vec![r[0], r[1], r[2], r[3], ov], false)
            }
        }
        "sadd.sat" | "uadd.sat" | "ssub.sat" | "usub.sat" => {
            let bits = bits_of(lw, &a[0].ty);
            if bits > 32 {
                // wide: compute modulo 2^bits, then detect overflow and saturate
                use cobalt_ll::{BinOp, ICmp};
                let add = b.contains("add");
                let x = a[0].ops.clone();
                let y = a[1].ops.clone();
                let n = x.len();
                let top = bits - 32 * (n as u32 - 1);
                let r = lw.wide(if add { BinOp::Add } else { BinOp::Sub }, bits, x.clone(), y.clone())?;
                let r = lw.norm_limbs(bits, r);
                let limbs = |lo: f64, top_v: f64| -> Vec<Operand> {
                    (0..n).map(|i| N(if i + 1 == n { top_v } else { lo })).collect()
                };
                let topmax = 2f64.powi(top as i32);
                let out: Vec<Operand> = if b.starts_with('u') {
                    if add {
                        let c = lw.cmp_values(ICmp::Ult, bits, r.clone(), x);
                        let m = limbs(4294967295.0, topmax - 1.0);
                        r.iter().zip(&m).map(|(p, q)| lw.select(l::Ty::Num, c, *q, *p)).collect()
                    } else {
                        let c = lw.cmp_values(ICmp::Ult, bits, x, y);
                        r.iter().map(|p| lw.select(l::Ty::Num, c, N(0.0), *p)).collect()
                    }
                } else {
                    let zero = limbs(0.0, 0.0);
                    let y_nonneg = lw.cmp_values(ICmp::Sge, bits, y, zero);
                    // add: overflow iff (y >= 0) != (r >= x); sub: iff (y >= 0) != (r <= x)
                    let rel = lw.cmp_values(if add { ICmp::Sge } else { ICmp::Sle }, bits, r.clone(), x);
                    let ovf = lw.bin(Bin::Ne, y_nonneg, rel);
                    let max = limbs(4294967295.0, topmax / 2.0 - 1.0);
                    let min = limbs(0.0, topmax / 2.0);
                    let (hi, lo) = if add { (max, min) } else { (min, max) };
                    (0..n)
                        .map(|i| {
                            let sat = lw.select(l::Ty::Num, y_nonneg, hi[i], lo[i]);
                            lw.select(l::Ty::Num, ovf, sat, r[i])
                        })
                        .collect()
                };
                return some(out, false);
            }
            let signed = b.starts_with('s');
            let x = lw.arg_as(&a[0], signed)[0];
            let y = lw.arg_as(&a[1], signed)[0];
            let k = IntKind { bits: bits as u8, signed };
            let e = lw.bin(if b.contains("add") { Bin::Add } else { Bin::Sub }, x, y);
            let e = lw.bin(Bin::Max, e, N(k.min()));
            some(vec![lw.bin(Bin::Min, e, N(k.max()))], signed)
        }
        "scmp" | "ucmp" => {
            let bits = bits_of(lw, &a[0].ty);
            let pl = if b == "scmp" { cobalt_ll::ICmp::Slt } else { cobalt_ll::ICmp::Ult };
            let pg = if b == "scmp" { cobalt_ll::ICmp::Sgt } else { cobalt_ll::ICmp::Ugt };
            let (x, y) = if bits <= 32 {
                let sg = b == "scmp";
                (vec![lw.arg_as(&a[0], sg)[0]], vec![lw.arg_as(&a[1], sg)[0]])
            } else {
                (a[0].ops.clone(), a[1].ops.clone())
            };
            let lt = if bits <= 32 { lw.bin(Bin::Lt, x[0], y[0]) } else { lw.cmp_values(pl, bits, x.clone(), y.clone()) };
            let gt = if bits <= 32 { lw.bin(Bin::Lt, y[0], x[0]) } else { lw.cmp_values(pg, bits, x, y) };
            let g = lw.select(l::Ty::Num, gt, N(1.0), N(0.0));
            let r = lw.select(l::Ty::Num, lt, N(-1.0), g);
            some(vec![r], true)
        }
        "fptosi.sat" | "fptoui.sat" => {
            let bits = bits_of(lw, ret);
            if bits > 32 {
                return Err(format!("{b} to i{bits}"));
            }
            let signed = b == "fptosi.sat";
            some(vec![lw.un(Un::FToI(IntKind { bits: bits as u8, signed }), x0())], signed)
        }
        "ptrmask" => {
            let m = u(lw, &a[1]);
            some(vec![lw.bin(Bin::BAnd, x0(), m)], false)
        }
        _ => Err(format!("unsupported intrinsic {name}")),
    }
}

fn math_fn(b: &str) -> &'static str {
    match b {
        "exp" => "math.exp",
        "log" => "math.log",
        "sin" => "math.sin",
        "cos" => "math.cos",
        "tan" => "math.tan",
        "asin" => "math.asin",
        "acos" => "math.acos",
        "atan" => "math.atan",
        "sinh" => "math.sinh",
        "cosh" => "math.cosh",
        "tanh" => "math.tanh",
        _ => unreachable!(),
    }
}

/// A small non-negative count as a value of integer type `ret` (limbs for wide types).
fn widen(lw: &mut Lower, r: Operand, ret: &Type) -> Vec<Operand> {
    let n = lw.lay().width(ret);
    let mut v = vec![r];
    v.resize(n, N(0.0));
    v
}

/// An integral double as an integer of type `ret` (signed form / limbs).
fn int_from_float(lw: &mut Lower, r: Operand, ret: &Type) -> Vec<Operand> {
    match lw.lay().resolve(ret).clone() {
        Type::Int(b) if b <= 32 => vec![r],
        _ => lw.call_ext("ftoi64", vec![r], &[l::Ty::Num, l::Ty::Num]),
    }
}

// ---------------------------------------------------------------------- C library builtins

const MATH1: &[&str] = &[
    "sin", "cos", "tan", "asin", "acos", "atan", "sinh", "cosh", "tanh", "exp", "log", "sqrt", "floor", "ceil", "fabs",
    "trunc", "round", "rint", "nearbyint", "log2", "log10", "exp2", "cbrt", "lround", "llround", "lrint", "llrint",
];
const MATH2: &[&str] = &["atan2", "pow", "fmod", "copysign", "fmin", "fmax", "ldexp", "hypot", "fdim"];
const OTHER: &[&str] = &[
    "malloc", "calloc", "realloc", "free", "aligned_alloc", "memalign", "posix_memalign", "memcpy", "memmove", "memset",
    "memcmp", "bcmp", "strlen", "abort", "exit", "_Exit", "putchar", "puts", "abs", "labs",
    // (a direct call is lowered where the call is; these are for a pointer to it: libpng
    // keeps longjmp in a field)
    "longjmp", "_longjmp", "siglongjmp",
];

/// C++ operator new / delete (size_t mangles as `m`, unsigned long, on this target; `j` too).
fn is_new(n: &str) -> bool {
    ["_Znwm", "_Znam", "_Znwj", "_Znaj"].iter().any(|p| n.starts_with(p))
}
fn is_delete(n: &str) -> bool {
    n.starts_with("_ZdlPv") || n.starts_with("_ZdaPv")
}

/// Functions the runtime can provide when the program doesn't define them.
pub fn is_builtin(name: &str) -> bool {
    let m = name.strip_suffix('f').filter(|m| MATH1.contains(m) || MATH2.contains(m)).unwrap_or(name);
    let m = name.strip_suffix('l').filter(|m| MATH1.contains(m) || MATH2.contains(m)).unwrap_or(m);
    MATH1.contains(&m) || MATH2.contains(&m) || OTHER.contains(&name) || name.starts_with("luau::") || is_new(name) || is_delete(name)
}

pub fn builtin(lw: &mut Lower, name: &str, a: &[ArgV], ret: &Type, _want: bool) -> Out {
    if let Some(code) = name.strip_prefix("luau::") {
        return glue(lw, name, code, a, ret);
    }
    // the program's static constructors (the C library's startup calls this when it runs
    // them itself, as musl does from _init)
    if name == "__cobalt_ctors" {
        let id = lw.cx.fn_id(crate::cx::FnKind::Init);
        lw.push(Stmt::Call { dests: vec![], callee: l::Callee::Func(id), args: vec![] });
        return Ok(Some((vec![], false)));
    }
    // longjmp through a function pointer (a direct call is lowered with the call, the same way)
    if matches!(name, "longjmp" | "_longjmp" | "siglongjmp") {
        let buf = a.first().map(|v| v.ops[0]).unwrap_or(Operand::Num(0.0));
        let v = a.get(1).map(|v| v.ops[0]).unwrap_or(Operand::Num(1.0));
        let tok = lw.num(Rv::Load { mem: Mem::U32, addr: buf, off: 0 });
        lw.call_ext("rt_longjmp", vec![tok, v], &[]);
        lw.term(l::Term::Unreachable);
        let b = lw.new_block();
        lw.cur = b;
        return Ok(Some((vec![], false)));
    }
    // math: double, float (`f` suffix) and long double (`l` suffix, carried as double)
    let (m, f32v) = match name.strip_suffix('f') {
        Some(m) if MATH1.contains(&m) || MATH2.contains(&m) => (m, true),
        _ => match name.strip_suffix('l') {
            Some(m) if MATH1.contains(&m) || MATH2.contains(&m) => (m, false),
            _ => (name, false),
        },
    };
    let rnd = |lw: &mut Lower, x: Operand| if f32v { lw.un(Un::F32Round, x) } else { x };
    if MATH1.contains(&m) || MATH2.contains(&m) {
        let x = a.first().map(|v| v.ops[0]).unwrap_or(N(0.0));
        let y = a.get(1).map(|v| v.ops[0]).unwrap_or(N(0.0));
        let r = match m {
            "sqrt" => lw.un(Un::Sqrt, x),
            "floor" => lw.un(Un::Floor, x),
            "ceil" => lw.un(Un::Ceil, x),
            "fabs" => lw.un(Un::Abs, x),
            "trunc" => lw.un(Un::Trunc, x),
            "round" => lw.call_ext("roundaway", vec![x], &[l::Ty::Num])[0],
            "rint" | "nearbyint" => lw.call_ext("roundeven", vec![x], &[l::Ty::Num])[0],
            "lround" | "llround" | "lrint" | "llrint" => {
                let r = lw.call_ext(if m.contains("rint") { "roundeven" } else { "roundaway" }, vec![x], &[l::Ty::Num])[0];
                return some(int_from_float(lw, r, ret), true);
            }
            "log2" => lw.num(Rv::Builtin("math.log", vec![x, N(2.0)])),
            "log10" => lw.num(Rv::Builtin("math.log", vec![x, N(10.0)])),
            "exp2" => lw.bin(Bin::Pow, N(2.0), x),
            "cbrt" => {
                let ax = lw.un(Un::Abs, x);
                let r = lw.bin(Bin::Pow, ax, N(1.0 / 3.0));
                lw.call_ext("copysign", vec![r, x], &[l::Ty::Num])[0]
            }
            "atan2" => lw.num(Rv::Builtin("math.atan2", vec![x, y])),
            "pow" => lw.bin(Bin::Pow, x, y),
            "fmod" => lw.bin(Bin::FMod, x, y),
            "copysign" => lw.call_ext("copysign", vec![x, y], &[l::Ty::Num])[0],
            "fmin" => lw.call_ext("fmin", vec![x, y], &[l::Ty::Num])[0],
            "fmax" => lw.call_ext("fmax", vec![x, y], &[l::Ty::Num])[0],
            "fdim" => {
                let d = lw.bin(Bin::Sub, x, y);
                lw.bin(Bin::Max, d, N(0.0))
            }
            "hypot" => {
                let a2 = lw.bin(Bin::Mul, x, x);
                let b2 = lw.bin(Bin::Mul, y, y);
                let s2 = lw.bin(Bin::Add, a2, b2);
                lw.un(Un::Sqrt, s2)
            }
            "ldexp" => {
                let e = lw.arg_as(&a[1], true)[0];
                lw.num(Rv::Builtin("math.ldexp", vec![x, e]))
            }
            other => lw.num(Rv::Builtin(math_fn(other), vec![x])),
        };
        return some(vec![rnd(lw, r)], false);
    }
    let num = |lw: &mut Lower, f: &str, args: Vec<Operand>| -> Vec<Operand> { lw.call_ext(f, args, &[l::Ty::Num]) };
    match name {
        "malloc" => {
            let n = u(lw, &a[0]);
            some(num(lw, "rt_malloc", vec![n]), false)
        }
        "calloc" => {
            let n = u(lw, &a[0]);
            let s = u(lw, &a[1]);
            some(num(lw, "rt_calloc", vec![n, s]), false)
        }
        "realloc" => {
            let n = u(lw, &a[1]);
            some(num(lw, "rt_realloc_c", vec![a[0].ops[0], n]), false)
        }
        n if is_new(n) => {
            let size = u(lw, &a[0]);
            if n.contains("align_val_t") {
                let al = u(lw, &a[1]);
                return some(num(lw, "rt_aligned_alloc", vec![al, size]), false);
            }
            some(num(lw, "rt_malloc", vec![size]), false)
        }
        n if is_delete(n) => {
            lw.call_ext("rt_free", vec![a[0].ops[0]], &[]);
            some(vec![], false)
        }
        "free" => {
            lw.call_ext("rt_free", vec![a[0].ops[0]], &[]);
            some(vec![], false)
        }
        "aligned_alloc" | "memalign" => {
            let al = u(lw, &a[0]);
            let n = u(lw, &a[1]);
            some(num(lw, "rt_aligned_alloc", vec![al, n]), false)
        }
        "posix_memalign" => {
            let al = u(lw, &a[1]);
            let n = u(lw, &a[2]);
            let p = num(lw, "rt_aligned_alloc", vec![al, n])[0];
            lw.push(Stmt::Store { mem: Mem::U32, addr: a[0].ops[0], off: 0, val: p });
            some(vec![N(0.0)], false)
        }
        "memcpy" | "memmove" => {
            let len = u(lw, &a[2]);
            lw.push(Stmt::Copy { dst: a[0].ops[0], src: a[1].ops[0], len });
            some(vec![a[0].ops[0]], false)
        }
        "memset" => {
            let v = u(lw, &a[1]);
            let v = lw.bin(Bin::BAnd, v, N(255.0));
            let len = u(lw, &a[2]);
            lw.push(Stmt::Fill { dst: a[0].ops[0], val: v, len });
            some(vec![a[0].ops[0]], false)
        }
        "memcmp" | "bcmp" => {
            let len = u(lw, &a[2]);
            some(num(lw, "memcmp", vec![a[0].ops[0], a[1].ops[0], len]), true)
        }
        "strlen" => some(num(lw, "rt_strlen", vec![a[0].ops[0]]), false),
        "abort" => {
            lw.call_ext("rt_abort", vec![], &[]);
            lw.term(l::Term::Unreachable);
            let b = lw.new_block();
            lw.cur = b;
            some(vec![], false)
        }
        "exit" | "_Exit" => {
            let c = s(lw, &a[0]);
            lw.call_ext("rt_exit", vec![c], &[]);
            lw.term(l::Term::Unreachable);
            let b = lw.new_block();
            lw.cur = b;
            some(vec![], false)
        }
        "putchar" => {
            let c = u(lw, &a[0]);
            some(num(lw, "rt_putchar", vec![c]), false)
        }
        "puts" => some(num(lw, "rt_puts", vec![a[0].ops[0]]), true),
        "abs" | "labs" => {
            let x = s(lw, &a[0]);
            some(vec![lw.un(Un::Abs, x)], false)
        }
        _ => Ok(None),
    }
}

/// Call a `luau::` import: integers are passed as signed numbers, 64-bit integers as numbers.
fn glue(lw: &mut Lower, name: &str, _code: &str, a: &[ArgV], ret: &Type) -> Out {
    let mut args = vec![];
    for v in a {
        let leaves = lw.lay().leaves(&v.ty);
        match leaves.as_slice() {
            [(_, Leaf::Int(_))] => args.push(lw.arg_as(v, true)[0]),
            [(_, Leaf::I64(bits))] => {
                let x = lw.sext_limbs(*bits, v.ops.clone());
                args.push(lw.call_ext("i64tof", x, &[l::Ty::Num])[0]);
            }
            [(_, Leaf::I128(_))] => return Err(format!("128-bit argument to {name}")),
            _ => args.extend(v.ops.iter().copied()),
        }
    }
    let leaves = lw.lay().leaves(ret);
    match leaves.as_slice() {
        [] => {
            lw.call_ext(name, args, &[]);
            some(vec![], false)
        }
        [(_, Leaf::Int(bits))] => {
            let r = lw.call_ext(name, args, &[l::Ty::Num])[0];
            some(vec![lw.wrap(r, *bits, true)], true)
        }
        [(_, Leaf::I64(_))] => {
            let r = lw.call_ext(name, args, &[l::Ty::Num])[0];
            some(lw.call_ext("ftoi64", vec![r], &[l::Ty::Num, l::Ty::Num]), false)
        }
        [(_, leaf)] if !matches!(leaf, Leaf::I128(_)) => {
            let t = leaf.lty();
            some(lw.call_ext(name, args, &[t]), false)
        }
        _ => Err(format!("unsupported return type for {name}")),
    }
}
