//! Preemption (`Program::preempt`): a host that stops a script holding on too long (Roblox's
//! script timeout) has to get its turn even while a program computes without a system call.
//! Every loop header in code of a load group (`Function::group > 0`: the programs of a split
//! program, not the kernel and runtime they run on, which rely on not being interrupted)
//! counts its iterations, and every `EVERY` calls `rt_preempt`. That checks the clock and, now
//! and then, lets the program's thread yield (`rt_set_preempt`: the POSIX kernel's yield), as
//! it would at a system call.

use crate::ir::*;

/// Loop iterations between checks of the clock.
const EVERY: f64 = 2048.0;

pub fn run(p: &mut Program) -> usize {
    let n = std::sync::atomic::AtomicUsize::new(0);
    crate::par_each(&mut p.funcs, |f| {
        if f.group > 0 && insert(f) {
            n.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        }
    });
    n.into_inner()
}

/// The blocks a retreating edge (in reverse postorder) leads to: the loops' headers.
fn loop_headers(f: &Function) -> Vec<BlockId> {
    let n = f.blocks.len();
    let mut seen = vec![false; n];
    let mut post = Vec::with_capacity(n);
    let mut stack: Vec<(usize, usize)> = vec![(f.entry as usize, 0)];
    seen[f.entry as usize] = true;
    while let Some(top) = stack.last_mut() {
        let (b, i) = *top;
        let succ = f.blocks[b].term.successors();
        if i < succ.len() {
            top.1 += 1;
            let s = succ[i] as usize;
            if !seen[s] {
                seen[s] = true;
                stack.push((s, 0));
            }
        } else {
            post.push(b);
            stack.pop();
        }
    }
    let mut order = vec![usize::MAX; n];
    for (k, &b) in post.iter().rev().enumerate() {
        order[b] = k;
    }
    let mut header = vec![false; n];
    for &u in &post {
        for s in f.blocks[u].term.successors() {
            if order[s as usize] <= order[u] {
                header[s as usize] = true;
            }
        }
    }
    (0..n).filter(|b| header[*b]).map(|b| b as BlockId).collect()
}

fn insert(f: &mut Function) -> bool {
    let headers = loop_headers(f);
    if headers.is_empty() {
        return false;
    }
    let count = f.new_var(Ty::Num);
    let entry = f.new_block();
    f.blocks[entry as usize].stmts.push(Stmt::Assign(count, Rv::Use(Operand::Num(0.0))));
    f.blocks[entry as usize].term = Term::Goto(f.entry);
    f.entry = entry;
    for h in headers {
        // h: count += 1; if EVERY <= count then (count = 0; rt_preempt()) end; the header's own
        let rest = f.new_block();
        let call = f.new_block();
        let due = f.new_var(Ty::Bool);
        let stmts = std::mem::take(&mut f.blocks[h as usize].stmts);
        let term = std::mem::replace(&mut f.blocks[h as usize].term, Term::Unreachable);
        f.blocks[rest as usize].stmts = stmts;
        f.blocks[rest as usize].term = term;
        let hb = &mut f.blocks[h as usize];
        hb.stmts.push(Stmt::Assign(count, Rv::Bin(Bin::Add, Operand::Var(count), Operand::Num(1.0))));
        hb.stmts.push(Stmt::Assign(due, Rv::Bin(Bin::Le, Operand::Num(EVERY), Operand::Var(count))));
        hb.term = Term::Br(Operand::Var(due), call, rest);
        let cb = &mut f.blocks[call as usize];
        cb.stmts.push(Stmt::Assign(count, Rv::Use(Operand::Num(0.0))));
        cb.stmts.push(Stmt::Call { dests: vec![], callee: Callee::Extern("rt_preempt".into()), args: vec![] });
        cb.term = Term::Goto(rest);
    }
    true
}
