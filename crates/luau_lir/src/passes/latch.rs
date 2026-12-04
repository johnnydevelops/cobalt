//! Latch copy hoisting.
//!
//! Rotated loops end in `B: ...; br c, exit, latch` where the latch only holds the phi copies
//! for the back edge (`latch: x = y; ...; goto header`). Emitted as is, the copies form their
//! own Luau block after `if c then <exit> break end`, which splits the loop body into two
//! basic blocks for the native code generator (values are written back to the VM stack at the
//! boundary). Hoisting the copies above the branch keeps the body in one block; the exit block
//! (which must have `B` as its only predecessor) is rewritten to read the old values from the
//! variables that hold them after the copies.

use std::collections::{BTreeSet, HashMap};

use crate::ir::*;
use crate::structure::Cfg;

/// Variables live on entry to each block.
fn live_in(f: &Function) -> Vec<BTreeSet<VarId>> {
    let nb = f.blocks.len();
    let info: Vec<(BTreeSet<VarId>, BTreeSet<VarId>)> = f
        .blocks
        .iter()
        .map(|b| {
            let (mut ue, mut defs) = (BTreeSet::new(), BTreeSet::new());
            for s in &b.stmts {
                for o in s.operands() {
                    if let Operand::Var(v) = o {
                        if !defs.contains(v) {
                            ue.insert(*v);
                        }
                    }
                }
                defs.extend(s.def());
            }
            let mut t = b.term.clone();
            for o in t.operands_mut() {
                if let Operand::Var(v) = o {
                    if !defs.contains(v) {
                        ue.insert(*v);
                    }
                }
            }
            (ue, defs)
        })
        .collect();
    let mut live: Vec<BTreeSet<VarId>> = vec![BTreeSet::new(); nb];
    let mut changed = true;
    while changed {
        changed = false;
        for b in (0..nb).rev() {
            let mut inn = BTreeSet::new();
            for s in f.blocks[b].term.successors() {
                inn.extend(live[s as usize].iter().copied());
            }
            for d in &info[b].1 {
                inn.remove(d);
            }
            inn.extend(info[b].0.iter().copied());
            if inn != live[b] {
                live[b] = inn;
                changed = true;
            }
        }
    }
    live
}

/// Rewrite the exit block's reads of `subst` keys (vars clobbered by the hoisted copies) to the
/// vars now holding their old values. Returns `None` if that is not possible: a substitute is
/// redefined while in use, or a clobbered var (not redefined in the block) is live out of it.
fn rewrite_exit(
    block: &Block,
    mut subst: HashMap<VarId, VarId>,
    mut clobbered: BTreeSet<VarId>,
    live_out: &BTreeSet<VarId>,
) -> Option<Block> {
    let mut b = block.clone();
    for s in &mut b.stmts {
        for o in s.operands_mut() {
            if let Operand::Var(v) = o {
                if let Some(w) = subst.get(v) {
                    *v = *w;
                }
            }
        }
        for d in s.def() {
            subst.remove(&d);
            clobbered.remove(&d);
            // a substitute is overwritten while still standing in for an old value
            if subst.values().any(|w| *w == d) {
                return None;
            }
        }
    }
    for o in b.term.operands_mut() {
        if let Operand::Var(v) = o {
            if let Some(w) = subst.get(v) {
                *v = *w;
            }
        }
    }
    // vars still holding hoisted-copy values must be dead past the exit block
    if clobbered.iter().any(|d| live_out.contains(d)) {
        return None;
    }
    Some(b)
}

/// The statements computing the branch condition `cv` (pure, single-def, used only within the
/// chain), to be moved below the copies with their outside operands rewritten by `new_op`.
/// Returns their indices (ascending) and rewritten forms.
fn sink_cond(
    bs: &[Stmt],
    cv: VarId,
    defs: &[u32],
    uses: &[u32],
    copied: &HashMap<VarId, Operand>,
    new_op: &dyn Fn(&Operand) -> Option<Operand>,
) -> Option<(Vec<usize>, Vec<Stmt>)> {
    let def_at = |v: VarId| bs.iter().rposition(|s| s.def().contains(&v));
    let mut chain: BTreeSet<usize> = BTreeSet::new();
    let mut work = vec![cv];
    while let Some(v) = work.pop() {
        let k = def_at(v)?;
        if !matches!(bs[k], Stmt::Assign(..)) || defs[v as usize] != 1 || copied.contains_key(&v) || !chain.insert(k) {
            return None;
        }
        for o in bs[k].operands() {
            if let Operand::Var(u) = o {
                // operands computed in this block only for the condition join the chain
                if let Some(ku) = def_at(*u) {
                    if ku < k && defs[*u as usize] == 1 && !copied.contains_key(u) && !work.contains(u) {
                        let in_chain_uses: u32 = bs
                            .iter()
                            .map(|s| s.operands().iter().filter(|o| ***o == Operand::Var(*u)).count() as u32)
                            .sum();
                        if in_chain_uses == uses[*u as usize] && !chain.contains(&ku) {
                            work.push(*u);
                        }
                    }
                }
            }
        }
    }
    if uses[cv as usize] != 1 {
        return None;
    }
    // every chain var is used only by later chain statements (or the branch, for cv)
    let chain_defs: BTreeSet<VarId> = chain.iter().flat_map(|&k| bs[k].def()).collect();
    for (k, s) in bs.iter().enumerate() {
        if !chain.contains(&k) && s.operands().iter().any(|o| matches!(o, Operand::Var(u) if chain_defs.contains(u))) {
            return None;
        }
    }
    // loads stay ordered with the stores and calls they would move past
    let first = *chain.first()?;
    let effects_after = bs[first..].iter().enumerate().any(|(i, s)| !chain.contains(&(first + i)) && s.has_side_effects());
    if effects_after && chain.iter().any(|&k| matches!(bs[k], Stmt::Assign(_, Rv::Load { .. }))) {
        return None;
    }
    let mut out = vec![];
    for &k in &chain {
        // outside operands must not change between the statement and the end of the block
        let later_defs: BTreeSet<VarId> =
            bs[k + 1..].iter().enumerate().filter(|(i, _)| !chain.contains(&(k + 1 + i))).flat_map(|(_, s)| s.def()).collect();
        let mut st = bs[k].clone();
        for o in st.operands_mut() {
            if let Operand::Var(u) = o {
                if chain_defs.contains(u) {
                    continue;
                }
                if later_defs.contains(u) {
                    return None;
                }
            }
            *o = new_op(o)?;
        }
        out.push(st);
    }
    Some((chain.into_iter().collect(), out))
}

pub fn run(f: &mut Function) -> bool {
    let cfg = Cfg::new(f);
    let loops = super::loops::natural_loops(f, &cfg);
    let mut defs = super::def_counts(f);
    let mut uses = super::use_counts(f);
    let mut live_slot: Option<Vec<BTreeSet<VarId>>> = None;
    let mut changed = false;
    for &l in &cfg.rpo.clone() {
        let lb = &f.blocks[l as usize];
        let Term::Goto(h) = lb.term else { continue };
        if lb.stmts.is_empty() || !lb.stmts.iter().all(|s| matches!(s, Stmt::Assign(_, Rv::Use(_)))) {
            continue;
        }
        // back edge into a loop header
        if !cfg.dominates(h, l) || cfg.preds[l as usize].len() != 1 {
            continue;
        }
        let b = cfg.preds[l as usize][0];
        let Term::Br(c, t1, t2) = f.blocks[b as usize].term.clone() else { continue };
        let x = if t1 == l { t2 } else { t1 };
        // x: a loop exit entered only from b
        if x == l || x == b || cfg.preds[x as usize] != [b] || loops.iter().any(|(hh, body)| *hh == h && body.contains(&x)) {
            continue;
        }
        // symbolic execution of the copies: final value of each var in terms of old values
        let mut val: HashMap<VarId, Operand> = HashMap::new();
        for s in &lb.stmts {
            let Stmt::Assign(d, Rv::Use(op)) = s else { unreachable!() };
            let v = match op {
                Operand::Var(y) => val.get(y).cloned().unwrap_or(Operand::Var(*y)),
                o => o.clone(),
            };
            val.insert(*d, v);
        }
        let clobbered: BTreeSet<VarId> = val.iter().filter(|(d, v)| **v != Operand::Var(**d)).map(|(d, _)| *d).collect();
        if clobbered.is_empty() {
            continue;
        }
        // where the old value of `u` can be read after the copies: preferably a copy of it (so
        // `u` itself dies at the copy and the register allocator can merge the two), else `u`
        // if it is untouched
        let holder = |u: VarId| -> Option<VarId> {
            let w = val.iter().filter(|(w, v)| **v == Operand::Var(u) && **w != u).map(|(w, _)| *w).min();
            w.or((!clobbered.contains(&u)).then_some(u))
        };
        let live = live_slot.get_or_insert_with(|| live_in(f));
        let mut subst = HashMap::new();
        let mut ok = true;
        for &u in &live[x as usize] {
            match holder(u) {
                Some(w) if w != u => {
                    subst.insert(u, w);
                }
                Some(_) => {}
                None => ok = false,
            }
        }
        if !ok {
            continue;
        }
        let new_op = |o: &Operand| -> Option<Operand> {
            match o {
                Operand::Var(u) => holder(*u).map(Operand::Var),
                o => Some(o.clone()),
            }
        };
        let Some(new_c) = new_op(&c) else { continue };
        // the condition's computation moves below the copies too when the branch is its only
        // use, so the values it reads need not outlive the copies
        let sunk = match c {
            Operand::Var(cv) if !val.contains_key(&cv) => sink_cond(&f.blocks[b as usize].stmts, cv, &defs, &uses, &val, &new_op),
            _ => None,
        };
        let c = if sunk.is_some() { c.clone() } else { new_c };
        let mut live_out = BTreeSet::new();
        for s in f.blocks[x as usize].term.successors() {
            live_out.extend(live[s as usize].iter().copied());
        }
        // a copy source still needed after the exit block keeps its own register next to the
        // copy's, turning a copy the register allocator would merge into a real move
        if val.values().any(|v| matches!(v, Operand::Var(u) if live_out.contains(u))) {
            continue;
        }
        let Some(nx) = rewrite_exit(&f.blocks[x as usize], subst, clobbered.clone(), &live_out) else { continue };
        f.blocks[x as usize] = nx;
        let copies = std::mem::take(&mut f.blocks[l as usize].stmts);
        let bb = &mut f.blocks[b as usize];
        let sunk = match sunk {
            Some((idx, sts)) => {
                for k in idx.into_iter().rev() {
                    bb.stmts.remove(k);
                }
                sts
            }
            None => vec![],
        };
        bb.stmts.extend(copies);
        bb.stmts.extend(sunk);
        bb.term = Term::Br(c, t1, t2);
        changed = true;
        // liveness changed; recompute lazily for the next candidate
        live_slot = None;
        defs = super::def_counts(f);
        uses = super::use_counts(f);
    }
    changed
}
