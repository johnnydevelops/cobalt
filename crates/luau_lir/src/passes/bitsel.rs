//! Bit select: `(x & m) + ... + (y & ~m)` (the two terms in one sum, or combined with `|` or
//! `^`) becomes `y ^ (m & (x ^ y))`. The masked terms are bit-disjoint, so their sum is their
//! union, and the select form needs one operation fewer (no `bnot`, no combining `+`). Common in
//! hash functions (SHA-1/SHA-2 `Ch`, MD5 `F`), where clang reassociates the sum.

use crate::ir::*;

fn and_ops(rv: &Rv) -> Option<(Operand, Operand)> {
    match rv {
        Rv::Bin(Bin::BAnd, p, q) => Some((*p, *q)),
        _ => None,
    }
}

/// Index of the statement in `stmts` that reads `v` (once), if any.
fn use_at(stmts: &[Stmt], v: VarId) -> Option<usize> {
    stmts.iter().position(|s| s.operands().iter().any(|o| **o == Operand::Var(v)))
}

/// Follow single-use `+` statements upwards from the statement at `i`: the root of the sum.
fn sum_root(stmts: &[Stmt], uses: &[u32], mut i: usize) -> usize {
    loop {
        let Stmt::Assign(t, Rv::Bin(Bin::Add, ..)) = &stmts[i] else { return i };
        if uses[*t as usize] != 1 {
            return i;
        }
        match use_at(stmts, *t) {
            Some(j) if j > i && matches!(stmts[j], Stmt::Assign(_, Rv::Bin(Bin::Add, ..))) => i = j,
            _ => return i,
        }
    }
}

fn defined_in(stmts: &[Stmt], o: &Operand) -> bool {
    match o {
        Operand::Var(v) => stmts.iter().any(|s| s.def().contains(v)),
        _ => false,
    }
}

pub fn run(f: &mut Function) -> bool {
    let mut changed = false;
    for bi in 0..f.blocks.len() {
        'again: loop {
            let defs = super::def_counts(f);
            let uses = super::use_counts(f);
            let stmts = &f.blocks[bi].stmts;
            let single = |v: VarId| defs[v as usize] == 1 && uses[v as usize] == 1;
            for (ib, sb) in stmts.iter().enumerate() {
                let Stmt::Assign(b, rvb) = sb else { continue };
                let Some((r, s)) = and_ops(rvb) else { continue };
                if !single(*b) {
                    continue;
                }
                // b = y & n, n = ~m (defined in this block)
                for (y, n) in [(r, s), (s, r)] {
                    let Operand::Var(nv) = n else { continue };
                    let Some(inn) = stmts.iter().position(|s| s.def().contains(&nv)) else { continue };
                    let Stmt::Assign(_, Rv::Un(Un::BNot, m)) = &stmts[inn] else { continue };
                    let m = *m;
                    for (ia, sa) in stmts.iter().enumerate() {
                        let Stmt::Assign(a, rva) = sa else { continue };
                        let Some((p, q)) = and_ops(rva) else { continue };
                        if *a == *b || !single(*a) {
                            continue;
                        }
                        let x = if p == m {
                            q
                        } else if q == m {
                            p
                        } else {
                            continue;
                        };
                        let pos = ia.max(ib) + 1;
                        // x, y and m still hold the values they had in the original statements
                        if defined_in(&stmts[ia + 1..pos], &x)
                            || defined_in(&stmts[ib + 1..pos], &y)
                            || defined_in(&stmts[ia.min(inn) + 1..pos], &m)
                        {
                            continue;
                        }
                        let (Some(ua), Some(ub)) = (use_at(stmts, *a), use_at(stmts, *b)) else { continue };
                        if ua < pos || ub < pos {
                            continue;
                        }
                        // both terms in one sum (or one `|` / `^` of the two)
                        let same = if ua == ub {
                            matches!(stmts[ua], Stmt::Assign(_, Rv::Bin(Bin::Add | Bin::BOr | Bin::BXor, ..)))
                        } else {
                            matches!(stmts[ua], Stmt::Assign(_, Rv::Bin(Bin::Add, ..)))
                                && matches!(stmts[ub], Stmt::Assign(_, Rv::Bin(Bin::Add, ..)))
                                && sum_root(stmts, &uses, ua) == sum_root(stmts, &uses, ub)
                        };
                        if !same {
                            continue;
                        }
                        let (a, b) = (*a, *b);
                        let nv0 = f.vars.len() as VarId;
                        for _ in 0..3 {
                            f.vars.push(VarInfo { ty: Ty::Num, name: None, range: Some((0.0, 4294967295.0)) });
                        }
                        let (t1, t2, c) = (nv0, nv0 + 1, nv0 + 2);
                        let st = &mut f.blocks[bi].stmts;
                        let replace = |s: &mut Stmt, from: VarId, to: Operand| {
                            for o in s.operands_mut() {
                                if *o == Operand::Var(from) {
                                    *o = to;
                                }
                            }
                        };
                        if ua == ub && !matches!(st[ua], Stmt::Assign(_, Rv::Bin(Bin::Add, ..))) {
                            // `a | b` / `a ^ b` is the select itself
                            let Stmt::Assign(t, _) = st[ua] else { unreachable!() };
                            st[ua] = Stmt::Assign(t, Rv::Use(Operand::Var(c)));
                        } else {
                            replace(&mut st[ua], a, Operand::Var(c));
                            replace(&mut st[ub], b, Operand::Num(0.0));
                        }
                        st.splice(
                            pos..pos,
                            [
                                Stmt::Assign(t1, Rv::Bin(Bin::BXor, x, y)),
                                Stmt::Assign(t2, Rv::Bin(Bin::BAnd, m, Operand::Var(t1))),
                                Stmt::Assign(c, Rv::Bin(Bin::BXor, y, Operand::Var(t2))),
                            ],
                        );
                        changed = true;
                        continue 'again;
                    }
                }
            }
            break;
        }
    }
    changed
}
