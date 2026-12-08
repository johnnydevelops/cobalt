//! Unwinding and rewinding the call stack (what `fork` needs, as Asyncify does for wasm).
//!
//! A Luau coroutine cannot be copied, so a program that forks takes its call stack apart
//! instead: `rt_uw_unwind` starts an unwind, and every function on the way up saves its live
//! variables and returns at once, up to `rt_uw_call` (the root), which keeps the saved frames.
//! Rewinding calls the root's function again with the frames: each function on the way down
//! restores its variables and goes straight to the call it was in, until `rt_uw_unwind`
//! returns (the value the rewind gives). The frames can be rewound more than once, on other
//! coroutines too: a forked child is one more rewind, on a thread of its own.
//!
//! Only functions that may be on the stack when `rt_uw_unwind` runs are changed: those that
//! call it, and their callers, transitively. An indirect call may reach any function whose
//! address is taken, so once one of those may unwind, every indirect call does. The program
//! can limit which functions take part (`Function::unwind`): code outside them (a kernel,
//! say) is never on the stack between a root and the unwind.
//!
//! In a function that takes part, each call that may unwind ends its block, followed by a
//! check of `UWS` (1 while unwinding): the unwinding path saves the variables live after the
//! call (`rt_uw_save(site, ...)`) and returns. A new entry block checks for a rewind
//! (`UWS == 2`): it reads the site (`rt_uw_site`), restores that site's variables
//! (`rt_uw_load`) and jumps to the call. Jumps into loops make the CFG irreducible; the
//! reducibility pass gives such loops a dispatcher.

use std::collections::HashMap;

use crate::ir::*;

pub fn is_unwind(name: &str) -> bool {
    name == "rt_uw_unwind" || name == "luau::rt_uw_unwind"
}

/// The most values one rt_uw_save, rt_uw_add or rt_uw_part call moves.
const UW_PART: usize = 32;
/// The `pcall` glue that runs calls in functions that call setjmp: `(slot, args...)`.

fn is_pcall_glue(name: &str) -> bool {
    name.contains("pcall(FN[f]")
}

enum Target {
    Func(u32),
    Indirect,
    Unwind,
    Other,
}

fn target(table: &[u32], s: &Stmt) -> Target {
    match s {
        Stmt::Call { callee: Callee::Func(g), .. } => Target::Func(*g),
        Stmt::Call { callee: Callee::Indirect(_), .. } => Target::Indirect,
        Stmt::Call { callee: Callee::Extern(n), args, .. } if is_unwind(n) => {
            let _ = args;
            Target::Unwind
        }
        Stmt::Call { callee: Callee::Extern(n), args, .. } if is_pcall_glue(n) => match args.first() {
            Some(Operand::Num(s)) => match table.get(*s as usize) {
                Some(g) => Target::Func(*g),
                None => Target::Other,
            },
            _ => Target::Indirect,
        },
        _ => Target::Other,
    }
}

/// Returns how many functions were changed.
pub fn run(p: &mut Program) -> usize {
    let n = p.funcs.len();
    let has_unwind: Vec<bool> = crate::par_map(&p.funcs, |f| {
        f.blocks.iter().any(|b| b.stmts.iter().any(|s| matches!(s, Stmt::Call { callee: Callee::Extern(n), .. } if is_unwind(n))))
    });
    if !has_unwind.iter().any(|x| *x) {
        return 0;
    }
    // callers of each function, and functions that make indirect calls (among those that
    // take part)
    let table = p.table.clone();
    let edges: Vec<(Vec<u32>, bool)> = crate::par_map(&p.funcs, |f| {
        let mut callees = vec![];
        let mut indirect = false;
        if !f.unwind {
            return (callees, indirect);
        }
        for b in &f.blocks {
            for s in &b.stmts {
                match target(&table, s) {
                    Target::Func(g) => callees.push(g),
                    Target::Indirect => indirect = true,
                    _ => {}
                }
            }
        }
        callees.sort_unstable();
        callees.dedup();
        (callees, indirect)
    });
    let mut callers: Vec<Vec<u32>> = vec![vec![]; n];
    let mut ind_callers = vec![];
    for (f, (callees, ind)) in edges.iter().enumerate() {
        for g in callees {
            callers[*g as usize].push(f as u32);
        }
        if *ind {
            ind_callers.push(f as u32);
        }
    }
    let mut addr_taken = vec![false; n];
    for (slot, g) in table.iter().enumerate() {
        if slot > 0 {
            addr_taken[*g as usize] = true;
        }
    }
    let mut in_u = has_unwind.clone();
    let mut queue: Vec<u32> = (0..n as u32).filter(|f| in_u[*f as usize]).collect();
    let mut any_ind = false;
    while let Some(g) = queue.pop() {
        for f in &callers[g as usize] {
            if !in_u[*f as usize] {
                in_u[*f as usize] = true;
                queue.push(*f);
            }
        }
        if addr_taken[g as usize] && !any_ind {
            any_ind = true;
            for f in &ind_callers {
                if !in_u[*f as usize] {
                    in_u[*f as usize] = true;
                    queue.push(*f);
                }
            }
        }
    }
    let count = in_u.iter().filter(|x| **x).count();
    let in_u_ref = &in_u;
    crate::par_each(&mut p.funcs.iter_mut().enumerate().collect::<Vec<_>>(), |(i, f)| {
        if in_u_ref[*i] {
            transform(f, &table, in_u_ref, any_ind);
        }
    });
    count
}

struct Bits {
    words: usize,
    v: Vec<u64>,
}

impl Bits {
    fn new(blocks: usize, vars: usize) -> Bits {
        let words = vars.div_ceil(64).max(1);
        Bits { words, v: vec![0; blocks * words] }
    }
    fn row(&self, b: usize) -> &[u64] {
        &self.v[b * self.words..(b + 1) * self.words]
    }
    fn row_mut(&mut self, b: usize) -> &mut [u64] {
        &mut self.v[b * self.words..(b + 1) * self.words]
    }
}

fn set(r: &mut [u64], v: VarId) {
    r[v as usize / 64] |= 1 << (v % 64);
}
fn clear(r: &mut [u64], v: VarId) {
    r[v as usize / 64] &= !(1 << (v % 64));
}
fn vars_of(r: &[u64]) -> Vec<VarId> {
    let mut out = vec![];
    for (w, x) in r.iter().enumerate() {
        let mut x = *x;
        while x != 0 {
            let t = x.trailing_zeros();
            out.push((w * 64) as VarId + t);
            x &= x - 1;
        }
    }
    out
}

fn term_uses(t: &Term) -> Vec<VarId> {
    let mut t = t.clone();
    t.operands_mut().into_iter().filter_map(|o| o.as_var()).collect()
}

/// Live variables after each statement of each block: `after[b][i]`, for the statements
/// `want(b, i)` selects.
fn live_after(f: &Function, want: impl Fn(usize, usize) -> bool) -> HashMap<(usize, usize), Vec<VarId>> {
    let nb = f.blocks.len();
    let nv = f.vars.len();
    let mut gens = Bits::new(nb, nv);
    let mut kill = Bits::new(nb, nv);
    for (b, blk) in f.blocks.iter().enumerate() {
        // backwards: a use before a def in the block is upward exposed
        let mut g = vec![0u64; gens.words];
        let mut k = vec![0u64; gens.words];
        for v in term_uses(&blk.term) {
            set(&mut g, v);
        }
        for s in blk.stmts.iter().rev() {
            for d in s.def() {
                clear(&mut g, d);
                set(&mut k, d);
            }
            for o in s.operands() {
                if let Operand::Var(v) = o {
                    set(&mut g, *v);
                }
            }
        }
        gens.row_mut(b).copy_from_slice(&g);
        kill.row_mut(b).copy_from_slice(&k);
    }
    let succs: Vec<Vec<BlockId>> = f.blocks.iter().map(|b| b.term.successors()).collect();
    let mut live_in = Bits::new(nb, nv);
    let mut live_out = Bits::new(nb, nv);
    let words = live_in.words;
    loop {
        let mut changed = false;
        for b in (0..nb).rev() {
            let mut out = vec![0u64; words];
            for s in &succs[b] {
                for (o, x) in out.iter_mut().zip(live_in.row(*s as usize)) {
                    *o |= *x;
                }
            }
            let mut inn = vec![0u64; words];
            for w in 0..words {
                inn[w] = gens.row(b)[w] | (out[w] & !kill.row(b)[w]);
            }
            if inn.as_slice() != live_in.row(b) {
                live_in.row_mut(b).copy_from_slice(&inn);
                changed = true;
            }
            live_out.row_mut(b).copy_from_slice(&out);
        }
        if !changed {
            break;
        }
    }
    let mut res = HashMap::new();
    for (b, blk) in f.blocks.iter().enumerate() {
        if !(0..blk.stmts.len()).any(|i| want(b, i)) {
            continue;
        }
        let mut live = live_out.row(b).to_vec();
        for v in term_uses(&blk.term) {
            set(&mut live, v);
        }
        for (i, s) in blk.stmts.iter().enumerate().rev() {
            if want(b, i) {
                res.insert((b, i), vars_of(&live));
            }
            for d in s.def() {
                clear(&mut live, d);
            }
            for o in s.operands() {
                if let Operand::Var(v) = o {
                    set(&mut live, *v);
                }
            }
        }
    }
    res
}

fn transform(f: &mut Function, table: &[u32], in_u: &[bool], any_ind: bool) {
    let is_site = |s: &Stmt| match target(table, s) {
        Target::Unwind => true,
        Target::Func(g) => in_u[g as usize],
        Target::Indirect => any_ind,
        Target::Other => false,
    };
    let sites: Vec<Vec<bool>> = f.blocks.iter().map(|b| b.stmts.iter().map(&is_site).collect()).collect();
    let live = live_after(f, |b, i| sites[b][i]);
    let defaults: Vec<Operand> = f.rets.iter().map(|t| if *t == Ty::Bool { Operand::Bool(false) } else { Operand::Num(0.0) }).collect();
    // (site number, call block, variables to keep)
    let mut found: Vec<(u32, BlockId, Vec<VarId>)> = vec![];
    for b in 0..f.blocks.len() {
        if !sites[b].iter().any(|x| *x) {
            continue;
        }
        let stmts = std::mem::take(&mut f.blocks[b].stmts);
        let term = std::mem::replace(&mut f.blocks[b].term, Term::Unreachable);
        let mut cur = b as BlockId;
        let mut pending: Vec<Stmt> = vec![];
        for (i, s) in stmts.into_iter().enumerate() {
            if !sites[b][i] {
                pending.push(s);
                continue;
            }
            let call = f.new_block();
            f.blocks[cur as usize].stmts = std::mem::take(&mut pending);
            f.blocks[cur as usize].term = Term::Goto(call);
            // what the function needs after the call, and the function it calls (which a
            // rewind calls again)
            let dests = s.def();
            let mut keep: Vec<VarId> = live[&(b, i)].iter().copied().filter(|v| !dests.contains(v)).collect();
            let callee_var = match &s {
                Stmt::Call { callee: Callee::Indirect(Operand::Var(v)), .. } => Some(*v),
                Stmt::Call { callee: Callee::Extern(n), args, .. } if is_pcall_glue(n) => args.first().and_then(|a| a.as_var()),
                _ => None,
            };
            if let Some(v) = callee_var {
                if !keep.contains(&v) {
                    keep.push(v);
                }
            }
            let k = found.len() as u32 + 1;
            let flag = f.new_var(Ty::Bool);
            let next = f.new_block();
            let save = f.new_block();
            // (in parts of UW_PART values: a call's arguments take registers, beside the
            // function's own, and Luau has 255)
            for (pi, part) in keep.chunks(UW_PART).enumerate() {
                let mut args = if pi == 0 { vec![Operand::Num(k as f64)] } else { vec![] };
                args.extend(part.iter().map(|v| Operand::Var(*v)));
                let name = if pi == 0 { "rt_uw_save" } else { "rt_uw_add" };
                f.blocks[save as usize].stmts.push(Stmt::Call { dests: vec![], callee: Callee::Extern(name.into()), args });
            }
            if keep.is_empty() {
                let args = vec![Operand::Num(k as f64)];
                f.blocks[save as usize].stmts.push(Stmt::Call { dests: vec![], callee: Callee::Extern("rt_uw_save".into()), args });
            }
            f.blocks[save as usize].term = Term::Return(defaults.clone());
            f.blocks[call as usize].stmts.push(s);
            f.blocks[call as usize].stmts.push(Stmt::Assign(flag, Rv::Builtin("uw_state", vec![Operand::Num(1.0)])));
            f.blocks[call as usize].term = Term::Br(Operand::Var(flag), save, next);
            found.push((k, call, keep));
            cur = next;
        }
        f.blocks[cur as usize].stmts = pending;
        f.blocks[cur as usize].term = term;
    }
    if found.is_empty() {
        return;
    }
    // the rewind entry
    let old_entry = f.entry;
    let entry = f.new_block();
    let resume = f.new_block();
    let rw = f.new_var(Ty::Bool);
    f.blocks[entry as usize].stmts.push(Stmt::Assign(rw, Rv::Builtin("uw_state", vec![Operand::Num(2.0)])));
    f.blocks[entry as usize].term = Term::Br(Operand::Var(rw), resume, old_entry);
    let site = f.new_var(Ty::Num);
    f.blocks[resume as usize].stmts.push(Stmt::Call { dests: vec![site], callee: Callee::Extern("rt_uw_site".into()), args: vec![] });
    let mut cases = vec![];
    for (k, call, keep) in &found {
        let load = f.new_block();
        if keep.len() <= UW_PART {
            f.blocks[load as usize].stmts.push(Stmt::Call { dests: keep.clone(), callee: Callee::Extern("rt_uw_load".into()), args: vec![] });
        } else {
            for (pi, part) in keep.chunks(UW_PART).enumerate() {
                let args = vec![Operand::Num((pi * UW_PART) as f64), Operand::Num(part.len() as f64)];
                f.blocks[load as usize].stmts.push(Stmt::Call { dests: part.to_vec(), callee: Callee::Extern("rt_uw_part".into()), args });
            }
            f.blocks[load as usize].stmts.push(Stmt::Call { dests: vec![], callee: Callee::Extern("rt_uw_pop".into()), args: vec![] });
        }
        f.blocks[load as usize].term = Term::Goto(*call);
        cases.push((*k as f64, load));
    }
    let default = cases[0].1;
    f.blocks[resume as usize].term = if cases.len() == 1 { Term::Goto(default) } else { Term::Switch(Operand::Var(site), cases[1..].to_vec(), default) };
    f.entry = entry;
}
