//! Push operations with constant operands through selects of constants.
//!
//! `t = c ? -1 : (d ? 1 : 0); u = wrap(t); w = 0 < u` (a C comparator result tested by its
//! caller) becomes `w = c ? false : d`: the arithmetic on a small set of known values is
//! evaluated at compile time for each arm.

use crate::ir::*;

/// Max constant leaves of a select tree that gets rebuilt.
const MAX_LEAVES: usize = 4;

pub fn run(f: &mut Function) -> bool {
    let defs = super::def_counts(f);
    let single = |o: &Operand| match o {
        Operand::Var(v) => defs[*v as usize] == 1,
        _ => true,
    };
    // single-def selects whose condition is a constant or single-def var
    let mut sel: Vec<Option<(Operand, Operand, Operand)>> = vec![None; f.vars.len()];
    for b in &f.blocks {
        for s in &b.stmts {
            if let Stmt::Assign(v, Rv::Select(c, x, y)) = s {
                if defs[*v as usize] == 1 && single(c) && single(x) && single(y) {
                    sel[*v as usize] = Some((*c, *x, *y));
                }
            }
        }
    }
    // number of constant leaves, if `o` is a tree of selects with constant leaves
    fn leaves(o: &Operand, sel: &[Option<(Operand, Operand, Operand)>], depth: u32) -> Option<usize> {
        match o {
            Operand::Var(v) if depth < 4 => {
                let (_, x, y) = sel[*v as usize]?;
                Some(leaves(&x, sel, depth + 1)? + leaves(&y, sel, depth + 1)?)
            }
            Operand::Var(_) => None,
            _ => Some(1),
        }
    }
    // rebuild `op(o)` with `o` replaced by each leaf; new selects go to `out`
    fn build(
        o: &Operand,
        mk: &dyn Fn(Operand) -> Rv,
        ty: Ty,
        sel: &[Option<(Operand, Operand, Operand)>],
        f: &mut Function,
        out: &mut Vec<Stmt>,
    ) -> Option<Operand> {
        match o {
            Operand::Var(v) => {
                let (c, x, y) = sel[*v as usize]?;
                let a = build(&x, mk, ty, sel, f, out)?;
                let b = build(&y, mk, ty, sel, f, out)?;
                let rv = select_rv(c, a, b);
                if let Rv::Use(r) = rv {
                    return Some(r);
                }
                let nv = f.new_var(ty);
                out.push(Stmt::Assign(nv, rv));
                Some(Operand::Var(nv))
            }
            k => super::fold_rv(&mk(*k)),
        }
    }
    let mut changed = implied_selects(f, &defs);
    for bi in 0..f.blocks.len() {
        let mut si = 0;
        while si < f.blocks[bi].stmts.len() {
            let Stmt::Assign(v, rv) = &f.blocks[bi].stmts[si] else {
                si += 1;
                continue;
            };
            let v = *v;
            let (src, mk): (Operand, Box<dyn Fn(Operand) -> Rv>) = match rv.clone() {
                Rv::Un(op, s @ Operand::Var(_)) => (s, Box::new(move |x| Rv::Un(op, x))),
                Rv::Bin(op, s @ Operand::Var(_), k @ (Operand::Num(_) | Operand::Bool(_))) => {
                    (s, Box::new(move |x| Rv::Bin(op, x, k)))
                }
                Rv::Bin(op, k @ (Operand::Num(_) | Operand::Bool(_)), s @ Operand::Var(_)) => {
                    (s, Box::new(move |x| Rv::Bin(op, k, x)))
                }
                _ => {
                    si += 1;
                    continue;
                }
            };
            let Operand::Var(sv) = src else { unreachable!() };
            if sel[sv as usize].is_none() || leaves(&src, &sel, 0).is_none_or(|n| n > MAX_LEAVES) {
                si += 1;
                continue;
            }
            let ty = f.ty(v);
            let mut out = vec![];
            let (c, x, y) = sel[sv as usize].unwrap();
            let Some(a) = build(&x, &*mk, ty, &sel, f, &mut out) else {
                si += 1;
                continue;
            };
            let Some(b) = build(&y, &*mk, ty, &sel, f, &mut out) else {
                si += 1;
                continue;
            };
            let n = out.len();
            out.push(Stmt::Assign(v, select_rv(c, a, b)));
            f.blocks[bi].stmts.splice(si..si + 1, out);
            si += n + 1;
            changed = true;
        }
    }
    changed
}

/// `c ? a : b`, simplified for boolean constant arms.
fn select_rv(c: Operand, a: Operand, b: Operand) -> Rv {
    match (a, b) {
        _ if a == b => Rv::Use(a),
        (Operand::Bool(true), Operand::Bool(false)) => Rv::Use(c),
        (Operand::Bool(false), Operand::Bool(true)) => Rv::Un(Un::Not, c),
        _ => match c {
            Operand::Bool(k) => Rv::Use(if k { a } else { b }),
            _ => Rv::Select(c, a, b),
        },
    }
}

/// Single-definition variables: their rvalue and (block, statement) position.
type Defs = Vec<Option<(Rv, usize, usize)>>;

/// A comparison `x op y` (op one of Lt, Le, Eq, Ne), possibly negated, and the position of
/// the comparison itself.
fn cmp_of(o: &Operand, def: &Defs) -> Option<(Bin, Operand, Operand, bool, usize, usize)> {
    let Operand::Var(v) = o else { return None };
    match def[*v as usize].as_ref()? {
        (Rv::Bin(op @ (Bin::Lt | Bin::Le | Bin::Eq | Bin::Ne), x, y), b, i) => Some((*op, *x, *y, false, *b, *i)),
        (Rv::Un(Un::Not, i), ..) => {
            let (op, x, y, n, b, k) = cmp_of(i, def)?;
            Some((op, x, y, !n, b, k))
        }
        _ => None,
    }
}

/// The value of `d` whenever `c` is true, if that follows from the comparisons alone.
fn implied(f: &Function, c: &Operand, d: &Operand, def: &Defs, defs: &[u32]) -> Option<bool> {
    let (cop, cx, cy, cneg, cb, ci) = cmp_of(c, def)?;
    let (dop, dx, dy, dneg, db, di) = cmp_of(d, def)?;
    if cneg || cop == Bin::Ne {
        return None;
    }
    // d's relation as seen from (cx, cy): swapped operands flip the order
    let swapped = if (dx, dy) == (cx, cy) {
        false
    } else if (dx, dy) == (cy, cx) {
        true
    } else {
        return None;
    };
    // both comparisons must see the same values
    let multi: Vec<VarId> =
        [cx, cy].iter().filter_map(|o| o.as_var()).filter(|v| defs[*v as usize] != 1).collect();
    if !multi.is_empty() {
        if cb != db {
            return None;
        }
        let (lo, hi) = (ci.min(di), ci.max(di));
        if f.blocks[cb].stmts[lo..hi].iter().any(|s| s.def().iter().any(|v| multi.contains(v))) {
            return None;
        }
    }
    // x and y are ordinary numbers here (c holds); evaluate d for each relation c allows
    use std::cmp::Ordering;
    let rels: &[Ordering] = match cop {
        Bin::Lt => &[Ordering::Less],
        Bin::Le => &[Ordering::Less, Ordering::Equal],
        Bin::Eq => &[Ordering::Equal],
        _ => return None,
    };
    let eval = |r: Ordering| {
        let r = if swapped { r.reverse() } else { r };
        let v = match dop {
            Bin::Lt => r.is_lt(),
            Bin::Le => r.is_le(),
            Bin::Eq => r.is_eq(),
            _ => r.is_ne(),
        };
        v != dneg
    };
    let first = eval(rels[0]);
    rels.iter().all(|r| eval(*r) == first).then_some(first)
}

/// `c ? false : d` where `c` excludes `d` is `d`; `c ? true : d` where `c` implies `d` is `d`;
/// `c ? d : false` where `c` implies `d` is `c`.
fn implied_selects(f: &mut Function, defs: &[u32]) -> bool {
    let mut def: Defs = vec![None; f.vars.len()];
    for (bi, b) in f.blocks.iter().enumerate() {
        for (si, s) in b.stmts.iter().enumerate() {
            if let Stmt::Assign(v, rv) = s {
                if defs[*v as usize] == 1 {
                    def[*v as usize] = Some((rv.clone(), bi, si));
                }
            }
        }
    }
    let mut edits = vec![];
    for (bi, b) in f.blocks.iter().enumerate() {
        for (si, s) in b.stmts.iter().enumerate() {
            let Stmt::Assign(_, Rv::Select(c, x, y)) = s else { continue };
            let new = match (*x, *y) {
                (Operand::Bool(false), d) if implied(f, c, &d, &def, defs) == Some(false) => d,
                (Operand::Bool(true), d) if implied(f, c, &d, &def, defs) == Some(true) => d,
                (d, Operand::Bool(false)) if implied(f, c, &d, &def, defs) == Some(true) => *c,
                _ => continue,
            };
            edits.push((bi, si, new));
        }
    }
    for (bi, si, new) in &edits {
        if let Stmt::Assign(_, rv) = &mut f.blocks[*bi].stmts[*si] {
            *rv = Rv::Use(*new);
        }
    }
    !edits.is_empty()
}
