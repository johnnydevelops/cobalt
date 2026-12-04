//! Large switches become balanced decision trees. A Luau `if`/`elseif` chain tests cases one
//! at a time, so dispatching an interpreter's 250 opcodes would average ~125 comparisons; split
//! by value into `v < pivot` branches, it takes ~8. The leaves are small switches, and case
//! targets reached from several leaves are ordinary merge points for the structurer.

use crate::ir::*;

/// Switches with more cases than this are split.
const MAX_LEAF: usize = 6;

pub fn split_switches(f: &mut Function) -> bool {
    let mut changed = false;
    let n = f.blocks.len();
    for bi in 0..n {
        let Term::Switch(v, cases, default) = f.blocks[bi].term.clone() else { continue };
        if cases.len() <= MAX_LEAF || matches!(v, Operand::Bool(_)) {
            continue;
        }
        let mut cases = cases;
        cases.sort_by(|a, b| a.0.partial_cmp(&b.0).unwrap_or(std::cmp::Ordering::Equal));
        cases.dedup_by(|a, b| a.0 == b.0);
        f.blocks[bi].term = build(f, v, &cases, default);
        changed = true;
    }
    changed
}

/// A terminator dispatching `v` over sorted `cases`, adding blocks for inner tree nodes.
fn build(f: &mut Function, v: Operand, cases: &[(f64, BlockId)], default: BlockId) -> Term {
    if cases.len() <= MAX_LEAF {
        return Term::Switch(v, cases.to_vec(), default);
    }
    let mid = cases.len() / 2;
    let pivot = cases[mid].0;
    let lo = f.new_block();
    let hi = f.new_block();
    let c = f.new_var(Ty::Bool);
    let lt = build(f, v, &cases[..mid], default);
    f.blocks[lo as usize].term = lt;
    let ht = build(f, v, &cases[mid..], default);
    f.blocks[hi as usize].term = ht;
    // the comparison lives in a fresh block so this node's own block can keep its statements
    let node = f.new_block();
    f.blocks[node as usize].stmts.push(Stmt::Assign(c, Rv::Bin(Bin::Lt, v, Operand::Num(pivot))));
    f.blocks[node as usize].term = Term::Br(Operand::Var(c), lo, hi);
    Term::Goto(node)
}
