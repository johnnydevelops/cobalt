//! Interval range analysis: deletes redundant integer wraps and sinks wraps through
//! add/sub chains (doubles are exact below 2^53, so `((a+b)%m + c)%m == (a+b+c)%m`).

use crate::ir::*;

const INF: f64 = f64::INFINITY;
const EXACT: f64 = 4503599627370496.0; // 2^52 safety margin

#[derive(Clone, Copy, Debug, PartialEq)]
struct Iv(f64, f64);

impl Iv {
    const FULL: Iv = Iv(-INF, INF);
    const U32: Iv = Iv(0.0, 4294967295.0);
    fn union(self, o: Iv) -> Iv {
        Iv(self.0.min(o.0), self.1.max(o.1))
    }
    fn within(self, lo: f64, hi: f64) -> bool {
        self.0 >= lo && self.1 <= hi
    }
    fn mag(self) -> f64 {
        self.0.abs().max(self.1.abs())
    }
}

fn mem_iv(m: Mem) -> Iv {
    match m {
        Mem::U8 => Iv(0.0, 255.0),
        Mem::I8 => Iv(-128.0, 127.0),
        Mem::U16 => Iv(0.0, 65535.0),
        Mem::I16 => Iv(-32768.0, 32767.0),
        Mem::U32 => Iv::U32,
        Mem::I32 => Iv(-2147483648.0, 2147483647.0),
        _ => Iv::FULL,
    }
}

/// `2^k - 1` for the smallest k with `2^k > x` (x a nonnegative u32 bound).
fn bit_cover(x: f64) -> f64 {
    let mut c = 1.0;
    while c <= x.floor() {
        c *= 2.0;
    }
    c - 1.0
}

struct Ranges {
    iv: Vec<Option<Iv>>,
}

impl Ranges {
    fn op(&self, o: &Operand) -> Iv {
        match o {
            Operand::Num(n) => Iv(*n, *n),
            Operand::Bool(_) => Iv(0.0, 1.0),
            Operand::Var(v) => self.iv[*v as usize].unwrap_or(Iv::FULL),
        }
    }
    fn rv(&self, rv: &Rv) -> Iv {
        match rv {
            Rv::Use(o) => self.op(o),
            Rv::Bin(op, a, b) => {
                let (x, y) = (self.op(a), self.op(b));
                match op {
                    Bin::Add => Iv(x.0 + y.0, x.1 + y.1),
                    Bin::Sub => Iv(x.0 - y.1, x.1 - y.0),
                    Bin::Mul => {
                        let c = [x.0 * y.0, x.0 * y.1, x.1 * y.0, x.1 * y.1];
                        if c.iter().any(|v| v.is_nan()) {
                            Iv::FULL
                        } else {
                            Iv(c.iter().cloned().fold(INF, f64::min), c.iter().cloned().fold(-INF, f64::max))
                        }
                    }
                    Bin::FloorDiv if x.0 >= 0.0 && y.0 >= 1.0 => Iv((x.0 / y.1).floor().max(0.0), (x.1 / y.0).floor()),
                    Bin::Div if y.0 == y.1 && y.0 > 0.0 => Iv(x.0 / y.0, x.1 / y.0),
                    Bin::Mod if y.0 == y.1 && y.0 > 0.0 => Iv(0.0, y.0 - 1.0),
                    Bin::Mod if y.0 >= 1.0 => Iv(0.0, y.1 - 1.0),
                    Bin::FMod if y.0 >= 1.0 => Iv(-(y.1 - 1.0).min(x.mag()), (y.1 - 1.0).min(x.mag())),
                    Bin::BAnd if x.0 >= 0.0 && y.0 >= 0.0 => Iv(0.0, x.1.min(y.1).min(4294967295.0)),
                    // bits of nonnegative u32 operands: no more bits than the wider one
                    Bin::BOr if x.within(0.0, 4294967295.0) && y.within(0.0, 4294967295.0) => {
                        Iv(x.0.max(y.0).floor(), bit_cover(x.1.max(y.1)))
                    }
                    Bin::BXor if x.within(0.0, 4294967295.0) && y.within(0.0, 4294967295.0) => Iv(0.0, bit_cover(x.1.max(y.1))),
                    Bin::Shl if x.within(0.0, 4294967295.0) && y.0 == y.1 && (0.0..32.0).contains(&y.0) && y.0.fract() == 0.0 && {
                        let m = 2f64.powi(y.0 as i32);
                        x.1.floor() * m <= 4294967295.0
                    } =>
                    {
                        let m = 2f64.powi(y.0 as i32);
                        Iv(x.0.floor() * m, x.1.floor() * m)
                    }
                    Bin::BAnd | Bin::BOr | Bin::BXor | Bin::Shl | Bin::Sar | Bin::Rol | Bin::Ror | Bin::IMul32 => Iv::U32,
                    Bin::Shr if x.within(0.0, 4294967295.0) && y.0 == y.1 && (0.0..32.0).contains(&y.0) && y.0.fract() == 0.0 => {
                        let m = 2f64.powi(y.0 as i32);
                        Iv((x.0 / m).floor(), (x.1 / m).floor())
                    }
                    Bin::Shr if x.0 >= 0.0 && x.1 <= 4294967295.0 => Iv(0.0, x.1),
                    Bin::Shr => Iv::U32,
                    Bin::Min => Iv(x.0.min(y.0), x.1.min(y.1)),
                    Bin::Max => Iv(x.0.max(y.0), x.1.max(y.1)),
                    Bin::Eq | Bin::Ne | Bin::Lt | Bin::Le | Bin::And | Bin::Or => Iv(0.0, 1.0),
                    _ => Iv::FULL,
                }
            }
            Rv::Un(op, a) => {
                let x = self.op(a);
                match op {
                    Un::Neg => Iv(-x.1, -x.0),
                    Un::Wrap(k) | Un::WrapNear(k, ..) => {
                        if x.within(k.min(), k.max()) {
                            x
                        } else {
                            Iv(k.min(), k.max())
                        }
                    }
                    Un::BNot | Un::BSwap => Iv::U32,
                    Un::Clz | Un::Ctz | Un::Popcnt => Iv(0.0, 32.0),
                    Un::BoolToNum => Iv(0.0, 1.0),
                    Un::FToI(k) => Iv(k.min(), k.max()),
                    Un::Abs => Iv(0.0, x.mag()),
                    _ => Iv::FULL,
                }
            }
            Rv::Load { mem, .. } => mem_iv(*mem),
            Rv::Select(_, a, b) => self.op(a).union(self.op(b)),
            Rv::Builtin(..) => Iv::FULL,
        }
    }
}

/// For each block: interval refinements valid at block entry, from the branch of its single
/// predecessor (`a < b` / `a <= b` on integer-ranged operands). Refinements for a var hold
/// until that var is redefined inside the block.
fn edge_facts(f: &Function, r: &Ranges) -> Vec<Vec<(VarId, Iv)>> {
    let n = f.vars.len();
    let mut def_at: Vec<Option<(usize, usize)>> = vec![None; n];
    let mut defs = vec![0u32; n];
    for (bi, b) in f.blocks.iter().enumerate() {
        for (si, s) in b.stmts.iter().enumerate() {
            for d in s.def() {
                defs[d as usize] += 1;
                def_at[d as usize] = Some((bi, si));
            }
        }
    }
    let mut preds = vec![Vec::new(); f.blocks.len()];
    for (bi, b) in f.blocks.iter().enumerate() {
        for s in crate::structure::succs_dedup(&b.term) {
            preds[s as usize].push(bi);
        }
    }
    let int = |v: VarId| f.vars[v as usize].range.is_some();
    let mut out = vec![Vec::new(); f.blocks.len()];
    for (bi, ps) in preds.iter().enumerate() {
        if ps.len() != 1 {
            continue;
        }
        let p = ps[0];
        let Term::Br(Operand::Var(c), t, e) = f.blocks[p].term else { continue };
        if t == e || defs[c as usize] != 1 {
            continue;
        }
        let Some((db, ds)) = def_at[c as usize] else { continue };
        if db != p {
            continue;
        }
        let Stmt::Assign(_, Rv::Bin(op, a, b)) = &f.blocks[p].stmts[ds] else { continue };
        // operands must not be redefined between the compare and the branch
        let later = &f.blocks[p].stmts[ds + 1..];
        let redefined = |o: &Operand| match o {
            Operand::Var(v) => later.iter().any(|s| s.def().contains(v)),
            _ => false,
        };
        if redefined(a) || redefined(b) {
            continue;
        }
        let taken = t as usize == bi;
        // normalize to x < y (strict) or x <= y
        let (x, y, strict) = match (op, taken) {
            (Bin::Lt, true) => (*a, *b, true),
            (Bin::Le, true) => (*a, *b, false),
            (Bin::Lt, false) => (*b, *a, false), // !(a<b) => b <= a
            (Bin::Le, false) => (*b, *a, true),  // !(a<=b) => b < a
            _ => continue,
        };
        let is_int = |o: &Operand| match o {
            Operand::Var(v) => int(*v),
            Operand::Num(n) => n.fract() == 0.0,
            _ => false,
        };
        if !(is_int(&x) && is_int(&y)) {
            continue;
        }
        let d = if strict { 1.0 } else { 0.0 };
        let (ix, iy) = (r.op(&x), r.op(&y));
        if let Operand::Var(xv) = x {
            out[bi].push((xv, Iv(ix.0, ix.1.min(iy.1 - d))));
        }
        if let Operand::Var(yv) = y {
            out[bi].push((yv, Iv(iy.0.max(ix.0 + d), iy.1)));
        }
    }
    out
}

fn analyze(f: &Function) -> Ranges {
    let base = analyze_flow(f, &vec![Vec::new(); f.blocks.len()]);
    let facts = edge_facts(f, &base);
    if facts.iter().all(|v| v.is_empty()) {
        return base;
    }
    analyze_flow(f, &facts)
}

fn analyze_flow(f: &Function, facts: &[Vec<(VarId, Iv)>]) -> Ranges {
    let n = f.vars.len();
    let declared: Vec<Option<Iv>> = f.vars.iter().map(|v| v.range.map(|(a, b)| Iv(a, b))).collect();
    let mut r = Ranges { iv: vec![None; n] };
    let _ = &facts;
    // params, call results, sp: declared or unknown
    for p in &f.params {
        r.iv[*p as usize] = Some(declared[*p as usize].unwrap_or(Iv::FULL));
    }
    for b in &f.blocks {
        for s in &b.stmts {
            match s {
                Stmt::Call { dests, .. } => {
                    for d in dests {
                        r.iv[*d as usize] = Some(declared[*d as usize].unwrap_or(Iv::FULL));
                    }
                }
                Stmt::GetSp(v) => r.iv[*v as usize] = Some(Iv::U32),
                _ => {}
            }
        }
    }
    // fixpoint with widening. It must actually converge: a result that is still changing is
    // not a post-fixpoint, so neither it nor the narrowing built on it would be sound. Widening
    // from round 4 sends every still-growing var to its declared range (or FULL), after which
    // values only stop changing; the cap is a safety net.
    let mut converged = false;
    for round in 0..64 {
        let mut changed = false;
        for (bi, b) in f.blocks.iter().enumerate() {
            // block-entry refinements, valid until the var is redefined in this block
            let mut local: Vec<(VarId, Iv)> = facts[bi].clone();
            for s in &b.stmts {
                if let Stmt::Assign(v, rv) = s {
                    let mut x = if local.is_empty() {
                        r.rv(rv)
                    } else {
                        let saved: Vec<(VarId, Option<Iv>)> = local.iter().map(|(lv, _)| (*lv, r.iv[*lv as usize])).collect();
                        for (lv, iv) in &local {
                            let cur = r.iv[*lv as usize].unwrap_or(Iv::FULL);
                            r.iv[*lv as usize] = Some(Iv(cur.0.max(iv.0), cur.1.min(iv.1)));
                        }
                        let x = r.rv(rv);
                        for (lv, old) in saved {
                            r.iv[lv as usize] = old;
                        }
                        x
                    };
                    local.retain(|(lv, _)| lv != v);
                    if x.0.is_nan() || x.1.is_nan() {
                        x = Iv::FULL;
                    }
                    let cur = r.iv[*v as usize];
                    let mut nx = match cur {
                        None => x,
                        Some(c) => c.union(x),
                    };
                    if round >= 4 && Some(nx) != cur {
                        nx = Iv::FULL; // widen
                    }
                    if let Some(d) = declared[*v as usize] {
                        nx = Iv(nx.0.max(d.0), nx.1.min(d.1));
                    }
                    if Some(nx) != cur {
                        r.iv[*v as usize] = Some(nx);
                        changed = true;
                    }
                } else {
                    for d in s.def() {
                        local.retain(|(lv, _)| *lv != d);
                    }
                }
            }
        }
        if !changed {
            converged = true;
            break;
        }
    }
    if !converged {
        // give up soundly: every assigned var gets its declared range, or FULL
        for b in &f.blocks {
            for s in &b.stmts {
                if let Stmt::Assign(v, _) = s {
                    r.iv[*v as usize] = Some(declared[*v as usize].unwrap_or(Iv::FULL));
                }
            }
        }
        return r;
    }
    // narrowing: widening jumps loop-carried vars to FULL even when an edge fact bounds them
    // (`i + 1` under `i < n`). Re-evaluating every definition from the (sound) widened ranges
    // gives a sound, tighter result.
    // vars also defined by params/calls/GetSp: their non-Assign values aren't re-evaluated
    let mut opaque = vec![false; n];
    for p in &f.params {
        opaque[*p as usize] = true;
    }
    for b in &f.blocks {
        for s in &b.stmts {
            if !matches!(s, Stmt::Assign(..)) {
                for d in s.def() {
                    opaque[d as usize] = true;
                }
            }
        }
    }
    for _ in 0..2 {
        let mut acc: Vec<Option<Iv>> = vec![None; n];
        for (bi, b) in f.blocks.iter().enumerate() {
            let mut local: Vec<(VarId, Iv)> = facts[bi].clone();
            for s in &b.stmts {
                if let Stmt::Assign(v, rv) = s {
                    let saved: Vec<(VarId, Option<Iv>)> = local.iter().map(|(lv, _)| (*lv, r.iv[*lv as usize])).collect();
                    for (lv, iv) in &local {
                        let cur = r.iv[*lv as usize].unwrap_or(Iv::FULL);
                        r.iv[*lv as usize] = Some(Iv(cur.0.max(iv.0), cur.1.min(iv.1)));
                    }
                    let mut x = r.rv(rv);
                    for (lv, old) in saved {
                        r.iv[lv as usize] = old;
                    }
                    local.retain(|(lv, _)| lv != v);
                    if x.0.is_nan() || x.1.is_nan() {
                        x = Iv::FULL;
                    }
                    let a = &mut acc[*v as usize];
                    *a = Some(match *a {
                        None => x,
                        Some(c) => c.union(x),
                    });
                } else {
                    for d in s.def() {
                        local.retain(|(lv, _)| *lv != d);
                    }
                }
            }
        }
        for v in 0..n {
            if opaque[v] {
                continue;
            }
            if let (Some(a), Some(cur)) = (acc[v], r.iv[v]) {
                let mut nx = Iv(cur.0.max(a.0), cur.1.min(a.1));
                if let Some(d) = declared[v] {
                    nx = Iv(nx.0.max(d.0), nx.1.min(d.1));
                }
                if nx.0 <= nx.1 {
                    r.iv[v] = Some(nx);
                }
            }
        }
    }
    r
}

/// Vars whose values come from bit mixing (xor/shift/rotate/multiply): overflow of arithmetic
/// on them is data-dependent, so wraps should be branchless.
fn mixed_vars(f: &Function) -> Vec<bool> {
    let n = f.vars.len();
    let mut mixed = vec![false; n];
    for _ in 0..4 {
        let mut changed = false;
        for b in &f.blocks {
            for s in &b.stmts {
                if let Stmt::Assign(v, rv) = s {
                    if mixed[*v as usize] {
                        continue;
                    }
                    let m = match rv {
                        Rv::Bin(Bin::BXor | Bin::BOr | Bin::BAnd | Bin::Shl | Bin::Shr | Bin::Sar | Bin::Rol | Bin::Ror, _, _) => true,
                        Rv::Un(Un::BNot | Un::BSwap, _) => true,
                        Rv::Bin(Bin::Add | Bin::Sub, a, b2) => [a, b2].iter().any(|o| matches!(o, Operand::Var(x) if mixed[*x as usize])),
                        Rv::Use(Operand::Var(x)) | Rv::Un(Un::Wrap(_) | Un::WrapNear(..), Operand::Var(x)) => mixed[*x as usize],
                        _ => false,
                    };
                    if m {
                        mixed[*v as usize] = true;
                        changed = true;
                    }
                }
            }
        }
        if !changed {
            break;
        }
    }
    mixed
}

pub fn run(f: &mut Function) -> bool {
    let mut changed = false;
    // 1. redundant wraps
    let r = analyze(f);
    let mixed = mixed_vars(f);
    for b in &mut f.blocks {
        for s in &mut b.stmts {
            if let Stmt::Assign(_, rv) = s {
                if let Rv::Un(Un::Wrap(k) | Un::WrapNear(k, ..), x) = rv {
                    let (k, x) = (*k, *x);
                    let iv = r.op(&x);
                    if iv.within(k.min(), k.max()) {
                        *rv = Rv::Use(x);
                        changed = true;
                    } else if matches!(rv, Rv::Un(Un::Wrap(_), _))
                        && iv.within(k.min() - k.modulus(), k.max() + k.modulus())
                        // only when overflow is rare (counters, indices): a data-dependent,
                        // unpredictable branch is slower than a branchless wrap
                        && !matches!(x, Operand::Var(xv) if mixed[xv as usize])
                    {
                        *rv = Rv::Un(Un::WrapNear(k, iv.1 > k.max(), iv.0 < k.min()), x);
                        changed = true;
                    }
                }
            }
        }
    }
    // 2. comparisons decided by ranges (e.g. `ptr == 0` on a non-null pointer)
    for b in &mut f.blocks {
        for s in &mut b.stmts {
            if let Stmt::Assign(_, rv) = s {
                if let Rv::Bin(op @ (Bin::Eq | Bin::Ne | Bin::Lt | Bin::Le), x, y) = rv {
                    let (a, c) = (r.op(x), r.op(y));
                    if a.0.is_nan() || a.1.is_nan() || c.0.is_nan() || c.1.is_nan() {
                        continue;
                    }
                    let decided = match op {
                        Bin::Eq | Bin::Ne => {
                            let disjoint = a.1 < c.0 || c.1 < a.0;
                            let same = a.0 == a.1 && c.0 == c.1 && a.0 == c.0;
                            if disjoint { Some(*op == Bin::Ne) } else if same { Some(*op == Bin::Eq) } else { None }
                        }
                        Bin::Lt => if a.1 < c.0 { Some(true) } else if a.0 >= c.1 { Some(false) } else { None },
                        _ => if a.1 <= c.0 { Some(true) } else if a.0 > c.1 { Some(false) } else { None },
                    };
                    if let Some(v) = decided {
                        *rv = Rv::Use(Operand::Bool(v));
                        changed = true;
                    }
                }
            }
        }
    }
    changed |= simplify_bits(f, &r);
    changed |= lower_imul(f, &r, &mixed);
    changed |= sink_wraps(f);
    changed
}

/// Vars that only ever hold integers (or values outside any finite range the analysis would
/// claim, which the users below never accept): the greatest fixpoint, so loop-carried vars
/// count when every definition keeps them integral.
fn integral_vars(f: &Function) -> Vec<bool> {
    let n = f.vars.len();
    let mut int: Vec<bool> = f.vars.iter().map(|v| v.ty == Ty::Num).collect();
    for p in &f.params {
        int[*p as usize] = f.vars[*p as usize].range.is_some();
    }
    for b in &f.blocks {
        for s in &b.stmts {
            match s {
                Stmt::Call { dests, .. } => {
                    for d in dests {
                        int[*d as usize] &= f.vars[*d as usize].range.is_some();
                    }
                }
                Stmt::GetSp(_) => {}
                _ => {}
            }
        }
    }
    let op = |o: &Operand, int: &Vec<bool>| match o {
        Operand::Num(x) => x.fract() == 0.0,
        Operand::Bool(_) => false,
        Operand::Var(v) => int[*v as usize],
    };
    let mut rounds = 0;
    loop {
        rounds += 1;
        if rounds > 16 {
            // not converging quickly (long chains through loops): only declared ranges count
            for (v, i) in int.iter_mut().enumerate() {
                *i = f.vars[v].range.is_some();
            }
            break;
        }
        let mut changed = false;
        for b in &f.blocks {
            for s in &b.stmts {
                let Stmt::Assign(v, rv) = s else { continue };
                if !int[*v as usize] || f.vars[*v as usize].range.is_some() {
                    continue;
                }
                let ok = match rv {
                    Rv::Use(a) | Rv::Un(Un::Neg | Un::Abs | Un::Wrap(_) | Un::WrapNear(..), a) => op(a, &int),
                    Rv::Un(Un::BNot | Un::Clz | Un::Ctz | Un::Popcnt | Un::BSwap | Un::BoolToNum | Un::FToI(_), _) => true,
                    Rv::Un(Un::Floor | Un::Ceil | Un::Trunc, _) => true,
                    Rv::Un(..) => false,
                    Rv::Bin(Bin::Add | Bin::Sub | Bin::Mul | Bin::Min | Bin::Max | Bin::Mod | Bin::FMod, a, b2) => op(a, &int) && op(b2, &int),
                    Rv::Bin(Bin::FloorDiv, ..) => true,
                    Rv::Bin(Bin::BAnd | Bin::BOr | Bin::BXor | Bin::Shl | Bin::Shr | Bin::Sar | Bin::Rol | Bin::Ror | Bin::IMul32 | Bin::IDivTrunc, ..) => true,
                    Rv::Bin(..) => false,
                    Rv::Load { mem, .. } => !matches!(mem, Mem::F32 | Mem::F64),
                    Rv::Select(_, a, b2) => op(a, &int) && op(b2, &int),
                    Rv::Builtin(..) => false,
                };
                if !ok {
                    int[*v as usize] = false;
                    changed = true;
                }
            }
        }
        if !changed {
            break;
        }
    }
    let _ = n;
    int
}

/// Bit operations that do nothing on what the ranges allow (the lowering of 64-bit arithmetic
/// leaves many: `x | 0`, `x ^ 0`, `x & 0xFFFFFFFF`, `x >> 0`, `u8 >> 8`), and sign tests of
/// narrow values widened by a wrap (`(int8_t)b < 0` on a loaded byte is `127 < b`).
fn simplify_bits(f: &mut Function, r: &Ranges) -> bool {
    let int = integral_vars(f);
    let u32int = |o: &Operand| -> bool {
        let i = r.op(o);
        let integral = match o {
            Operand::Num(x) => x.fract() == 0.0,
            Operand::Var(v) => int[*v as usize],
            Operand::Bool(_) => false,
        };
        integral && i.within(0.0, 4294967295.0)
    };
    // single definitions of the wraps that sign tests look through
    let n = f.vars.len();
    let mut defs = vec![0u32; n];
    for p in &f.params {
        defs[*p as usize] += 1;
    }
    let mut wrap_of: Vec<Option<(IntKind, Operand)>> = vec![None; n];
    for b in &f.blocks {
        for s in &b.stmts {
            for d in s.def() {
                defs[d as usize] += 1;
            }
            if let Stmt::Assign(v, Rv::Un(Un::Wrap(k) | Un::WrapNear(k, ..), x)) = s {
                wrap_of[*v as usize] = Some((*k, *x));
            }
        }
    }
    let mut changed = false;
    // `t = load.u32 [a]; v = wrap.i32(t)` with no other use of t: load it signed
    let mut uses = vec![0u32; n];
    for b in &f.blocks {
        for s in &b.stmts {
            for o in s.operands() {
                if let Operand::Var(v) = o {
                    uses[*v as usize] += 1;
                }
            }
        }
        let mut t = b.term.clone();
        for o in t.operands_mut() {
            if let Operand::Var(v) = o {
                uses[*v as usize] += 2;
            }
        }
    }
    let mut load_at: Vec<Option<(usize, usize)>> = vec![None; n];
    for (bi, b) in f.blocks.iter().enumerate() {
        for (si, s) in b.stmts.iter().enumerate() {
            if let Stmt::Assign(v, Rv::Load { .. }) = s {
                load_at[*v as usize] = Some((bi, si));
            }
        }
    }
    for bi in 0..f.blocks.len() {
        for si in 0..f.blocks[bi].stmts.len() {
            let Stmt::Assign(_, Rv::Un(Un::Wrap(k) | Un::WrapNear(k, ..), Operand::Var(t))) = f.blocks[bi].stmts[si] else { continue };
            let t = t as usize;
            if defs[t] != 1 || uses[t] != 1 || f.vars[t].ty != Ty::Num {
                continue;
            }
            let Some((lb, ls)) = load_at[t] else { continue };
            let Stmt::Assign(_, Rv::Load { mem, .. }) = &mut f.blocks[lb].stmts[ls] else { continue };
            let same_width = matches!((k.bits, *mem), (8, Mem::U8 | Mem::I8) | (16, Mem::U16 | Mem::I16) | (32, Mem::U32 | Mem::I32));
            if !same_width {
                continue;
            }
            *mem = Mem::for_int(k);
            f.vars[t].range = None;
            let Stmt::Assign(v, _) = f.blocks[bi].stmts[si] else { unreachable!() };
            f.blocks[bi].stmts[si] = Stmt::Assign(v, Rv::Use(Operand::Var(t as VarId)));
            // the ranges of t are stale now: nothing below may look through v to t
            wrap_of[v as usize] = None;
            changed = true;
        }
    }
    let num = Operand::Num;
    for bi in 0..f.blocks.len() {
        for si in 0..f.blocks[bi].stmts.len() {
            let Stmt::Assign(v, rv) = &f.blocks[bi].stmts[si] else { continue };
            let v = *v;
            let new = match rv {
                Rv::Bin(Bin::BOr | Bin::BXor, x, Operand::Num(z)) | Rv::Bin(Bin::BOr | Bin::BXor, Operand::Num(z), x) if *z == 0.0 && u32int(x) => {
                    Some(Rv::Use(*x))
                }
                Rv::Bin(Bin::Shl | Bin::Shr | Bin::Sar | Bin::Rol | Bin::Ror, x, Operand::Num(z)) if *z == 0.0 && u32int(x) => Some(Rv::Use(*x)),
                Rv::Bin(Bin::BAnd, _, Operand::Num(z)) | Rv::Bin(Bin::BAnd, Operand::Num(z), _) if *z == 0.0 => Some(Rv::Use(num(0.0))),
                Rv::Bin(Bin::BAnd, x, Operand::Num(m)) | Rv::Bin(Bin::BAnd, Operand::Num(m), x)
                    if u32int(x) && (0.0..=4294967295.0).contains(m) && bit_cover(*m) == *m && r.op(x).1 <= *m =>
                {
                    Some(Rv::Use(*x))
                }
                // sign tests through a wrap to a signed kind of a value in the unsigned range
                Rv::Bin(op @ (Bin::Lt | Bin::Le), a, b) => {
                    let w = |o: &Operand| match o {
                        Operand::Var(w) if defs[*w as usize] == 1 => wrap_of[*w as usize].and_then(|(k, x)| {
                            let ok = k.signed && u32int(&x) && r.op(&x).1 < k.modulus() && match x {
                                Operand::Var(xv) => defs[xv as usize] == 1,
                                _ => false,
                            };
                            ok.then_some((k, x))
                        }),
                        _ => None,
                    };
                    let max = |k: IntKind| num(k.max());
                    match (op, a, b, w(a), w(b)) {
                        // w < 0, w <= -1: x > max
                        (Bin::Lt, _, Operand::Num(c), Some((k, x)), _) if *c == 0.0 => Some(Rv::Bin(Bin::Lt, max(k), x)),
                        (Bin::Le, _, Operand::Num(c), Some((k, x)), _) if *c == -1.0 => Some(Rv::Bin(Bin::Lt, max(k), x)),
                        // 0 <= w, -1 < w: x <= max
                        (Bin::Le, Operand::Num(c), _, _, Some((k, x))) if *c == 0.0 => Some(Rv::Bin(Bin::Le, x, max(k))),
                        (Bin::Lt, Operand::Num(c), _, _, Some((k, x))) if *c == -1.0 => Some(Rv::Bin(Bin::Le, x, max(k))),
                        _ => None,
                    }
                }
                _ => None,
            };
            let new = new.or_else(|| {
                // a number the ranges pin to one integer
                if f.vars[v as usize].ty != Ty::Num || matches!(rv, Rv::Use(_) | Rv::Load { .. }) || !int[v as usize] {
                    return None;
                }
                let i = r.rv(rv);
                // (bit operations only: arithmetic could leave a -0 the constant would not have)
                let bits = matches!(
                    rv,
                    Rv::Bin(Bin::BAnd | Bin::BOr | Bin::BXor | Bin::Shl | Bin::Shr | Bin::Sar | Bin::Rol | Bin::Ror, ..)
                        | Rv::Un(Un::Wrap(_) | Un::WrapNear(..), _)
                );
                (bits && i.0 == i.1 && i.0.is_finite() && i.0.fract() == 0.0).then(|| Rv::Use(num(i.0)))
            });
            if let Some(nrv) = new {
                f.blocks[bi].stmts[si] = Stmt::Assign(v, nrv);
                changed = true;
            }
        }
    }
    changed
}

/// `IMul32(a, b)` (low 32 bits of a u32 product): if the ranges prove the product exact in a
/// double, a plain multiply + wrap; if an operand comes from bit mixing (hashes, PRNGs: big
/// products are the norm), the branch-free 16-bit split; otherwise left for the `imul32f`
/// helper (multiply, with the split only when the product reaches 2^53).
fn lower_imul(f: &mut Function, r: &Ranges, mixed: &[bool]) -> bool {
    let mut changed = false;
    for bi in 0..f.blocks.len() {
        let mut i = 0;
        while i < f.blocks[bi].stmts.len() {
            let Stmt::Assign(v, Rv::Bin(Bin::IMul32, a, b)) = f.blocks[bi].stmts[i].clone() else {
                i += 1;
                continue;
            };
            let (ia, ib) = (r.op(&a), r.op(&b));
            let exact = ia.0 >= 0.0 && ib.0 >= 0.0 && ia.1 * ib.1 < 9007199254740992.0;
            let mix = [a, b].iter().any(|o| matches!(o, Operand::Var(x) if mixed[*x as usize]));
            let new = |f: &mut Function| {
                f.vars.push(VarInfo { ty: Ty::Num, name: None, range: None });
                (f.vars.len() - 1) as VarId
            };
            let k = IntKind { bits: 32, signed: false };
            let stmts: Vec<Stmt> = if exact {
                let t = new(f);
                vec![Stmt::Assign(t, Rv::Bin(Bin::Mul, a, b)), Stmt::Assign(v, Rv::Un(Un::Wrap(k), Operand::Var(t)))]
            } else if mix {
                let n = Operand::Num;
                let (a0, a1, b0, p0, p1, p2, p3, t) = (new(f), new(f), new(f), new(f), new(f), new(f), new(f), new(f));
                let var = Operand::Var;
                vec![
                    Stmt::Assign(a0, Rv::Bin(Bin::BAnd, a, n(65535.0))),
                    Stmt::Assign(a1, Rv::Bin(Bin::Shr, a, n(16.0))),
                    Stmt::Assign(b0, Rv::Bin(Bin::BAnd, b, n(65535.0))),
                    Stmt::Assign(p0, Rv::Bin(Bin::Mul, var(a0), b)),
                    Stmt::Assign(p1, Rv::Bin(Bin::Mul, var(a1), var(b0))),
                    Stmt::Assign(p2, Rv::Bin(Bin::BAnd, var(p1), n(65535.0))),
                    Stmt::Assign(p3, Rv::Bin(Bin::Mul, var(p2), n(65536.0))),
                    Stmt::Assign(t, Rv::Bin(Bin::Add, var(p0), var(p3))),
                    Stmt::Assign(v, Rv::Un(Un::Wrap(k), var(t))),
                ]
            } else {
                i += 1;
                continue;
            };
            let n = stmts.len();
            f.blocks[bi].stmts.splice(i..=i, stmts);
            i += n;
            changed = true;
        }
    }
    changed
}

/// Remove `t = wrap(x)` when `t` (an unranged temp) is used once, by an add/sub chain
/// that ends in a wrap of no larger width, and the unwrapped chain stays exact.
fn sink_wraps(f: &mut Function) -> bool {
    let n = f.vars.len();
    // def site and single use site of each var
    let mut def: Vec<Option<(usize, usize)>> = vec![None; n];
    let mut defs = vec![0u32; n];
    let mut uses = vec![0u32; n];
    let mut user: Vec<Option<(usize, usize)>> = vec![None; n];
    for (bi, b) in f.blocks.iter().enumerate() {
        for (si, s) in b.stmts.iter().enumerate() {
            for d in s.def() {
                defs[d as usize] += 1;
                def[d as usize] = Some((bi, si));
            }
            for o in s.operands() {
                if let Operand::Var(v) = o {
                    uses[*v as usize] += 1;
                    user[*v as usize] = Some((bi, si));
                }
            }
        }
        let mut t = b.term.clone();
        for o in t.operands_mut() {
            if let Operand::Var(v) = o {
                uses[*v as usize] += 2; // terminators are never wrap sinks
            }
        }
    }
    for p in &f.params {
        defs[*p as usize] += 1;
    }
    let mut changed = false;
    let mut r = analyze(f);
    for t in 0..n {
        if defs[t] != 1 || uses[t] != 1 || f.vars[t].range.is_some() {
            continue;
        }
        let Some((bi, si)) = def[t] else { continue };
        let Stmt::Assign(_, Rv::Un(Un::Wrap(k), x)) = &f.blocks[bi].stmts[si] else { continue };
        let (k, x) = (*k, *x);
        if r.op(&x).mag() >= EXACT {
            continue;
        }
        // follow the single-use add/sub chain to a sink wrap
        let mut cur = t;
        let mut extra = r.op(&x).mag() - r.iv[t].map(|i| i.mag()).unwrap_or(0.0);
        let mut ok = false;
        let mut sink = (0, 0);
        for _ in 0..64 {
            if uses[cur] != 1 {
                break;
            }
            let Some((ub, us)) = user[cur] else { break };
            let Stmt::Assign(dst, rv) = &f.blocks[ub].stmts[us] else { break };
            let dst = *dst as usize;
            match rv {
                Rv::Un(Un::Wrap(k2) | Un::WrapNear(k2, ..), _) if k2.bits <= k.bits => {
                    ok = true;
                    sink = (ub, us);
                    break;
                }
                Rv::Bin(Bin::Add | Bin::Sub, _, _) if f.vars[dst].range.is_none() && defs[dst] == 1 => {
                    let m = r.iv[dst].map(|i| i.mag()).unwrap_or(INF);
                    if m + extra.max(0.0) >= EXACT {
                        break;
                    }
                    cur = dst;
                    extra = extra.max(0.0);
                }
                _ => break,
            }
        }
        if ok {
            f.blocks[bi].stmts[si] = Stmt::Assign(t as VarId, Rv::Use(x));
            // a `WrapNear` sink only corrects one modulus step: valid for the wrapped operand,
            // not for the unwrapped chain (`h * 31 + c` is up to 31 steps out of range). Make it
            // a full wrap; `run` narrows it again only if the wider operand allows.
            if let Stmt::Assign(_, Rv::Un(op @ Un::WrapNear(..), _)) = &mut f.blocks[sink.0].stmts[sink.1] {
                let Un::WrapNear(k2, ..) = *op else { unreachable!() };
                *op = Un::Wrap(k2);
            }
            changed = true;
            r = analyze(f);
        }
    }
    changed
}

/// `d = s` where `d` is a non-null var (declared range starting at 1: a reference, `NonNull`,
/// `Box`...) and the copy is the only def of both, with `s` defined earlier in the same block:
/// `s` is non-null too. Without this, copy propagation drops the fact (e.g. a slice iterator's
/// `&T` is just `base + i` after inlining, and `Option<&T>`'s None test survives).
/// Only the lower bound is transferred: integer ranges are not strict invariants of temps.
pub fn transfer_copy_ranges(f: &mut Function) -> bool {
    let mut defs = vec![0u32; f.vars.len()];
    for p in &f.params {
        defs[*p as usize] += 2;
    }
    for b in &f.blocks {
        for s in &b.stmts {
            for d in s.def() {
                defs[d as usize] += 1;
            }
        }
    }
    let mut changed = false;
    for bi in 0..f.blocks.len() {
        let mut defined_here: Vec<VarId> = vec![];
        for si in 0..f.blocks[bi].stmts.len() {
            if let Stmt::Assign(d, Rv::Use(Operand::Var(s))) = &f.blocks[bi].stmts[si] {
                let (d, s) = (*d as usize, *s as usize);
                let nonnull = matches!(f.vars[d].range, Some((lo, _)) if lo >= 1.0);
                if nonnull && defs[s] == 1 && defs[d] == 1 && defined_here.contains(&(s as VarId)) && f.vars[s].ty == f.vars[d].ty {
                    let nr = match f.vars[s].range {
                        None => (1.0, f64::INFINITY),
                        Some((lo, hi)) => (lo.max(1.0), hi),
                    };
                    if nr.0 <= nr.1 && f.vars[s].range != Some(nr) {
                        f.vars[s].range = Some(nr);
                        changed = true;
                    }
                }
            }
            defined_here.extend(f.blocks[bi].stmts[si].def());
        }
    }
    changed
}

/// Loop latches `x = wrap(raw); c = x < y; br c, loop, exit` with `raw` computed in the same
/// block (an induction step like `j + i`): when `y` lies in the wrap's range, `raw < y` already
/// proves `x == raw`. Compare `raw` first and only wrap (and compare again) on the rarely
/// taken path, so the hot loop iteration does a single comparison. Also `y < x` / `<=` with
/// the false edge continuing the loop (`while (x <= y)` rotated).
pub fn defer_latch_wraps(f: &mut Function) -> bool {
    let cfg = crate::structure::Cfg::new(f);
    let loops = super::loops::natural_loops(f, &cfg);
    let mut cands = vec![];
    for bi in 0..f.blocks.len() {
        let b = &f.blocks[bi];
        let Term::Br(Operand::Var(c), t, e) = b.term else { continue };
        let n = b.stmts.len();
        if n < 2 || t == e {
            continue;
        }
        let Stmt::Assign(cv, Rv::Bin(op @ (Bin::Lt | Bin::Le), l, r)) = b.stmts[n - 1] else { continue };
        let Stmt::Assign(x, Rv::Un(wop @ (Un::Wrap(k) | Un::WrapNear(k, ..)), raw @ Operand::Var(rv))) = b.stmts[n - 2] else { continue };
        if cv != c || rv == x {
            continue;
        }
        // which side `x` is on decides the edge on which `raw` is bounded above by `y`, and
        // by how much (`raw <= y - d`)
        let (y, fast_true, d) = match (l, r) {
            (Operand::Var(lv), y) if lv == x && y != Operand::Var(x) => (y, true, if op == Bin::Lt { 1.0 } else { 0.0 }),
            (y, Operand::Var(rv2)) if rv2 == x && y != Operand::Var(x) => (y, false, if op == Bin::Le { 1.0 } else { 0.0 }),
            _ => continue,
        };
        // `raw` defined earlier in this block (keeps the slow path from matching again)
        if !b.stmts[..n - 2].iter().any(|s| s.def().contains(&rv)) {
            continue;
        }
        // the fast edge continues a loop the other edge leaves
        let (fast_to, slow_to) = if fast_true { (t, e) } else { (e, t) };
        let bid = bi as BlockId;
        if !loops.iter().any(|(_, body)| body.contains(&bid) && body.contains(&fast_to) && !body.contains(&slow_to)) {
            continue;
        }
        if matches!(y, Operand::Num(n) if n.fract() != 0.0) {
            continue;
        }
        cands.push((bi, c, op, l, r, x, wop, k, raw, y, d, fast_true));
    }
    if cands.is_empty() {
        return false;
    }
    let ranges = analyze(f);
    let mut changed = false;
    for (bi, c, op, l, r, x, wop, k, raw, y, d, fast_true) in cands {
        let (ir, iy) = (ranges.op(&raw), ranges.op(&y));
        // the fast edge must imply `raw` is already canonical. A `WrapNear` that does not
        // correct below leaves any `raw <= max` unchanged, whatever its lower bound.
        let low_ok = matches!(wop, Un::WrapNear(_, _, false)) || ir.0 >= k.min();
        if !(low_ok && iy.1 - d <= k.max()) {
            continue;
        }
        let Term::Br(_, t, e) = f.blocks[bi].term else { unreachable!() };
        let fast = f.new_block();
        let slow = f.new_block();
        f.blocks[fast as usize] = Block { stmts: vec![Stmt::Assign(x, Rv::Use(raw))], term: Term::Goto(if fast_true { t } else { e }) };
        // the slow path recomputes `c` itself: code after the loop may read the comparison
        // (on the fast path the unwrapped test already gave it the right value)
        f.blocks[slow as usize] = Block {
            stmts: vec![Stmt::Assign(x, Rv::Un(wop, raw)), Stmt::Assign(c, Rv::Bin(op, l, r))],
            term: Term::Br(Operand::Var(c), t, e),
        };
        let sub = |o: Operand| if o == Operand::Var(x) { raw } else { o };
        let b = &mut f.blocks[bi];
        let n = b.stmts.len();
        b.stmts.truncate(n - 2);
        b.stmts.push(Stmt::Assign(c, Rv::Bin(op, sub(l), sub(r))));
        b.term = if fast_true { Term::Br(Operand::Var(c), fast, slow) } else { Term::Br(Operand::Var(c), slow, fast) };
        changed = true;
    }
    changed
}

/// For the emitter: each var's value range, where the var provably holds only integers
/// (`None` otherwise). Integrality is the greatest fixpoint of "every definition computes an
/// integer from integers": loop-carried vars are integers by induction.
pub fn integer_ranges(f: &Function) -> Vec<Option<(f64, f64)>> {
    let n = f.vars.len();
    let mut int = vec![true; n];
    for p in &f.params {
        int[*p as usize] = f.vars[*p as usize].range.is_some();
    }
    for b in &f.blocks {
        for s in &b.stmts {
            if let Stmt::Call { dests, .. } = s {
                for d in dests {
                    int[*d as usize] = f.vars[*d as usize].range.is_some();
                }
            }
        }
    }
    for v in 0..n {
        if f.vars[v].ty != Ty::Num {
            int[v] = false;
        }
    }
    loop {
        let mut changed = false;
        for b in &f.blocks {
            for s in &b.stmts {
                let Stmt::Assign(v, rv) = s else { continue };
                if !int[*v as usize] || f.vars[*v as usize].range.is_some() {
                    continue;
                }
                let op = |o: &Operand| match o {
                    Operand::Num(x) => x.fract() == 0.0,
                    Operand::Var(x) => int[*x as usize],
                    Operand::Bool(_) => false,
                };
                let ok = match rv {
                    Rv::Use(a) => op(a),
                    Rv::Bin(o, a, c) => match o {
                        Bin::Add | Bin::Sub | Bin::Mul | Bin::FloorDiv | Bin::Mod | Bin::FMod | Bin::Min | Bin::Max => op(a) && op(c),
                        Bin::BAnd | Bin::BOr | Bin::BXor | Bin::Shl | Bin::Shr | Bin::Sar | Bin::Rol | Bin::Ror | Bin::IMul32 | Bin::IDivTrunc => true,
                        _ => false,
                    },
                    Rv::Un(o, a) => match o {
                        Un::Neg | Un::Abs | Un::Wrap(_) | Un::WrapNear(..) => op(a),
                        Un::BNot | Un::Clz | Un::Ctz | Un::Popcnt | Un::BSwap | Un::BoolToNum | Un::FToI(_) => true,
                        _ => false,
                    },
                    Rv::Load { mem, .. } => !matches!(mem, Mem::F32 | Mem::F64 | Mem::Bool),
                    Rv::Select(_, a, c) => op(a) && op(c),
                    Rv::Builtin(..) => false,
                };
                if !ok {
                    int[*v as usize] = false;
                    changed = true;
                }
            }
        }
        if !changed {
            break;
        }
    }
    let r = analyze(f);
    (0..n)
        .map(|v| match r.iv[v] {
            Some(iv) if int[v] && iv.0.is_finite() && iv.1.is_finite() => Some((iv.0, iv.1)),
            _ => None,
        })
        .collect()
}
