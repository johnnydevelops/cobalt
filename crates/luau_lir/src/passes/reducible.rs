//! Make a CFG reducible. C allows control flow that enters a loop at more than one block
//! (`goto` into a loop body, setjmp continuations): such a strongly connected region gets a
//! dispatcher block. Every edge into one of its entry blocks stores the entry's number in a
//! label variable and jumps to the dispatcher, which switches on the label. The dispatcher is
//! then the region's only entry, and the structurer can turn it into an ordinary loop.

use crate::ir::*;
use crate::structure::Cfg;

/// Returns true if the function was changed.
pub fn make_reducible(f: &mut Function) -> bool {
    let mut changed = false;
    // each round gives one irreducible region a single entry
    for _ in 0..1000 {
        let cfg = Cfg::new(f);
        let mut bad = None;
        'find: for &b in &cfg.rpo {
            for &p in &cfg.preds[b as usize] {
                if cfg.rpo_index[p as usize] >= cfg.rpo_index[b as usize] && !cfg.dominates(b, p) {
                    bad = Some(b);
                    break 'find;
                }
            }
        }
        let Some(h) = bad else { return changed };
        changed = true;
        let n = f.blocks.len();
        // the strongly connected region containing h; when it has a single entry (an outer,
        // well-formed loop), drop that entry and look at the region inside it
        let mut allowed: Vec<bool> = (0..n).map(|i| cfg.rpo_index[i] != usize::MAX).collect();
        let entries = loop {
            let mut fwd = vec![false; n];
            let mut stack = vec![h];
            while let Some(b) = stack.pop() {
                if !allowed[b as usize] || std::mem::replace(&mut fwd[b as usize], true) {
                    continue;
                }
                stack.extend(f.blocks[b as usize].term.successors());
            }
            let mut bwd = vec![false; n];
            let mut stack = vec![h];
            while let Some(b) = stack.pop() {
                if !allowed[b as usize] || std::mem::replace(&mut bwd[b as usize], true) {
                    continue;
                }
                stack.extend(cfg.preds[b as usize].iter().copied());
            }
            let in_scc: Vec<bool> = (0..n).map(|i| fwd[i] && bwd[i]).collect();
            let mut entries: Vec<BlockId> = vec![];
            for &b in &cfg.rpo {
                if in_scc[b as usize] && (b == f.entry || cfg.preds[b as usize].iter().any(|p| !in_scc[*p as usize])) {
                    entries.push(b);
                }
            }
            if entries.len() >= 2 {
                break entries;
            }
            match entries.first() {
                Some(&e) if e != h => allowed[e as usize] = false,
                _ => return changed,
            }
        };
        let label = f.new_var(Ty::Num);
        let disp = f.new_block();
        let idx = |b: BlockId| entries.iter().position(|e| *e == b);
        // redirect every edge into an entry through a setter block
        let reachable: Vec<BlockId> = cfg.rpo.clone();
        for b in reachable {
            let succ = f.blocks[b as usize].term.successors();
            let mut setters: Vec<(BlockId, BlockId)> = vec![];
            for s in succ {
                if let Some(k) = idx(s) {
                    if !setters.iter().any(|(t, _)| *t == s) {
                        let sb = f.new_block();
                        f.blocks[sb as usize].stmts.push(Stmt::Assign(label, Rv::Use(Operand::Num(k as f64))));
                        f.blocks[sb as usize].term = Term::Goto(disp);
                        setters.push((s, sb));
                    }
                }
            }
            if setters.is_empty() {
                continue;
            }
            for t in f.blocks[b as usize].term.successors_mut() {
                if let Some((_, sb)) = setters.iter().find(|(s, _)| s == t) {
                    *t = *sb;
                }
            }
        }
        if let Some(k) = idx(f.entry) {
            let ne = f.new_block();
            f.blocks[ne as usize].stmts.push(Stmt::Assign(label, Rv::Use(Operand::Num(k as f64))));
            f.blocks[ne as usize].term = Term::Goto(disp);
            f.entry = ne;
        }
        let cases: Vec<(f64, BlockId)> = entries.iter().enumerate().skip(1).map(|(i, e)| (i as f64, *e)).collect();
        f.blocks[disp as usize].term = Term::Switch(Operand::Var(label), cases, entries[0]);
    }
    changed
}
