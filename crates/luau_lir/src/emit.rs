//! Structured LIR -> Luau source text.
//!
//! Single-use temporaries are folded into the expression that consumes them, single-block
//! temporaries become `local`s at their definition, and everything else is declared once at
//! the top of the function.

use std::collections::HashMap;
use std::fmt::Write;

use crate::ir::*;
use crate::structure::{Cond, S, Structured};

#[derive(Clone, Debug)]
pub enum E {
    Num(f64),
    Bool(bool),
    Name(String),
    Bin(&'static str, u8, Box<E>, Box<E>),
    Un(&'static str, Box<E>),
    Call(String, Vec<E>),
    IfElse(Box<E>, Box<E>, Box<E>),
}

// Luau precedence (higher binds tighter)
const P_OR: u8 = 1;
const P_AND: u8 = 2;
const P_CMP: u8 = 3;
const P_ADD: u8 = 5;
const P_MUL: u8 = 6;
const P_UN: u8 = 7;
const P_POW: u8 = 8;
const P_ATOM: u8 = 10;

pub fn fmt_num(n: f64) -> String {
    if n.is_nan() {
        "(0/0)".into()
    } else if n.is_infinite() {
        if n > 0.0 { "math.huge".into() } else { "-math.huge".into() }
    } else if n == 0.0 && n.is_sign_negative() {
        "-0.0".into()
    } else if n.fract() == 0.0 && n.abs() < 1e16 {
        if n >= 65536.0 && (n as u64).is_power_of_two() || n >= 0xFFFF as f64 && ((n as u64) + 1).is_power_of_two() {
            format!("0x{:X}", n as u64)
        } else {
            format!("{}", n as i64)
        }
    } else {
        format!("{n:?}")
    }
}

/// Past this many registers (as `E::regs` estimates them), a value is not folded into its use
/// but kept in its local: a long chain of folded values (an unrolled reduction,
/// `c(a*b + c(a*b + ...))`) keeps every pending operand in a register, and Luau has 255.
const FOLD_REGS: usize = 32;

impl E {
    /// The registers Luau needs to evaluate this (an estimate): an operator's left operand is
    /// held while its right one is evaluated, and a call holds its function and the arguments
    /// before each one.
    fn regs(&self) -> usize {
        match self {
            E::Num(_) | E::Bool(_) | E::Name(_) => 0,
            E::Bin(_, _, a, b) => a.regs().max(1 + b.regs()).max(1),
            E::Un(_, a) => a.regs().max(1),
            E::Call(_, args) => args.iter().enumerate().map(|(i, a)| 1 + i + a.regs()).max().unwrap_or(0).max(1) + 1,
            E::IfElse(c, a, b) => c.regs().max(a.regs()).max(b.regs()).max(1),
        }
    }

    fn prec(&self) -> u8 {
        match self {
            E::Num(n) if *n < 0.0 || (*n == 0.0 && n.is_sign_negative()) => P_UN,
            E::Num(n) if !n.is_finite() => P_UN,
            E::Num(_) | E::Bool(_) | E::Name(_) | E::Call(..) => P_ATOM,
            E::Bin(_, p, ..) => *p,
            E::Un(..) => P_UN,
            E::IfElse(..) => 0,
        }
    }
    pub fn write(&self, out: &mut String) {
        match self {
            E::Num(n) => out.push_str(&fmt_num(*n)),
            E::Bool(b) => out.push_str(if *b { "true" } else { "false" }),
            E::Name(s) => out.push_str(s),
            E::Bin(op, p, a, b) => {
                let right_assoc = *p == P_POW;
                let (pa, pb) = if right_assoc { (*p + 1, *p) } else { (*p, *p + 1) };
                a.write_prec(out, pa);
                out.push(' ');
                out.push_str(op);
                out.push(' ');
                b.write_prec(out, pb);
            }
            E::Un(op, a) => {
                out.push_str(op);
                if op.chars().all(|c| c.is_alphabetic()) {
                    out.push(' ');
                }
                // avoid `--x` comment
                if *op == "-" && matches!(**a, E::Un("-", _) | E::Num(_)) && a.prec() == P_UN {
                    out.push('(');
                    a.write(out);
                    out.push(')');
                } else {
                    a.write_prec(out, P_UN);
                }
            }
            E::Call(f, args) => {
                out.push_str(f);
                out.push('(');
                for (i, a) in args.iter().enumerate() {
                    if i > 0 {
                        out.push_str(", ");
                    }
                    a.write(out);
                }
                out.push(')');
            }
            E::IfElse(c, a, b) => {
                out.push_str("if ");
                c.write(out);
                out.push_str(" then ");
                a.write(out);
                out.push_str(" else ");
                b.write(out);
            }
        }
    }
    fn write_prec(&self, out: &mut String, min: u8) {
        if self.prec() < min {
            out.push('(');
            self.write(out);
            out.push(')');
        } else {
            self.write(out);
        }
    }
    pub fn to_string(&self) -> String {
        let mut s = String::new();
        self.write(&mut s);
        s
    }
}

fn is_simple(e: &E) -> bool {
    matches!(e, E::Name(_) | E::Num(_))
}

const U32_MAX: f64 = 4294967295.0;
/// `x & (2^k - 1)` as `x % 2^k` and `x >> k` as `x // 2^k`: about twice as fast as the bit32
/// calls in the interpreter, but Luau's native code computes them with a floating-point
/// division and rounding, whose latency made a xorshift loop 2.5x slower there. Off.
const NATIVE_SLOW: bool = false;

fn within(i: Option<(f64, f64)>, lo: f64, hi: f64) -> bool {
    matches!(i, Some((a, b)) if a >= lo && b <= hi)
}

/// An operand of a `bit32` function, which reduces it mod 2^32 itself: a wrap of an integer
/// to 32 bits (`bit32.bor(x, 0)`, `(x + 2^31) % 2^32 - 2^31`) is redundant there.
fn strip_wrap32(e: E) -> E {
    match e {
        E::Call(f, mut args) if f == "bit32.bor" && args.len() == 2 && matches!(args[1], E::Num(z) if z == 0.0) => args.swap_remove(0),
        E::Bin("-", _, l, h) if matches!(*h, E::Num(x) if x == 2147483648.0) => match *l {
            E::Bin("%", _, s, m) if matches!(*m, E::Num(x) if x == 4294967296.0) => match *s {
                E::Bin("+", _, x, h2) if matches!(*h2, E::Num(y) if y == 2147483648.0) => *x,
                s => E::Bin("-", P_ADD, Box::new(E::Bin("%", P_MUL, Box::new(s), m)), h),
            },
            l => E::Bin("-", P_ADD, Box::new(l), h),
        },
        e => e,
    }
}

/// `(if a*b < 2^53 then bit32.bor(a*b, 0) else <16-bit split>)`: the product is exact (and
/// `bor` reduces it mod 2^32) unless it reaches 2^53; only the taken branch is evaluated.
fn imul32_inline(a: E, b: E) -> E {
    let n = E::Num;
    let prod = bin("*", P_MUL, a.clone(), b.clone());
    let fast = call("bit32.bor", vec![prod.clone(), n(0.0)]);
    let lo = bin("*", P_MUL, call("bit32.band", vec![a.clone(), n(65535.0)]), b.clone());
    let mid = call(
        "bit32.band",
        vec![bin("*", P_MUL, call("bit32.rshift", vec![a, n(16.0)]), call("bit32.band", vec![b, n(65535.0)])), n(65535.0)],
    );
    let slow = call("bit32.bor", vec![bin("+", P_ADD, lo, bin("*", P_MUL, mid, n(65536.0))), n(0.0)]);
    E::IfElse(Box::new(bin("<", P_CMP, prod, n(9007199254740992.0))), Box::new(fast), Box::new(slow))
}

fn bin(op: &'static str, p: u8, a: E, b: E) -> E {
    // constant folding visible only now (a mask that turned out to be zero, a compare of the
    // result): IEEE arithmetic and comparisons, as Luau computes them
    match (op, &a, &b) {
        ("+", E::Num(x), E::Num(y)) => return E::Num(x + y),
        ("-", E::Num(x), E::Num(y)) => return E::Num(x - y),
        ("*", E::Num(x), E::Num(y)) => return E::Num(x * y),
        ("==", E::Num(x), E::Num(y)) => return E::Bool(x == y),
        ("~=", E::Num(x), E::Num(y)) => return E::Bool(x != y),
        ("<", E::Num(x), E::Num(y)) => return E::Bool(x < y),
        ("<=", E::Num(x), E::Num(y)) => return E::Bool(x <= y),
        ("and", E::Bool(true), _) | ("or", E::Bool(false), _) => return b,
        ("and", E::Bool(false), _) | ("or", E::Bool(true), _) => return a,
        _ => {}
    }
    E::Bin(op, p, Box::new(a), Box::new(b))
}
fn call(f: &str, args: Vec<E>) -> E {
    E::Call(f.to_string(), args)
}

pub fn mem_suffix(m: Mem) -> &'static str {
    match m {
        Mem::U8 | Mem::Bool => "u8",
        Mem::I8 => "i8",
        Mem::U16 => "u16",
        Mem::I16 => "i16",
        Mem::U32 => "u32",
        Mem::I32 => "i32",
        Mem::F32 => "f32",
        Mem::F64 => "f64",
    }
}

/// Wrap expression `a` into the canonical range of `k`.
pub fn wrap_expr(k: IntKind, a: E) -> E {
    if k.bits == 32 && !k.signed {
        return call("bit32.bor", vec![a, E::Num(0.0)]);
    }
    let m = E::Num(k.modulus());
    if k.signed {
        let h = E::Num(k.modulus() / 2.0);
        bin("-", P_ADD, bin("%", P_MUL, bin("+", P_ADD, a, h.clone()), m), h)
    } else {
        bin("%", P_MUL, a, m)
    }
}

/// Callback for naming functions.
pub trait Names {
    fn func(&self, id: u32) -> String;
    /// Expression naming a `luau::` glue function (by its code).
    fn glue(&self, code: &str) -> String {
        format!("({code})")
    }
    /// Whether a call may replace the `MEM` buffer (by growing the heap, directly or through
    /// arbitrary Luau code); functions cache `MEM` in a local and reload it after such calls.
    fn call_may_grow(&self, _c: &Callee) -> bool {
        true
    }
    /// Whether the stack pointer and its limit are in `MEM` (split programs: at SP_ADDR and
    /// SP_LIMIT_ADDR, shared by all modules) rather than upvalues `SP` and `SP_LIMIT`.
    fn sp_in_mem(&self) -> bool {
        false
    }
}

/// Where split programs keep the stack pointer, its limit and the unwinding state (`UWS`): in
/// the null guard below the stack (addresses 0-15, which nothing else uses). A table slot was
/// 800 bytes of native code per write; a buffer access in a function that has `MEM` in a local
/// already is about 20.
pub const SP_ADDR: u32 = 4;
pub const SP_LIMIT_ADDR: u32 = 8;
pub const UWS_ADDR: u32 = 12;

struct VarUse {
    defs: u32,
    uses: u32,
    def_block: Option<BlockId>,
    use_blocks_same: bool,
    first_use_block: Option<BlockId>,
}

pub struct FnEmitter<'a> {
    f: &'a Function,
    names: &'a dyn Names,
    out: String,
    indent: usize,
    /// vars declared at function top
    top_decl: Vec<bool>,
    /// vars that may be folded into their single use
    foldable: Vec<bool>,
    pending: HashMap<VarId, E>,
    wrapnear_defs: std::collections::HashSet<VarId>,
    /// register color of function-level vars (shared Luau locals)
    color: Vec<Option<u32>>,
    ncolors: Vec<Ty>,
    /// colors kept in the table `RS` instead of locals (`RS[i]`): past Luau's local limit
    spill: Vec<Option<u32>>,
    /// nesting depth of emitted numeric `for` loops (names their control variables)
    for_depth: usize,
    /// name of the buffer used by loads and stores: `MEM`, or the function-local copy `M`
    mem: &'static str,
    /// vars holding a saved stack pointer: setting SP back to one needs no overflow check
    saved_sp: std::collections::HashSet<VarId>,
    /// value range of each var that provably holds only integers (`passes::range`)
    iv: Vec<Option<(f64, f64)>>,
    /// Profiling (`Program::instrument`): the function's index; its calls are counted in
    /// `PF[2i + 1]`, and the statements its loops run (estimated) in `PF[2i + 2]`.
    prof: Option<u32>,
}

impl<'a> FnEmitter<'a> {
    pub fn new(f: &'a Function, names: &'a dyn Names) -> Self {
        FnEmitter {
            f,
            names,
            out: String::new(),
            indent: 1,
            top_decl: vec![],
            foldable: vec![],
            pending: HashMap::new(),
            color: vec![],
            ncolors: vec![],
            spill: vec![],
            for_depth: 0,
            mem: "MEM",
            prof: None,
            iv: crate::passes::range::integer_ranges(f),
            saved_sp: f
                .blocks
                .iter()
                .flat_map(|b| b.stmts.iter())
                .filter_map(|s| match s {
                    Stmt::GetSp(v) => Some(*v),
                    _ => None,
                })
                .collect(),
            wrapnear_defs: f
                .blocks
                .iter()
                .flat_map(|b| b.stmts.iter())
                .filter_map(|s| match s {
                    Stmt::Assign(v, Rv::Un(Un::WrapNear(..), _)) => Some(*v),
                    _ => None,
                })
                .collect(),
        }
    }

    /// Count the function's calls and loop iterations (see `prof`).
    pub fn profiled(mut self, id: Option<u32>) -> Self {
        self.prof = id;
        self
    }

    /// Profiling: an iteration of a loop with this body adds its statements (those of inner
    /// loops not included: they count their own) to the function's work.
    fn count_iteration(&mut self, body: &[S]) {
        let Some(id) = self.prof else { return };
        let w = straight_stmts(&self.f, body).max(1);
        self.line(&format!("PF[{}] += {w}", 2 * id + 2));
    }

    fn vname(&self, v: VarId) -> String {
        if let Some(Some(c)) = self.color.get(v as usize) {
            if let Some(Some(i)) = self.spill.get(*c as usize) {
                return format!("RS[{i}]");
            }
            return format!("r{c}");
        }
        match &self.f.vars[v as usize].name {
            Some(n) => format!("{n}_{v}"),
            None => format!("v{v}"),
        }
    }

    fn analyze(&mut self) {
        let n = self.f.vars.len();
        let mut info: Vec<VarUse> = (0..n)
            .map(|_| VarUse { defs: 0, uses: 0, def_block: None, use_blocks_same: true, first_use_block: None })
            .collect();
        let note_use = |info: &mut Vec<VarUse>, o: &Operand, b: BlockId, k: u32| {
            if let Operand::Var(v) = o {
                let i = &mut info[*v as usize];
                i.uses += k;
                match i.first_use_block {
                    None => i.first_use_block = Some(b),
                    Some(fb) if fb != b => i.use_blocks_same = false,
                    _ => {}
                }
            }
        };
        for (bi, blk) in self.f.blocks.iter().enumerate() {
            let b = bi as BlockId;
            for s in &blk.stmts {
                for o in s.operands() {
                    note_use(&mut info, o, b, 1);
                }
                for d in s.def() {
                    let i = &mut info[d as usize];
                    i.defs += 1;
                    i.def_block = Some(b);
                }
            }
            match &blk.term {
                Term::Switch(o, cases, _) => note_use(&mut info, o, b, cases.len().max(1) as u32 + 1),
                t => {
                    let mut t = t.clone();
                    for o in t.operands_mut() {
                        note_use(&mut info, o, b, 1);
                    }
                }
            }
        }
        for p in &self.f.params {
            info[*p as usize].defs += 100; // never local/foldable
        }
        self.top_decl = vec![false; n];
        self.foldable = vec![false; n];
        for v in 0..n {
            let i = &info[v];
            let single_block = i.defs == 1 && i.use_blocks_same && (i.first_use_block.is_none() || i.first_use_block == i.def_block);
            if self.f.params.contains(&(v as VarId)) {
                continue;
            }
            if i.defs == 0 {
                // used but never defined (shouldn't happen) -> declare
                self.top_decl[v] = i.uses > 0;
                continue;
            }
            if single_block {
                self.foldable[v] = i.uses == 1 && !self.wrapnear_defs.contains(&(v as VarId));
            } else {
                self.top_decl[v] = true;
            }
        }
        // Large functions: block-scoped `local`s would pile up past Luau's 200-local limit, so
        // route every non-folded var through the colored function-level registers instead.
        // (foldable vars count too: one that cannot move to its use, such as a load before a
        // store, becomes a `local` as well)
        let block_locals = (0..n).filter(|v| !self.top_decl[*v] && info[*v].defs > 0 && !self.f.params.contains(&(*v as VarId))).count();
        let top = self.top_decl.iter().filter(|t| **t).count();
        if block_locals + top > 120 {
            // foldable vars get a register too: used only if they must be materialized early
            for v in 0..n {
                if info[v].defs > 0 && !self.f.params.contains(&(v as VarId)) {
                    self.top_decl[v] = true;
                }
            }
        }
        // Multi-result calls declare all dests together: either all `local` or all top-level.
        for blk in &self.f.blocks {
            for s in &blk.stmts {
                if let Stmt::Call { dests, .. } = s {
                    if dests.iter().any(|d| self.top_decl[*d as usize] || self.f.params.contains(d)) {
                        for d in dests {
                            // (parameters keep their names: a rewind restores them)
                            if self.f.params.contains(d) {
                                continue;
                            }
                            self.top_decl[*d as usize] = true;
                        }
                    }
                }
            }
        }
    }

    /// Liveness-based coloring of function-level vars so that vars with disjoint lifetimes
    /// share one Luau local (Luau allows at most 200 active locals).
    fn color_vars(&mut self) {
        let f = self.f;
        let n = f.vars.len();
        let tracked: Vec<bool> = (0..n).map(|v| self.top_decl[v]).collect();
        let nb = f.blocks.len();
        let uses_of = |b: &Block| -> (Vec<VarId>, Vec<VarId>) {
            // (upward-exposed uses, defs)
            let mut ue = vec![];
            let mut defs: Vec<VarId> = vec![];
            for s in &b.stmts {
                for o in s.operands() {
                    if let Operand::Var(v) = o {
                        if tracked[*v as usize] && !defs.contains(v) && !ue.contains(v) {
                            ue.push(*v);
                        }
                    }
                }
                for d in s.def() {
                    if tracked[d as usize] {
                        defs.push(d);
                    }
                }
            }
            let mut t = b.term.clone();
            for o in t.operands_mut() {
                if let Operand::Var(v) = o {
                    if tracked[*v as usize] && !defs.contains(v) && !ue.contains(v) {
                        ue.push(*v);
                    }
                }
            }
            (ue, defs)
        };
        let info: Vec<(Vec<VarId>, Vec<VarId>)> = f.blocks.iter().map(uses_of).collect();
        // liveness over dense bitsets (one bit per var), to a fixed point
        let words = n.div_ceil(64);
        let mut live_in: Vec<u64> = vec![0; nb * words];
        let mut live_out: Vec<u64> = vec![0; nb * words];
        let succs: Vec<Vec<usize>> = f.blocks.iter().map(|b| b.term.successors().into_iter().map(|s| s as usize).collect()).collect();
        let mut changed = true;
        let mut out = vec![0u64; words];
        let mut inn = vec![0u64; words];
        while changed {
            changed = false;
            for b in (0..nb).rev() {
                out.iter_mut().for_each(|w| *w = 0);
                for &s in &succs[b] {
                    for (o, i) in out.iter_mut().zip(&live_in[s * words..(s + 1) * words]) {
                        *o |= *i;
                    }
                }
                inn.copy_from_slice(&out);
                for d in &info[b].1 {
                    inn[*d as usize / 64] &= !(1u64 << (*d % 64));
                }
                for u in &info[b].0 {
                    inn[*u as usize / 64] |= 1u64 << (*u % 64);
                }
                if inn[..] != live_in[b * words..(b + 1) * words] || out[..] != live_out[b * words..(b + 1) * words] {
                    live_in[b * words..(b + 1) * words].copy_from_slice(&inn);
                    live_out[b * words..(b + 1) * words].copy_from_slice(&out);
                    changed = true;
                }
            }
        }
        // interference: a def interferes with everything live after it. Two vars live at one
        // point either had one defined while the other was live, or are both live from the
        // function's entry (parameters, or vars used before any def): those interfere pairwise.
        let mut adj: Vec<Vec<VarId>> = vec![vec![]; n];
        let bits = |set: &[u64]| -> Vec<VarId> {
            let mut v = vec![];
            for (wi, w) in set.iter().enumerate() {
                let mut w = *w;
                while w != 0 {
                    v.push((wi * 64 + w.trailing_zeros() as usize) as VarId);
                    w &= w - 1;
                }
            }
            v
        };
        let mut live = vec![0u64; words];
        for b in 0..nb {
            live.copy_from_slice(&live_out[b * words..(b + 1) * words]);
            let mut t = f.blocks[b].term.clone();
            for o in t.operands_mut() {
                if let Operand::Var(v) = o {
                    if tracked[*v as usize] {
                        live[*v as usize / 64] |= 1u64 << (*v % 64);
                    }
                }
            }
            for s in f.blocks[b].stmts.iter().rev() {
                let defs: Vec<VarId> = s.def().into_iter().filter(|d| tracked[*d as usize]).collect();
                if !defs.is_empty() {
                    let l = bits(&live);
                    for d in &defs {
                        for &x in &l {
                            if x != *d {
                                adj[*d as usize].push(x);
                                adj[x as usize].push(*d);
                            }
                        }
                        for d2 in &defs {
                            if d2 != d {
                                adj[*d as usize].push(*d2);
                            }
                        }
                    }
                    for d in &defs {
                        live[*d as usize / 64] &= !(1u64 << (*d % 64));
                    }
                }
                for o in s.operands() {
                    if let Operand::Var(v) = o {
                        if tracked[*v as usize] {
                            live[*v as usize / 64] |= 1u64 << (*v % 64);
                        }
                    }
                }
            }
            if b == f.entry as usize {
                let l = bits(&live);
                for i in 0..l.len() {
                    for j in i + 1..l.len() {
                        adj[l[i] as usize].push(l[j]);
                        adj[l[j] as usize].push(l[i]);
                    }
                }
            }
        }
        for a in &mut adj {
            a.sort_unstable();
            a.dedup();
        }
        // greedy coloring, most-constrained first
        let mut order: Vec<VarId> = (0..n as u32).filter(|v| tracked[*v as usize]).collect();
        order.sort_by_key(|v| std::cmp::Reverse(adj[*v as usize].len()));
        // copy-related vars prefer one color, so the copy disappears (`r = r`)
        let mut partners: Vec<Vec<VarId>> = vec![vec![]; n];
        for b in &f.blocks {
            for s in &b.stmts {
                if let Stmt::Assign(x, Rv::Use(Operand::Var(y))) = s {
                    if tracked[*x as usize] && tracked[*y as usize] && x != y {
                        partners[*x as usize].push(*y);
                        partners[*y as usize].push(*x);
                    }
                }
            }
        }
        let mut color: Vec<Option<u32>> = vec![None; n];
        let mut ctys: Vec<Ty> = vec![];
        for v in order {
            let ty = f.vars[v as usize].ty;
            let taken: std::collections::HashSet<u32> = adj[v as usize].iter().filter_map(|u| color[*u as usize]).collect();
            let preferred = partners[v as usize].iter().filter_map(|u| color[*u as usize]).find(|c| ctys[*c as usize] == ty && !taken.contains(c));
            let c = preferred.or_else(|| (0..ctys.len() as u32).find(|c| ctys[*c as usize] == ty && !taken.contains(c))).unwrap_or_else(|| {
                ctys.push(ty);
                (ctys.len() - 1) as u32
            });
            color[v as usize] = Some(c);
        }
        // more than Luau's locals allow (stack unwinding's rewind entries keep many vars live
        // at once): the least used colors go to a table
        const KEEP: usize = 150;
        let mut spill = vec![None; ctys.len()];
        if ctys.len() > KEEP + 20 {
            let mut uses = vec![0usize; ctys.len()];
            let note = |v: VarId, uses: &mut Vec<usize>| {
                if let Some(c) = color[v as usize] {
                    uses[c as usize] += 1;
                }
            };
            for b in &f.blocks {
                for s in &b.stmts {
                    for d in s.def() {
                        note(d, &mut uses);
                    }
                    for o in s.operands() {
                        if let Operand::Var(v) = o {
                            note(*v, &mut uses);
                        }
                    }
                }
                let mut t = b.term.clone();
                for o in t.operands_mut() {
                    if let Operand::Var(v) = o {
                        note(*v, &mut uses);
                    }
                }
            }
            let mut byuse: Vec<usize> = (0..ctys.len()).collect();
            byuse.sort_by_key(|c| std::cmp::Reverse(uses[*c]));
            for (k, c) in byuse[KEEP..].iter().enumerate() {
                spill[*c] = Some(k as u32 + 1);
            }
        }
        self.color = color;
        self.ncolors = ctys;
        self.spill = spill;
    }

    fn operand(&mut self, o: &Operand) -> E {
        match o {
            Operand::Num(n) => E::Num(*n),
            Operand::Bool(b) => E::Bool(*b),
            Operand::Var(v) => {
                if let Some(e) = self.pending.remove(v) {
                    e
                } else {
                    E::Name(self.vname(*v))
                }
            }
        }
    }

    fn addr(&mut self, addr: &Operand, off: i32) -> E {
        let a = self.operand(addr);
        if off == 0 {
            a
        } else if let E::Num(n) = a {
            E::Num(n + off as f64)
        } else {
            bin("+", P_ADD, a, E::Num(off as f64))
        }
    }

    fn rv(&mut self, rv: &Rv) -> E {
        match rv {
            Rv::Use(o) => self.operand(o),
            Rv::Bin(op, a, b) => {
                let (ia, ib) = (self.int_iv(a), self.int_iv(b));
                let a = self.operand(a);
                let b = self.operand(b);
                match op {
                    Bin::Add => bin("+", P_ADD, a, b),
                    Bin::Sub => bin("-", P_ADD, a, b),
                    Bin::Mul => bin("*", P_MUL, a, b),
                    Bin::Div => bin("/", P_MUL, a, b),
                    Bin::FloorDiv => bin("//", P_MUL, a, b),
                    Bin::Mod => bin("%", P_MUL, a, b),
                    Bin::Pow => bin("^", P_POW, a, b),
                    Bin::FMod => call("math.fmod", vec![a, b]),
                    Bin::Eq => bin("==", P_CMP, a, b),
                    Bin::Ne => bin("~=", P_CMP, a, b),
                    Bin::Lt => bin("<", P_CMP, a, b),
                    Bin::Le => bin("<=", P_CMP, a, b),
                    Bin::And => bin("and", P_AND, a, b),
                    Bin::Or => bin("or", P_OR, a, b),
                    Bin::BAnd | Bin::BOr | Bin::BXor | Bin::Shl | Bin::Shr | Bin::Sar | Bin::Rol | Bin::Ror => self.bitop(*op, ia, ib, a, b),
                    // by a constant below 2^21, the product of 32-bit values is exact
                    Bin::IMul32 if matches!((&a, &b), (E::Num(c), _) | (_, E::Num(c)) if c.abs() <= 2097152.0) => {
                        call("bit32.bor", vec![bin("*", P_MUL, a, b), E::Num(0.0)])
                    }
                    Bin::IMul32 if is_simple(&a) && is_simple(&b) => imul32_inline(a, b),
                    Bin::IMul32 => call("imul32f", vec![a, b]),
                    Bin::IDivTrunc => call("idivt", vec![a, b]),
                    Bin::Min => call("math.min", vec![a, b]),
                    Bin::Max => call("math.max", vec![a, b]),
                }
            }
            Rv::Un(op, a) => {
                let ia = self.int_iv(a);
                let a = self.operand(a);
                match op {
                    Un::Neg => E::Un("-", Box::new(a)),
                    Un::Not => E::Un("not", Box::new(a)),
                    // `~x` of a u32 is `2^32 - 1 - x`: one subtraction instead of a call
                    Un::BNot if within(ia, 0.0, U32_MAX) => bin("-", P_ADD, E::Num(U32_MAX), a),
                    Un::BNot => call("bit32.bnot", vec![strip_wrap32(a)]),
                    Un::Clz => call("bit32.countlz", vec![strip_wrap32(a)]),
                    Un::Ctz => call("bit32.countrz", vec![strip_wrap32(a)]),
                    Un::BSwap => call("bit32.byteswap", vec![strip_wrap32(a)]),
                    Un::Wrap(k) => wrap_expr(*k, a),
                    // only reached when the value had to be folded into an expression
                    Un::WrapNear(k, ..) => wrap_expr(*k, a),
                    Un::F32Round => call("f32", vec![a]),
                    Un::Floor => call("math.floor", vec![a]),
                    Un::Ceil => call("math.ceil", vec![a]),
                    Un::Trunc => call("trunc", vec![a]),
                    Un::Sqrt => call("math.sqrt", vec![a]),
                    Un::Abs => call("math.abs", vec![a]),
                    Un::Popcnt => call("popcnt", vec![a]),
                    Un::BoolToNum => E::IfElse(Box::new(a), Box::new(E::Num(1.0)), Box::new(E::Num(0.0))),
                    Un::NumToBool => bin("~=", P_CMP, a, E::Num(0.0)),
                    Un::FToI(k) => call("ftoi", vec![a, E::Num(k.min()), E::Num(k.max())]),
                }
            }
            Rv::Load { mem, addr, off } => {
                let a = self.addr(addr, *off);
                let e = call(&format!("buffer.read{}", mem_suffix(*mem)), vec![E::Name(self.mem.into()), a]);
                if *mem == Mem::Bool { bin("~=", P_CMP, e, E::Num(0.0)) } else { e }
            }
            // the unwind state (passes::unwind): `UWS == k`
            Rv::Builtin("uw_state", args) => bin("==", P_CMP, E::Name("UWS".into()), self.operand(&args[0])),
            Rv::Builtin(name, args) => {
                let args = args.iter().map(|a| self.operand(a)).collect();
                call(name, args)
            }
            Rv::Select(c, a, b) => {
                let c = self.operand(c);
                let a = self.operand(a);
                let b = self.operand(b);
                E::IfElse(Box::new(c), Box::new(a), Box::new(b))
            }
        }
    }

    /// Range of an integer operand (constants included).
    fn int_iv(&self, o: &Operand) -> Option<(f64, f64)> {
        match o {
            Operand::Num(n) if n.fract() == 0.0 => Some((*n, *n)),
            Operand::Var(v) => self.iv.get(*v as usize).copied().flatten(),
            _ => None,
        }
    }

    /// A `bit32` operation, or plain arithmetic where the operands' ranges make it equal and it
    /// is cheaper both in the interpreter (where an arithmetic instruction costs about half a
    /// builtin call) and in native code. Wraps of the operands to 32 bits are dropped (bit32
    /// reduces mod 2^32).
    fn bitop(&self, op: Bin, ia: Option<(f64, f64)>, ib: Option<(f64, f64)>, a: E, b: E) -> E {
        let k = |i: Option<(f64, f64)>| match i {
            Some((x, y)) if x == y => Some(x),
            _ => None,
        };
        // within exact double arithmetic: floored `%` by a power of two gives the low bits of the
        // two's complement value, for negative integers too
        const EXACT: f64 = 9007199254740992.0;
        let exact = |i: Option<(f64, f64)>| within(i, -EXACT, EXACT);
        let low_mask = |m: f64| (1.0..U32_MAX).contains(&m) && ((m as u64) + 1).is_power_of_two();
        match op {
            Bin::BAnd => {
                if k(ia) == Some(0.0) || k(ib) == Some(0.0) {
                    return E::Num(0.0);
                }
                // x & (2^k - 1) == x % 2^k
                for (x, ix, m) in [(&a, ia, k(ib)), (&b, ib, k(ia))] {
                    if let Some(m) = m {
                        if (low_mask(m) || m == U32_MAX) && within(ix, 0.0, m) {
                            return x.clone();
                        }
                        if NATIVE_SLOW && low_mask(m) && exact(ix) {
                            return bin("%", P_MUL, x.clone(), E::Num(m + 1.0));
                        }
                    }
                }
                call("bit32.band", vec![strip_wrap32(a), strip_wrap32(b)])
            }
            Bin::BOr | Bin::BXor => {
                // x | 0, x ^ 0 of a u32
                for (x, ix, y) in [(&a, ia, k(ib)), (&b, ib, k(ia))] {
                    if y == Some(0.0) && within(ix, 0.0, U32_MAX) {
                        return x.clone();
                    }
                }
                call(if op == Bin::BOr { "bit32.bor" } else { "bit32.bxor" }, vec![strip_wrap32(a), strip_wrap32(b)])
            }
            Bin::Shr | Bin::Sar => {
                // a non-negative u32 shifted right: floor division (`>>` of a negative value, as
                // an arithmetic shift, would give a signed result where a u32 is expected)
                if let Some(s) = k(ib).filter(|s| (0.0..32.0).contains(s)) {
                    // the sign of a signed value, spread over 32 bits
                    if op == Bin::Sar && s == 31.0 && within(ia, -2147483648.0, 2147483647.0) {
                        return E::IfElse(Box::new(bin("<", P_CMP, a, E::Num(0.0))), Box::new(E::Num(U32_MAX)), Box::new(E::Num(0.0)));
                    }
                    if within(ia, 0.0, if op == Bin::Shr || s == 0.0 { U32_MAX } else { 2147483647.0 }) {
                        if s == 0.0 {
                            return a;
                        }
                        if NATIVE_SLOW {
                            return bin("//", P_MUL, a, E::Num(2f64.powi(s as i32)));
                        }
                    }
                }
                call(if op == Bin::Shr { "bit32.rshift" } else { "bit32.arshift" }, vec![strip_wrap32(a), b])
            }
            Bin::Shl => {
                if let (Some(s), Some((lo, hi))) = (k(ib).filter(|s| (0.0..32.0).contains(s)), ia) {
                    let m = 2f64.powi(s as i32);
                    let prod = bin("*", P_MUL, a.clone(), E::Num(m));
                    if lo >= 0.0 && hi * m <= U32_MAX {
                        return if s == 0.0 { a } else { prod };
                    }
                }
                call("bit32.lshift", vec![strip_wrap32(a), b])
            }
            Bin::Rol => call("bit32.lrotate", vec![strip_wrap32(a), b]),
            Bin::Ror => call("bit32.rrotate", vec![strip_wrap32(a), b]),
            _ => unreachable!(),
        }
    }

    fn line(&mut self, s: &str) {
        for _ in 0..self.indent {
            self.out.push('\t');
        }
        self.out.push_str(s);
        self.out.push('\n');
    }

    fn assign_lhs(&self, vars: &[VarId]) -> String {
        let local = vars.iter().all(|v| !self.top_decl[*v as usize] && !self.f.params.contains(v));
        let names: Vec<String> = vars.iter().map(|v| self.vname(*v)).collect();
        if local { format!("local {}", names.join(", ")) } else { names.join(", ") }
    }

    /// `assign_lhs` with the types of new locals: for values native code cannot type by
    /// itself (call results), the annotation lets it compile what follows for numbers only.
    fn assign_lhs_typed(&self, vars: &[VarId]) -> String {
        let local = vars.iter().all(|v| !self.top_decl[*v as usize] && !self.f.params.contains(v));
        if !local {
            return self.assign_lhs(vars);
        }
        let names: Vec<String> = vars.iter().map(|v| format!("{}: {}", self.vname(*v), ty_name(self.f.ty(*v)))).collect();
        format!("local {}", names.join(", "))
    }

    fn callee(&mut self, c: &Callee) -> String {
        match c {
            Callee::Func(i) => self.names.func(*i),
            Callee::Extern(s) => match s.strip_prefix("luau::") {
                Some(code) => self.names.glue(code),
                None => s.clone(),
            },
            Callee::Indirect(o) => {
                let e = self.operand(o);
                // debugging (COBALT_CHECK_CALLS): a call through a pointer to no function says which
                if std::env::var("COBALT_CHECK_CALLS").is_ok() {
                    let x = e.to_string();
                    return format!("assert(FN[{x}], \"cobalt: call through {} to no function: \" .. tostring({x}))", self.f.name.replace('"', ""));
                }
                format!("FN[{}]", e.to_string())
            }
        }
    }

    fn stmt(&mut self, s: &Stmt) {
        match s {
            Stmt::Assign(v, Rv::Un(Un::WrapNear(k, above, below), x)) => {
                let e = self.operand(x);
                let lhs = self.assign_lhs(&[*v]);
                let name = self.vname(*v);
                let e = e.to_string();
                if lhs != e {
                    self.line(&format!("{lhs} = {e}"));
                }
                let m = fmt_num(k.modulus());
                if *above {
                    self.line(&format!("if {name} > {} then {name} -= {m} end", fmt_num(k.max())));
                }
                if *below {
                    self.line(&format!("if {name} < {} then {name} += {m} end", fmt_num(k.min())));
                }
            }
            Stmt::Assign(v, rv) => {
                let e = self.rv(rv);
                if self.foldable[*v as usize] && e.regs() <= FOLD_REGS {
                    self.pending.insert(*v, e);
                } else {
                    let lhs = self.assign_lhs(&[*v]);
                    let e = e.to_string();
                    // coloring often turns phi copies into self-moves
                    if lhs != e {
                        self.line(&format!("{lhs} = {e}"));
                    }
                }
            }
            Stmt::Store { mem, addr, off, val } => {
                let a = self.addr(addr, *off);
                let mut v = self.operand(val);
                if *mem == Mem::Bool {
                    v = match v {
                        E::Bool(b) => E::Num(if b { 1.0 } else { 0.0 }),
                        v => E::IfElse(Box::new(v), Box::new(E::Num(1.0)), Box::new(E::Num(0.0))),
                    };
                }
                let e = call(&format!("buffer.write{}", mem_suffix(*mem)), vec![E::Name(self.mem.into()), a, v]);
                self.line(&e.to_string());
            }
            // reinterpreting float bits: inline, through the scratch buffer (a Luau call costs
            // more than the buffer accesses themselves)
            Stmt::Call { dests, callee: Callee::Extern(name), args }
                if matches!((name.as_str(), dests.len(), args.len()), ("f64_bits", 2, 1) | ("bits_f64", 1, 2) | ("f32_bits", 1, 1) | ("bits_f32", 1, 1)) =>
            {
                let args: Vec<String> = args.iter().map(|a| self.operand(a).to_string()).collect();
                let lhs = self.assign_lhs(dests);
                match name.as_str() {
                    "f64_bits" => {
                        self.line(&format!("buffer.writef64(SCR, 0, {})", args[0]));
                        self.line(&format!("{lhs} = buffer.readu32(SCR, 0), buffer.readu32(SCR, 4)"));
                    }
                    "bits_f64" => {
                        self.line(&format!("buffer.writeu32(SCR, 0, {})", args[0]));
                        self.line(&format!("buffer.writeu32(SCR, 4, {})", args[1]));
                        self.line(&format!("{lhs} = buffer.readf64(SCR, 0)"));
                    }
                    "f32_bits" => {
                        self.line(&format!("buffer.writef32(SCR, 0, {})", args[0]));
                        self.line(&format!("{lhs} = buffer.readu32(SCR, 0)"));
                    }
                    _ => {
                        self.line(&format!("buffer.writeu32(SCR, 0, {})", args[0]));
                        self.line(&format!("{lhs} = buffer.readf32(SCR, 0)"));
                    }
                }
            }
            Stmt::Call { dests, callee, args } => {
                let args: Vec<E> = args.iter().map(|a| self.operand(a)).collect();
                let f = self.callee(callee);
                let e = E::Call(f, args).to_string();
                if dests.is_empty() {
                    self.line(&e);
                } else {
                    // results are never folded (calls have effects)
                    let lhs = self.assign_lhs_typed(dests);
                    // a call through a pointer to a function that returns nothing, where a value
                    // is expected (a void handler for a signal that wants one: undefined in C,
                    // whatever was in the register natively): 0 or false, not nil
                    let e = match (callee, dests.as_slice()) {
                        (Callee::Indirect(_), [d]) => match self.f.vars[*d as usize].ty {
                            Ty::Num => format!("{e} or 0"),
                            Ty::Bool => format!("{e} or false"),
                        },
                        _ => e,
                    };
                    self.line(&format!("{lhs} = {e}"));
                }
                if self.mem != "MEM" && self.names.call_may_grow(callee) {
                    self.line(&format!("{} = MEM", self.mem));
                }
            }
            Stmt::Copy { dst, src, len } => {
                let m = self.mem;
                // a few bytes: loads and stores (all loads first: the ranges may overlap), which
                // cost less than a call to buffer.copy
                if let Operand::Num(n) = len {
                    if *n >= 0.0 && *n <= 16.0 && n.fract() == 0.0 {
                        let parts = small_parts(*n as u32);
                        if parts.is_empty() {
                            return;
                        }
                        let mut decl = vec![];
                        let d = self.operand(dst);
                        let d = small_base(d, "cpd", &mut decl);
                        let s = self.operand(src);
                        let s = small_base(s, "cps", &mut decl);
                        let names: Vec<String> = (0..parts.len()).map(|k| format!("cp{k}")).collect();
                        let reads: Vec<String> = parts.iter().map(|(off, w)| format!("buffer.readu{w}({m}, {})", s(*off))).collect();
                        let writes: Vec<String> =
                            parts.iter().zip(&names).map(|((off, w), x)| format!("buffer.writeu{w}({m}, {}, {x})", d(*off))).collect();
                        let decl: String = decl.iter().map(|(n, e)| format!("local {n} = {e} ")).collect();
                        self.line(&format!("do {decl}local {} = {} {} end", names.join(", "), reads.join(", "), writes.join(" ")));
                        return;
                    }
                }
                let d = self.operand(dst).to_string();
                let s = self.operand(src).to_string();
                let l = self.operand(len).to_string();
                self.line(&format!("buffer.copy({m}, {d}, {m}, {s}, {l})"));
            }
            Stmt::Fill { dst, val, len } => {
                let m = self.mem;
                // a few bytes of a known value: stores (zeros eight bytes at a time)
                if let (Operand::Num(n), Operand::Num(v)) = (len, val) {
                    let byte = (*v as i64).rem_euclid(256) as u32;
                    let max = if byte == 0 { 32.0 } else { 16.0 };
                    if *n >= 0.0 && *n <= max && n.fract() == 0.0 {
                        let mut decl = vec![];
                        let d = self.operand(dst);
                        let d = small_base(d, "cpd", &mut decl);
                        let mut ws = vec![];
                        let mut off = 0;
                        if byte == 0 {
                            while off + 8 <= *n as u32 {
                                ws.push(format!("buffer.writef64({m}, {}, 0)", d(off)));
                                off += 8;
                            }
                        }
                        for (o, w) in small_parts(*n as u32 - off) {
                            let pat = match w {
                                32 => byte as u64 * 0x01010101,
                                16 => byte as u64 * 0x0101,
                                _ => byte as u64,
                            };
                            ws.push(format!("buffer.writeu{w}({m}, {}, {pat})", d(off + o)));
                        }
                        if !ws.is_empty() {
                            if decl.is_empty() {
                                self.line(&ws.join(" "));
                            } else {
                                let decl: String = decl.iter().map(|(n, e)| format!("local {n} = {e} ")).collect();
                                self.line(&format!("do {decl}{} end", ws.join(" ")));
                            }
                        }
                        return;
                    }
                }
                let d = self.operand(dst).to_string();
                let v = self.operand(val).to_string();
                let l = self.operand(len).to_string();
                self.line(&format!("buffer.fill({m}, {d}, {v}, {l})"));
            }
            Stmt::SetSp(o) if self.names.sp_in_mem() => {
                let e = self.operand(o);
                let simple = is_simple(&e);
                let e = e.to_string();
                let m = self.mem;
                self.line(&format!("buffer.writeu32({m}, {SP_ADDR}, {e})"));
                if !matches!(o, Operand::Var(v) if self.saved_sp.contains(v)) {
                    let sp = if simple { e.clone() } else { format!("buffer.readu32({m}, {SP_ADDR})") };
                    self.line(&format!("assert({sp} >= buffer.readu32({m}, {SP_LIMIT_ADDR}), \"stack overflow\")"));
                }
            }
            Stmt::GetSp(v) if self.names.sp_in_mem() => {
                let lhs = self.assign_lhs(&[*v]);
                self.line(&format!("{lhs} = buffer.readu32({}, {SP_ADDR})", self.mem));
            }
            Stmt::SetSp(o) => {
                let e = self.operand(o);
                let simple = is_simple(&e);
                let e = e.to_string();
                self.line(&format!("SP = {e}"));
                // growing the stack (a frame or an alloca): stop at the end of the stack instead
                // of running into the memory below it (comparing the new value itself, rather
                // than reading SP back, when it is a local)
                if !matches!(o, Operand::Var(v) if self.saved_sp.contains(v)) {
                    let sp = if simple { e.as_str() } else { "SP" };
                    self.line(&format!("if {sp} < SP_LIMIT then rt_stack_overflow() end"));
                }
            }
            Stmt::GetSp(v) => {
                let lhs = self.assign_lhs(&[*v]);
                self.line(&format!("{lhs} = SP"));
            }
        }
    }

    /// Before emitting a statement with effects, folded loads that are still pending must not
    /// move across it. We flush pending expressions that read memory by materializing them.
    fn flush_pending_before(&mut self, s: &Stmt) {
        if self.pending.is_empty() {
            return;
        }
        let used: Vec<VarId> = s.operands().iter().filter_map(|o| o.as_var()).collect();
        let defs = s.def();
        let effects = s.has_side_effects();
        let keys: Vec<VarId> = self.pending.keys().copied().collect();
        for k in keys {
            if used.contains(&k) {
                continue;
            }
            let e = &self.pending[&k];
            let reads_mem = expr_reads_mem(e);
            let reads_def = defs.iter().any(|d| expr_reads_name(e, &self.vname(*d))) || expr_reads_name(e, "SP");
            if (effects && reads_mem) || reads_def {
                let e = self.pending.remove(&k).unwrap();
                let lhs = self.assign_lhs(&[k]);
                self.line(&format!("{lhs} = {}", e.to_string()));
            }
        }
    }

    /// A numeric literal used as a condition. (Only literals: a `Ty::Num` variable may hold a
    /// Luau boolean, e.g. the result of a glue function returning `bool`.)
    fn is_num(&self, o: &Operand) -> bool {
        matches!(o, Operand::Num(_))
    }

    fn cond(&mut self, c: &Cond) -> E {
        let e = self.cond_value(c);
        as_condition(e)
    }

    fn cond_value(&mut self, c: &Cond) -> E {
        match c {
            // a numeric literal as a condition is a Rust bool held as 0/1: compare it (in Luau, 0
            // is truthy)
            Cond::Truthy(o) if self.is_num(o) => {
                let e = self.operand(o);
                bin("~=", P_CMP, e, E::Num(0.0))
            }
            Cond::Falsy(o) if self.is_num(o) => {
                let e = self.operand(o);
                bin("==", P_CMP, e, E::Num(0.0))
            }
            Cond::Truthy(o) => self.operand(o),
            Cond::Falsy(o) => {
                let e = self.operand(o);
                negate(e)
            }
            Cond::EqAny(o, vals) => {
                let e = self.operand(o);
                let mut acc: Option<E> = None;
                for v in vals {
                    let t = bin("==", P_CMP, e.clone(), E::Num(*v));
                    acc = Some(match acc {
                        None => t,
                        Some(a) => bin("or", P_OR, a, t),
                    });
                }
                acc.unwrap()
            }
            Cond::NotEqAny(o, vals) => {
                let e = self.operand(o);
                let mut acc: Option<E> = None;
                for v in vals {
                    let t = bin("~=", P_CMP, e.clone(), E::Num(*v));
                    acc = Some(match acc {
                        None => t,
                        Some(a) => bin("and", P_AND, a, t),
                    });
                }
                acc.unwrap()
            }
            Cond::Label(id) => bin("==", P_CMP, E::Name("lbl".into()), E::Num(*id as f64)),
            Cond::NotLabel(id) => bin("~=", P_CMP, E::Name("lbl".into()), E::Num(*id as f64)),
            Cond::LabelSet => bin("~=", P_CMP, E::Name("lbl".into()), E::Num(0.0)),
            Cond::LabelUnset => bin("==", P_CMP, E::Name("lbl".into()), E::Num(0.0)),
            Cond::LabelAtMost(id) => bin("<=", P_CMP, E::Name("lbl".into()), E::Num(*id as f64)),
            Cond::LabelAbove(id) => bin(">", P_CMP, E::Name("lbl".into()), E::Num(*id as f64)),
            Cond::Sel(id) => bin("==", P_CMP, E::Name("sel".into()), E::Num(*id as f64)),
            Cond::NotSel(id) => bin("~=", P_CMP, E::Name("sel".into()), E::Num(*id as f64)),
        }
    }

    fn seq(&mut self, ss: &[S]) {
        for (i, s) in ss.iter().enumerate() {
            let last = i + 1 == ss.len();
            self.s(s, last);
        }
    }

    /// Counted loop -> numeric `for`:
    /// `while true do [hdr] if not (i < n) then break end; v = i; i = i + 1 [wrap]; body end`
    /// becomes `for fK = i, n - 1 do v = fK; body end` when `n` is loop-invariant and `i` is
    /// used nowhere else (it is the loop counter only). `i + 1` cannot wrap under `i < n`.
    fn try_for(&mut self, body: &[S]) -> bool {
        if self.ncolors.len() > 150 {
            return false; // keep clear of Luau's register limit
        }
        let ncode = body.iter().take_while(|s| matches!(s, S::Code(_))).count();
        let (hdr, rest) = body.split_at(ncode);
        let (Some(S::If(c, a, e)), Some(S::Code(b0))) = (rest.first(), rest.get(1)) else { return false };
        if !(matches!(a.as_slice(), [S::Break]) && e.is_empty()) {
            return false;
        }
        let b0 = *b0;
        // b0: v = i; i = i + 1 | t = i + 1; i = t ; optional wrap of i
        let st = &self.f.blocks[b0 as usize].stmts;
        let Some(Stmt::Assign(v, Rv::Use(Operand::Var(i)))) = st.first() else { return false };
        let (v, i) = (*v, *i);
        if v == i {
            return false;
        }
        let mut k;
        let mut tmp = None;
        match st.get(1) {
            Some(Stmt::Assign(d, Rv::Bin(Bin::Add, Operand::Var(x), Operand::Num(one)))) if *x == i && *one == 1.0 => {
                if *d == i {
                    k = 2;
                } else {
                    match st.get(2) {
                        Some(Stmt::Assign(d2, Rv::Use(Operand::Var(y)) | Rv::Un(Un::Wrap(_) | Un::WrapNear(..), Operand::Var(y))))
                            if *d2 == i && y == d =>
                        {
                            tmp = Some(*d);
                            k = 3;
                        }
                        _ => return false,
                    }
                }
            }
            _ => return false,
        }
        if k == 2 {
            if let Some(Stmt::Assign(d2, Rv::Un(Un::Wrap(_) | Un::WrapNear(..), Operand::Var(y)))) = st.get(2) {
                if *d2 == i && *y == i {
                    k = 3;
                }
            }
        }
        // the loop's blocks
        fn blocks(ss: &[S], out: &mut Vec<BlockId>) {
            for s in ss {
                match s {
                    S::Code(b) => out.push(*b),
                    S::If(_, a, b) => {
                        blocks(a, out);
                        blocks(b, out);
                    }
                    S::Loop { body, .. } => blocks(body, out),
                    _ => {}
                }
            }
        }
        let mut lb = vec![];
        blocks(body, &mut lb);
        // i: used only by the pattern (and the condition); tmp: only by the pattern
        let count_uses = |var: VarId| -> usize {
            let mut n = 0;
            for b in &self.f.blocks {
                for s in &b.stmts {
                    n += s.operands().iter().filter(|o| ***o == Operand::Var(var)).count();
                }
                let mut t = b.term.clone();
                n += t.operands_mut().iter().filter(|o| ***o == Operand::Var(var)).count();
            }
            n
        };
        // pattern uses of i: s0, the add, and (if k == 3 with in-place wrap) the wrap
        let pat_uses = 2 + usize::from(k == 3 && tmp.is_none());
        let mut cond_var_uses = 0;
        for &b in &lb {
            if b == b0 {
                continue;
            }
            for s in &self.f.blocks[b as usize].stmts {
                if s.def().contains(&i) {
                    return false;
                }
                cond_var_uses += s.operands().iter().filter(|o| ***o == Operand::Var(i)).count();
            }
        }
        for s in &self.f.blocks[b0 as usize].stmts[k..] {
            if s.def().contains(&i) || s.operands().iter().any(|o| **o == Operand::Var(i)) {
                return false;
            }
        }
        if cond_var_uses != 1 || count_uses(i) != pat_uses + 1 {
            return false;
        }
        if let Some(t) = tmp {
            if count_uses(t) != 1 {
                return false;
            }
        }
        // the condition must be exactly `i < n`, with n a constant or a loop-invariant var
        let mut lim: Option<Operand> = None;
        for s in hdr {
            let S::Code(b) = s else { unreachable!() };
            for st in &self.f.blocks[*b as usize].stmts {
                if let Stmt::Assign(_, Rv::Bin(Bin::Lt, Operand::Var(x), n)) = st {
                    if *x == i {
                        lim = Some(*n);
                    }
                }
            }
        }
        let Some(lim) = lim else { return false };
        if let Operand::Var(nv) = lim {
            if lb.iter().any(|&b| self.f.blocks[b as usize].stmts.iter().any(|s| s.def().contains(&nv))) {
                return false;
            }
        }
        // header code must fold entirely into the condition (as in try_while)
        let saved_out = std::mem::take(&mut self.out);
        let saved_pending = self.pending.clone();
        for s in hdr {
            let S::Code(b) = s else { unreachable!() };
            for st in &self.f.blocks[*b as usize].stmts {
                self.flush_pending_before(st);
                self.stmt(st);
            }
        }
        let header_ok = self.out.is_empty();
        let cond = if header_ok { Some(negate(self.cond(c))) } else { None };
        let iname = self.vname(i);
        let shape_ok = match &cond {
            Some(E::Bin("<", _, x, n)) => matches!(&**x, E::Name(s) if *s == iname) && matches!(&**n, E::Name(_) | E::Num(_)),
            _ => false,
        };
        if !(header_ok && shape_ok) {
            self.out = saved_out;
            self.pending = saved_pending;
            return false;
        }
        self.out = saved_out;
        let Some(E::Bin(_, _, _, n)) = cond else { unreachable!() };
        let limit = bin("-", P_ADD, *n, E::Num(1.0)).to_string();
        let fv = format!("fi{}", self.for_depth);
        self.line(&format!("for {fv} = {iname}, {limit} do"));
        self.indent += 1;
        self.count_iteration(body);
        self.for_depth += 1;
        // v = fK, then the rest of b0 without the increment
        self.pending.insert(i, E::Name(fv));
        let s0 = self.f.blocks[b0 as usize].stmts[0].clone();
        self.stmt(&s0);
        self.pending.remove(&i);
        let blk = &self.f.blocks[b0 as usize];
        for st in &blk.stmts[k..] {
            self.flush_pending_before(st);
            self.stmt(st);
        }
        self.seq(&rest[2..]);
        self.for_depth -= 1;
        self.indent -= 1;
        self.line("end");
        true
    }

    /// `while true do [code] if c then break end ... end` -> `while not c do ... end` when the
    /// header code folds entirely into the condition.
    fn try_while(&mut self, body: &[S]) -> bool {
        let ncode = body.iter().take_while(|s| matches!(s, S::Code(_))).count();
        let (code, rest) = body.split_at(ncode);
        let Some(S::If(c, a, e)) = rest.first() else { return false };
        if !(matches!(a.as_slice(), [S::Break]) && e.is_empty()) {
            return false;
        }
        // emit header code into a scratch buffer; it must produce no statements
        let saved_out = std::mem::take(&mut self.out);
        let saved_pending = self.pending.clone();
        for s in code {
            let S::Code(b) = s else { unreachable!() };
            let blk = &self.f.blocks[*b as usize];
            for st in &blk.stmts {
                self.flush_pending_before(st);
                self.stmt(st);
            }
        }
        if !self.out.is_empty() {
            self.out = saved_out;
            self.pending = saved_pending;
            return false;
        }
        self.out = saved_out;
        let cond = negate(self.cond(c)).to_string();
        self.line(&format!("while {cond} do"));
        self.indent += 1;
        self.count_iteration(body);
        self.seq(&rest[1..]);
        self.indent -= 1;
        self.line("end");
        true
    }

    /// Compact trap forms: `oob(len, idx, file, line, col)` for bounds checks and
    /// `trap(msg, file, line, col)` for constant messages with a location.
    fn compact_trap(&mut self, parts: &[TrapPart]) -> bool {
        fn split_loc(s: &str) -> Option<(&str, &str, u32, u32)> {
            let at = s.rfind(" at ")?;
            let (msg, loc) = (&s[..at], &s[at + 4..]);
            let mut it = loc.rsplitn(3, ':');
            let col: u32 = it.next()?.parse().ok()?;
            let line: u32 = it.next()?.parse().ok()?;
            let file = it.next()?;
            Some((msg, file, line, col))
        }
        // merge adjacent constant parts
        let mut merged: Vec<TrapPart> = vec![];
        for p in parts {
            match (merged.last_mut(), p) {
                (Some(TrapPart::Str(a)), TrapPart::Str(b)) => a.push_str(b),
                _ => merged.push(p.clone()),
            }
        }
        match merged.as_slice() {
            [TrapPart::Str(a), TrapPart::Val(len), TrapPart::Str(b), TrapPart::Val(idx), TrapPart::Str(c)]
                if a == "index out of bounds: the len is " && b == " but the index is " =>
            {
                let Some(("", file, line, col)) = split_loc(c) else { return false };
                let (len, idx) = (self.operand(len).to_string(), self.operand(idx).to_string());
                self.line(&format!("oob({len}, {idx}, {}, {line}, {col})", lua_string(file.as_bytes())));
                true
            }
            [TrapPart::Str(m)] => match split_loc(m) {
                Some((msg, file, line, col)) => {
                    self.line(&format!("trap({}, {}, {line}, {col})", lua_string(msg.as_bytes()), lua_string(file.as_bytes())));
                    true
                }
                None => false,
            },
            _ => false,
        }
    }

    fn jump(&mut self, text: &str, last: bool) {
        if last {
            self.line(text);
        } else {
            self.line(&format!("do {text} end"));
        }
    }

    fn s(&mut self, s: &S, last: bool) {
        match s {
            S::Code(b) => {
                let blk = &self.f.blocks[*b as usize];
                for st in &blk.stmts {
                    self.flush_pending_before(st);
                    self.stmt(st);
                }
            }
            S::If(c, a, b) => {
                let c = self.cond(c).to_string();
                self.line(&format!("if {c} then"));
                self.indent += 1;
                self.seq(a);
                self.indent -= 1;
                let mut els = b.as_slice();
                loop {
                    if els.is_empty() {
                        break;
                    }
                    if let [S::If(c2, a2, b2)] = els {
                        let c2 = self.cond(c2).to_string();
                        self.line(&format!("elseif {c2} then"));
                        self.indent += 1;
                        self.seq(a2);
                        self.indent -= 1;
                        els = b2.as_slice();
                    } else {
                        self.line("else");
                        self.indent += 1;
                        self.seq(els);
                        self.indent -= 1;
                        break;
                    }
                }
                self.line("end");
            }
            S::Loop { once: false, body } if self.try_for(body) => {}
            S::Loop { once: false, body } if self.try_while(body) => {}
            S::Loop { once, body } => {
                self.line(if *once { "repeat" } else { "while true do" });
                self.indent += 1;
                if !*once {
                    self.count_iteration(body);
                }
                self.seq(body);
                self.indent -= 1;
                self.line(if *once { "until true" } else { "end" });
            }
            S::Break => self.jump("break", last),
            S::Continue => self.jump("continue", last),
            S::SetLabel(id) => self.line(&format!("lbl = {id}")),
            S::SetSel(id) => self.line(&format!("sel = {id}")),
            S::Return(v) => {
                let es: Vec<String> = v.iter().map(|o| self.operand(o).to_string()).collect();
                let t = if es.is_empty() { "return".to_string() } else { format!("return {}", es.join(", ")) };
                self.jump(&t, last);
            }
            S::Trap(parts) if self.compact_trap(parts) => {}
            S::Trap(parts) => {
                let mut es = Vec::new();
                for p in parts {
                    es.push(match p {
                        TrapPart::Str(s) => lua_string(s.as_bytes()),
                        TrapPart::Val(o) => format!("tostring({})", self.operand(o).to_string()),
                        TrapPart::MemStr(p, l) => {
                            let p = self.operand(p).to_string();
                            let l = self.operand(l).to_string();
                            format!("buffer.readstring(MEM, {p}, {l})")
                        }
                    });
                }
                let msg = if es.is_empty() { "\"panic\"".to_string() } else { es.join(" .. ") };
                self.line(&format!("error({msg}, 0)"));
            }
            // only reached after diverging calls (empty unreachable blocks are pruned)
            S::Unreachable => {}
        }
    }

    pub fn emit(mut self, st: &Structured, header: &str) -> String {
        self.analyze();
        let params: Vec<String> = self
            .f
            .params
            .iter()
            .map(|p| format!("{}: {}", self.vname(*p), ty_name(self.f.ty(*p))))
            .collect();
        let mut out = format!("{header}({})\n", params.join(", "));
        self.color_vars();
        // initialized so reads of uninitialized Rust bytes (e.g. the payload of a `None`) see a
        // number/boolean rather than nil
        let decls: Vec<(String, &str)> = self
            .ncolors
            .iter()
            .enumerate()
            .filter(|(c, _)| self.spill[*c].is_none())
            .map(|(c, t)| (format!("r{c}: {}", ty_name(*t)), if *t == Ty::Bool { "false" } else { "0" }))
            .collect();
        for chunk in decls.chunks(16) {
            let names: Vec<&str> = chunk.iter().map(|d| d.0.as_str()).collect();
            let vals: Vec<&str> = chunk.iter().map(|d| d.1).collect();
            self.line(&format!("local {} = {}", names.join(", "), vals.join(", ")));
        }
        let spilled: Vec<&str> = (0..self.ncolors.len())
            .filter(|c| self.spill[*c].is_some())
            .map(|c| if self.ncolors[c] == Ty::Bool { "false" } else { "0" })
            .collect();
        if !spilled.is_empty() {
            // (in the order of their indices)
            let mut init = vec!["0"; spilled.len()];
            for c in 0..self.ncolors.len() {
                if let Some(i) = self.spill[c] {
                    init[i as usize - 1] = if self.ncolors[c] == Ty::Bool { "false" } else { "0" };
                }
            }
            self.line(&format!("local RS = {{ {} }}", init.join(", ")));
        }
        if st.uses_label_var {
            self.line("local lbl = 0");
        }
        if st.uses_sel_var {
            self.line("local sel = 0");
        }
        // `MEM` is an upvalue: with several loads/stores, a local copy is cheaper (reloaded
        // after calls that may grow the heap)
        let mem_ops: usize = self
            .f
            .blocks
            .iter()
            .flat_map(|b| b.stmts.iter())
            .filter(|s| matches!(s, Stmt::Store { .. } | Stmt::Assign(_, Rv::Load { .. })))
            .count();
        if mem_ops >= 2 {
            self.mem = "M";
            self.line("local M: buffer = MEM");
        }
        if let Some(id) = self.prof {
            self.line(&format!("PF[{}] += 1", 2 * id + 1));
        }
        self.seq(&st.body);
        out.push_str(&self.out);
        out.push_str("end\n");
        out
    }
}

/// Statements (and blocks: each ends in a jump) in `ss`, not counting those inside loops: an
/// estimate of the work one pass through `ss` does. A branch counts half of each arm (the
/// larger arm would make an interpreter's dispatch loop look as costly as its largest case).
pub fn straight_stmts(f: &Function, ss: &[S]) -> usize {
    ss.iter()
        .map(|s| match s {
            S::Code(b) => f.blocks[*b as usize].stmts.len() + 1,
            S::If(_, a, b) => 1 + (straight_stmts(f, a) + straight_stmts(f, b) + 1) / 2,
            S::Loop { once: true, body } => straight_stmts(f, body),
            _ => 0,
        })
        .sum()
}

/// An address for a few accesses at offsets from it: a constant or a name as it is, anything
/// else evaluated once into the local `name` (declared through `decl`).
fn small_base(e: E, name: &str, decl: &mut Vec<(String, String)>) -> impl Fn(u32) -> String + use<> {
    let base = match e {
        E::Num(n) => Err(n),
        E::Name(x) => Ok(x),
        e => {
            decl.push((name.to_string(), e.to_string()));
            Ok(name.to_string())
        }
    };
    move |off: u32| match &base {
        Err(n) => fmt_num(n + off as f64),
        Ok(x) if off == 0 => x.clone(),
        Ok(x) => format!("{x} + {off}"),
    }
}

/// `n` bytes as (offset, bits) pieces: four bytes at a time, then two, then one.
fn small_parts(n: u32) -> Vec<(u32, u32)> {
    let mut out = vec![];
    let mut off = 0;
    for w in [4, 2, 1] {
        while off + w <= n {
            out.push((off, w * 8));
            off += w;
        }
    }
    out
}

/// An expression whose truthiness alone matters (an `if`/`while` condition): if-expressions
/// with a constant arm become `and`/`or`, which Luau compiles to conditional jumps instead of
/// materializing a boolean and testing it.
fn as_condition(e: E) -> E {
    match e {
        E::IfElse(c, a, b) => {
            let c = as_condition(*c);
            match (*a, *b) {
                (a, E::Bool(false)) => bin("and", P_AND, c, as_condition(a)),
                (E::Bool(true), b) => bin("or", P_OR, c, as_condition(b)),
                (E::Bool(false), b) => bin("and", P_AND, negate(c), as_condition(b)),
                (a, E::Bool(true)) => bin("or", P_OR, negate(c), as_condition(a)),
                (a, b) => E::IfElse(Box::new(c), Box::new(a), Box::new(b)),
            }
        }
        E::Un("not", a) => match *a {
            a @ E::IfElse(..) => negate(as_condition(a)),
            a => E::Un("not", Box::new(a)),
        },
        E::Bin(op @ ("and" | "or"), p, a, b) => E::Bin(op, p, Box::new(as_condition(*a)), Box::new(as_condition(*b))),
        e => e,
    }
}

fn negate(e: E) -> E {
    match e {
        E::Bin("==", p, a, b) => E::Bin("~=", p, a, b),
        E::Bin("~=", p, a, b) => E::Bin("==", p, a, b),
        E::Un("not", a) => *a,
        E::Bool(b) => E::Bool(!b),
        e => E::Un("not", Box::new(e)),
    }
}

fn ty_name(t: Ty) -> &'static str {
    match t {
        Ty::Num => "number",
        Ty::Bool => "boolean",
    }
}

fn expr_reads_mem(e: &E) -> bool {
    match e {
        E::Call(f, args) => f.starts_with("buffer.read") || args.iter().any(expr_reads_mem),
        E::Bin(_, _, a, b) => expr_reads_mem(a) || expr_reads_mem(b),
        E::Un(_, a) => expr_reads_mem(a),
        E::IfElse(a, b, c) => expr_reads_mem(a) || expr_reads_mem(b) || expr_reads_mem(c),
        _ => false,
    }
}

fn expr_reads_name(e: &E, n: &str) -> bool {
    match e {
        E::Name(s) => s == n,
        E::Call(_, args) => args.iter().any(|a| expr_reads_name(a, n)),
        E::Bin(_, _, a, b) => expr_reads_name(a, n) || expr_reads_name(b, n),
        E::Un(_, a) => expr_reads_name(a, n),
        E::IfElse(a, b, c) => expr_reads_name(a, n) || expr_reads_name(b, n) || expr_reads_name(c, n),
        _ => false,
    }
}

pub fn lua_string(bytes: &[u8]) -> String {
    let mut s = String::with_capacity(bytes.len() + 2);
    s.push('"');
    for (i, &b) in bytes.iter().enumerate() {
        match b {
            b'"' => s.push_str("\\\""),
            b'\\' => s.push_str("\\\\"),
            b'\n' => s.push_str("\\n"),
            b'\r' => s.push_str("\\r"),
            b'\t' => s.push_str("\\t"),
            0x20..=0x7e => s.push(b as char),
            _ => {
                // shortest decimal escape that a following digit can't extend
                let next_digit = bytes.get(i + 1).is_some_and(|n| n.is_ascii_digit());
                if next_digit {
                    write!(s, "\\{:03}", b).unwrap();
                } else {
                    write!(s, "\\{}", b).unwrap();
                }
            }
        }
    }
    s.push('"');
    s
}

/// Base64 (standard alphabet, no padding).
pub fn base64(bytes: &[u8]) -> String {
    const A: &[u8] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let mut out = String::with_capacity(bytes.len() * 4 / 3 + 4);
    for c in bytes.chunks(3) {
        let n = (c[0] as u32) << 16 | (*c.get(1).unwrap_or(&0) as u32) << 8 | *c.get(2).unwrap_or(&0) as u32;
        let k = c.len() + 1;
        for j in 0..k {
            out.push(A[((n >> (18 - 6 * j)) & 63) as usize] as char);
        }
    }
    out
}
