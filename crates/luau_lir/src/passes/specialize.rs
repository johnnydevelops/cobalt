//! Interprocedural callback optimization.
//!
//! - Devirtualization: an indirect call through a constant function-table slot becomes a
//!   direct call of the function in that slot (which the inliner can then inline).
//! - Function specialization: a call that passes a constant table slot to a parameter that
//!   the callee calls through (directly or by forwarding it to another such parameter) gets a
//!   clone of the callee with that parameter fixed, so the clone's indirect calls devirtualize.
//!   Recursive calls inside a clone that pass the same constant reuse the clone.

use std::collections::{HashMap, HashSet};

use crate::ir::*;

/// Largest callee (statement count) worth cloning.
const MAX_CLONE_COST: usize = 2000;
/// Total cost of all clones made for one program.
const MAX_TOTAL_COST: usize = 20000;

fn cost(f: &Function) -> usize {
    f.blocks.iter().map(|b| b.stmts.len() + 1).sum()
}

fn operand_ty(f: &Function, o: &Operand) -> Ty {
    match o {
        Operand::Var(v) => f.ty(*v),
        Operand::Num(_) => Ty::Num,
        Operand::Bool(_) => Ty::Bool,
    }
}

/// The function in table slot `k`, if `k` is a valid non-null slot.
fn slot_target(p: &Program, k: f64) -> Option<u32> {
    if k.fract() != 0.0 || k < 1.0 || k >= p.table.len() as f64 {
        return None;
    }
    Some(p.table[k as usize])
}

/// Can `f` call `callee` directly with these arguments/results (same arity and types)?
fn compatible(f: &Function, callee: &Function, dests: &[VarId], args: &[Operand]) -> bool {
    args.len() == callee.params.len()
        && dests.len() <= callee.rets.len()
        && args.iter().zip(&callee.params).all(|(a, p)| operand_ty(f, a) == callee.ty(*p))
        && dests.iter().zip(&callee.rets).all(|(d, t)| f.ty(*d) == *t)
}

/// Turn indirect calls through constant slots into direct calls. Returns the changed functions.
pub fn devirtualize(p: &mut Program) -> HashSet<usize> {
    let mut changed = HashSet::new();
    for fi in 0..p.funcs.len() {
        let mut edits = vec![];
        let f = &p.funcs[fi];
        for (bi, b) in f.blocks.iter().enumerate() {
            for (si, s) in b.stmts.iter().enumerate() {
                if let Stmt::Call { dests, callee: Callee::Indirect(Operand::Num(k)), args } = s {
                    if let Some(t) = slot_target(p, *k) {
                        if compatible(f, &p.funcs[t as usize], dests, args) {
                            edits.push((bi, si, t));
                        }
                    }
                }
            }
        }
        for (bi, si, t) in edits {
            if let Stmt::Call { callee, .. } = &mut p.funcs[fi].blocks[bi].stmts[si] {
                *callee = Callee::Func(t);
                changed.insert(fi);
            }
        }
    }
    changed
}

/// Parameters (function, index) that the function calls through, directly or by passing
/// them on to another such parameter.
fn callback_params(p: &Program) -> HashSet<(u32, usize)> {
    // number of definitions of each var (params count as one)
    let mut out: HashSet<(u32, usize)> = HashSet::new();
    // per function: param var -> index, only for params never reassigned
    let mut pidx: Vec<HashMap<VarId, usize>> = vec![];
    for f in &p.funcs {
        let mut defs: HashMap<VarId, u32> = HashMap::new();
        for b in &f.blocks {
            for s in &b.stmts {
                for d in s.def() {
                    *defs.entry(d).or_default() += 1;
                }
            }
        }
        pidx.push(f.params.iter().enumerate().filter(|(_, v)| !defs.contains_key(v)).map(|(i, v)| (*v, i)).collect());
    }
    // direct uses as an indirect callee; forwarding edges (g, j) -> (f, i)
    let mut fwd: Vec<((u32, usize), (u32, usize))> = vec![];
    for (fi, f) in p.funcs.iter().enumerate() {
        for b in &f.blocks {
            for s in &b.stmts {
                match s {
                    Stmt::Call { callee: Callee::Indirect(Operand::Var(v)), .. } => {
                        if let Some(i) = pidx[fi].get(v) {
                            out.insert((fi as u32, *i));
                        }
                    }
                    Stmt::Call { callee: Callee::Func(g), args, .. } => {
                        for (j, a) in args.iter().enumerate() {
                            if let Operand::Var(v) = a {
                                if let Some(i) = pidx[fi].get(v) {
                                    fwd.push(((*g, j), (fi as u32, *i)));
                                }
                            }
                        }
                    }
                    _ => {}
                }
            }
        }
    }
    loop {
        let mut grew = false;
        for (to, from) in &fwd {
            if out.contains(to) && out.insert(*from) {
                grew = true;
            }
        }
        if !grew {
            return out;
        }
    }
}

/// Can `g` reach itself through direct calls?
fn is_recursive(p: &Program, g: u32) -> bool {
    let mut seen = vec![false; p.funcs.len()];
    let mut stack = vec![g];
    while let Some(f) = stack.pop() {
        for b in &p.funcs[f as usize].blocks {
            for s in &b.stmts {
                if let Stmt::Call { callee: Callee::Func(c), .. } = s {
                    if *c == g {
                        return true;
                    }
                    if !std::mem::replace(&mut seen[*c as usize], true) {
                        stack.push(*c);
                    }
                }
            }
        }
    }
    false
}

fn const_key(o: &Operand) -> Option<(u8, u64)> {
    match o {
        Operand::Num(k) => Some((0, k.to_bits())),
        Operand::Bool(b) => Some((1, *b as u64)),
        Operand::Var(_) => None,
    }
}

pub struct Specializer {
    /// (callee, constant arguments by position) -> clone without those parameters
    memo: HashMap<(u32, Vec<(usize, (u8, u64))>), u32>,
    budget: usize,
}

impl Specializer {
    pub fn new() -> Self {
        Specializer { memo: HashMap::new(), budget: MAX_TOTAL_COST }
    }

    /// Redirect calls passing constant callbacks to specialized clones. All constant arguments
    /// of such a call are bound in the clone (and dropped from the call). Returns the changed
    /// (and newly created) functions.
    pub fn run(&mut self, p: &mut Program) -> HashSet<usize> {
        let cb = callback_params(p);
        let mut recursive: HashMap<u32, bool> = HashMap::new();
        let mut changed = HashSet::new();
        let n = p.funcs.len();
        for fi in 0..n {
            for bi in 0..p.funcs[fi].blocks.len() {
                for si in 0..p.funcs[fi].blocks[bi].stmts.len() {
                    let Stmt::Call { callee: Callee::Func(g), args, .. } = &p.funcs[fi].blocks[bi].stmts[si] else { continue };
                    let g = *g;
                    if args.len() != p.funcs[g as usize].params.len()
                        || !args.iter().enumerate().any(|(j, a)| {
                            matches!(a, Operand::Num(k) if cb.contains(&(g, j)) && slot_target(p, *k).is_some())
                        })
                    {
                        continue;
                    }
                    // other constants are bound too, unless the callee is recursive (where they
                    // could change from call to call and multiply the clones)
                    let rec = *recursive.entry(g).or_insert_with(|| is_recursive(p, g));
                    let bound: Vec<(usize, Operand)> = args
                        .iter()
                        .enumerate()
                        .filter(|(j, a)| const_key(a).is_some() && (!rec || cb.contains(&(g, *j))))
                        .map(|(j, a)| (j, *a))
                        .collect();
                    let key = (g, bound.iter().map(|(j, a)| (*j, const_key(a).unwrap())).collect::<Vec<_>>());
                    let clone = match self.memo.get(&key) {
                        Some(c) => *c,
                        None => {
                            let c = cost(&p.funcs[g as usize]);
                            if c > MAX_CLONE_COST || c > self.budget {
                                continue;
                            }
                            self.budget -= c;
                            let mut nf = p.funcs[g as usize].clone();
                            nf.name = format!("{} (spec)", nf.name);
                            // bound parameters become plain variables set on entry
                            let entry = nf.entry as usize;
                            for (j, a) in bound.iter().rev() {
                                let pv = nf.params.remove(*j);
                                nf.blocks[entry].stmts.insert(0, Stmt::Assign(pv, Rv::Use(*a)));
                            }
                            p.funcs.push(nf);
                            let id = (p.funcs.len() - 1) as u32;
                            self.memo.insert(key, id);
                            changed.insert(id as usize);
                            id
                        }
                    };
                    if let Stmt::Call { callee: Callee::Func(c), args, .. } = &mut p.funcs[fi].blocks[bi].stmts[si] {
                        *c = clone;
                        for (j, _) in bound.iter().rev() {
                            args.remove(*j);
                        }
                        changed.insert(fi);
                    }
                }
            }
        }
        changed
    }
}

/// Devirtualize and specialize to a fixed point (bounded), simplifying changed functions.
pub fn run(p: &mut Program) {
    let mut sp = Specializer::new();
    for _ in 0..8 {
        let mut changed = devirtualize(p);
        changed.extend(sp.run(p));
        if changed.is_empty() {
            break;
        }
        for fi in changed {
            super::simplify(&mut p.funcs[fi]);
        }
    }
}
