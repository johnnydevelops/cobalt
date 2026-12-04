//! Offset coalescing of loop induction variables.
//!
//! A loop that advances a pointer and still needs the previous value,
//!
//! ```text
//! loop: n = p + 4; x = load(n); br x < k, latch, exit
//! latch: p = n; goto loop
//! exit: ... p ...
//! ```
//!
//! keeps `p` and `n` live at the same time, so they become two Luau locals and every
//! iteration pays a copy (a 16-byte `TValue` move right after the 8-byte store of `n`).
//! Where `n == p + c` is known to hold, uses of `p` are rewritten to `n - c`; `p` then dies at
//! `n`'s definition and register coloring puts both in one local: `r = r + 4`.

use super::{def_counts, enabled};
use crate::ir::*;

pub fn run(f: &mut Function) -> bool {
    if !enabled("offset") {
        return false;
    }
    let defs = def_counts(f);
    // candidates: `n = p + c` (n single-def) with a copy `p = n` somewhere (a loop latch)
    let mut copies = std::collections::HashSet::new();
    let mut addr_vars = std::collections::HashSet::new();
    for b in &f.blocks {
        for s in &b.stmts {
            match s {
                Stmt::Assign(p, Rv::Use(Operand::Var(n))) => {
                    copies.insert((*p, *n));
                }
                Stmt::Assign(_, Rv::Load { addr: Operand::Var(a), .. }) | Stmt::Store { addr: Operand::Var(a), .. } => {
                    addr_vars.insert(*a);
                }
                _ => {}
            }
        }
    }
    let mut cands = vec![];
    for b in &f.blocks {
        for s in &b.stmts {
            let (n, p, c) = match s {
                Stmt::Assign(n, Rv::Bin(Bin::Add, Operand::Var(p), Operand::Num(c))) => (*n, *p, *c),
                Stmt::Assign(n, Rv::Bin(Bin::Sub, Operand::Var(p), Operand::Num(c))) => (*n, *p, -*c),
                _ => continue,
            };
            // `n - c` must give back `p` exactly: integers (an address, or a ranged var) and a
            // small integer offset
            let integral = addr_vars.contains(&n) || f.vars[p as usize].range.is_some() || f.vars[n as usize].range.is_some();
            if n != p
                && defs[n as usize] == 1
                && copies.contains(&(p, n))
                && integral
                && c.fract() == 0.0
                && c.abs() <= 65536.0
                && f.ty(p) == Ty::Num
            {
                cands.push((n, p, c));
            }
        }
    }
    let mut changed = false;
    for (n, p, c) in cands {
        changed |= rewrite(f, n, p, c);
    }
    changed
}

/// Does statement `s` establish (`Some(true)`), kill (`Some(false)`) or keep the fact `n == p + c`?
fn effect(s: &Stmt, n: VarId, p: VarId, c: f64) -> Option<bool> {
    if let Stmt::Assign(d, Rv::Bin(op, Operand::Var(x), Operand::Num(k))) = s {
        let k = if *op == Bin::Sub { -*k } else { *k };
        if *d == n && *x == p && matches!(op, Bin::Add | Bin::Sub) && k == c {
            return Some(true);
        }
    }
    let d = s.def();
    if d.contains(&n) || d.contains(&p) { Some(false) } else { None }
}

fn rewrite(f: &mut Function, n: VarId, p: VarId, c: f64) -> bool {
    let nb = f.blocks.len();
    let mut preds: Vec<Vec<usize>> = vec![vec![]; nb];
    for (b, blk) in f.blocks.iter().enumerate() {
        for s in blk.term.successors() {
            preds[s as usize].push(b);
        }
    }
    // must-dataflow: the fact holds at block entry when it holds at the end of every predecessor
    let out_of = |blk: &Block, inn: bool| blk.stmts.iter().fold(inn, |st, s| effect(s, n, p, c).unwrap_or(st));
    let mut inn = vec![true; nb];
    inn[f.entry as usize] = false;
    let mut out: Vec<bool> = (0..nb).map(|b| out_of(&f.blocks[b], inn[b])).collect();
    let mut changed = true;
    while changed {
        changed = false;
        for b in 0..nb {
            let i = b as BlockId != f.entry && preds[b].iter().all(|q| out[*q]);
            if i != inn[b] {
                inn[b] = i;
                changed = true;
            }
            let o = out_of(&f.blocks[b], i);
            if o != out[b] {
                out[b] = o;
                changed = true;
            }
        }
    }
    // only reachable blocks (unreachable ones keep the optimistic `true`)
    let mut reach = vec![false; nb];
    let mut stack = vec![f.entry as usize];
    while let Some(b) = stack.pop() {
        if !std::mem::replace(&mut reach[b], true) {
            stack.extend(f.blocks[b].term.successors().into_iter().map(|s| s as usize));
        }
    }
    let range = f.vars[p as usize].range;
    let mut any = false;
    for b in 0..nb {
        if !reach[b] {
            continue;
        }
        let mut st = inn[b];
        let stmts = std::mem::take(&mut f.blocks[b].stmts);
        let mut new = Vec::with_capacity(stmts.len());
        for mut s in stmts {
            let e = effect(&s, n, p, c);
            if st && e != Some(true) && s.operands().contains(&&Operand::Var(p)) {
                let t = f.new_var(Ty::Num);
                f.vars[t as usize].range = range;
                new.push(Stmt::Assign(t, Rv::Bin(Bin::Add, Operand::Var(n), Operand::Num(-c))));
                for o in s.operands_mut() {
                    if *o == Operand::Var(p) {
                        *o = Operand::Var(t);
                    }
                }
                any = true;
            }
            st = e.unwrap_or(st);
            new.push(s);
        }
        let mut term = std::mem::replace(&mut f.blocks[b].term, Term::Unreachable);
        if st && term.operands_mut().iter().any(|o| **o == Operand::Var(p)) {
            let t = f.new_var(Ty::Num);
            f.vars[t as usize].range = range;
            new.push(Stmt::Assign(t, Rv::Bin(Bin::Add, Operand::Var(n), Operand::Num(-c))));
            for o in term.operands_mut() {
                if *o == Operand::Var(p) {
                    *o = Operand::Var(t);
                }
            }
            any = true;
        }
        f.blocks[b].term = term;
        f.blocks[b].stmts = new;
    }
    any
}
