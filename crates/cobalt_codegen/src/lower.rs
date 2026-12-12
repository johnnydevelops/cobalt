//! LLVM IR function -> LIR function.

use std::rc::Rc;

use cobalt_ll::{self as ll, Arg, BinOp, CastOp, Const, FCmp, ICmp, Module, Op, TV, Type, Value};
use luau_lir::ir::{self as l, Bin, BlockId, Callee as LCallee, IntKind, Mem, Operand, Rv, Stmt, Term, TrapPart, Un, VarId};

use crate::cx::{Cx, FnKind, Sym};
use crate::infer::{self, FnInfo, Sig};
use crate::layout::{Layout, Leaf, int_leaf};

pub type R<T> = Result<T, String>;

/// Calls `FN[f](...)` under pcall: (0, 0, 0, results...) on return, else what `rt_catch` says.
/// A Luau import that calls C code (through the function table): in a function that calls
/// setjmp, a longjmp may come through it.
fn calls_back(name: &str) -> bool {
    name.starts_with("luau::") && name.contains("FN[")
}

pub const PCALL_GLUE: &str = "luau::function(f, ...) local ok, x1, x2, x3, x4 = xpcall(FN[f], rt_trace, ...) if ok then return 0, 0, 0, x1, x2, x3, x4 end return rt_catch(x1) end";

/// The same for a C++ invoke: a longjmp passing through is raised again here, so the call site
/// only tells success (0) from a C++ exception (2). That re-raise was a call at each of
/// llama.cpp's 21,000 invoke sites: 6% of its native code. (In a function with setjmp, the
/// call to this glue is itself protected, as it calls C: the longjmp still reaches a setjmp
/// there.)
pub const PCALL_CXX_GLUE: &str = "luau::function(f, ...) local ok, x1, x2, x3, x4 = xpcall(FN[f], rt_trace, ...) if ok then return 0, 0, 0, x1, x2, x3, x4 end local s, a, b = rt_catch(x1) if s == 1 then rt_longjmp(a, b) end return s, a, b end";

const N: fn(f64) -> Operand = Operand::Num;
const TWO32: f64 = 4294967296.0;

fn ik(bits: u32, signed: bool) -> IntKind {
    IntKind { bits: bits as u8, signed }
}

/// An evaluated call argument: its LLVM type, leaf operands, and (for small integers)
/// whether the operand is in signed form.
#[derive(Clone, Debug)]
pub struct ArgV {
    pub ty: Type,
    pub ops: Vec<Operand>,
    pub signed: bool,
}

pub struct Lower<'a> {
    pub cx: &'a mut Cx,
    pub mods: Rc<Vec<Module>>,
    pub mi: usize,
    pub out: l::Function,
    pub cur: BlockId,
    vars: Vec<Vec<VarId>>,
    info: FnInfo,
    blocks: Vec<BlockId>,
    pub sp_top: VarId,
    pub fp: VarId,
    frame_size: u64,
    frame_align: u64,
    frame_objs: Vec<(u64, u64)>,
    va_param: Option<VarId>,
    dyn_stack: bool,
    ret_signed: bool,
    /// setjmp call sites: (token var, saved SP var, result var, continuation block)
    sj_sites: Vec<(VarId, VarId, VarId, BlockId)>,
    /// The exception object of the landing pad being entered.
    eh_exn: Option<VarId>,
}

impl<'a> Lower<'a> {
    pub fn new(cx: &'a mut Cx, mi: usize, name: String) -> Self {
        let mods = cx.mods.clone();
        let mut out = l::Function::new(name);
        let sp_top = out.new_var(l::Ty::Num);
        let fp = out.new_var(l::Ty::Num);
        let entry = out.new_block();
        out.entry = entry;
        Lower {
            cx,
            mods,
            mi,
            out,
            cur: entry,
            vars: vec![],
            info: FnInfo { types: vec![], signed: vec![], ret_signed: false },
            blocks: vec![],
            sp_top,
            fp,
            frame_size: 0,
            frame_align: 8,
            frame_objs: vec![],
            va_param: None,
            dyn_stack: false,
            ret_signed: false,
            sj_sites: vec![],
            eh_exn: None,
        }
    }

    pub fn lay(&self) -> Layout<'_> {
        Layout { types: &self.mods[self.mi].types }
    }

    // ------------------------------------------------------------------ building

    pub fn push(&mut self, s: Stmt) {
        self.out.blocks[self.cur as usize].stmts.push(s);
    }
    pub fn term(&mut self, t: Term) {
        self.out.blocks[self.cur as usize].term = t;
    }
    pub fn var(&mut self, t: l::Ty) -> VarId {
        self.out.new_var(t)
    }
    pub fn assign(&mut self, t: l::Ty, rv: Rv) -> Operand {
        if let Some(o) = luau_lir::passes::fold_rv(&rv) {
            return o;
        }
        let v = self.var(t);
        self.push(Stmt::Assign(v, rv));
        Operand::Var(v)
    }
    pub fn num(&mut self, rv: Rv) -> Operand {
        self.assign(l::Ty::Num, rv)
    }
    pub fn boolv(&mut self, rv: Rv) -> Operand {
        self.assign(l::Ty::Bool, rv)
    }
    pub fn bin(&mut self, op: Bin, a: Operand, b: Operand) -> Operand {
        let t = match op {
            Bin::Eq | Bin::Ne | Bin::Lt | Bin::Le | Bin::And | Bin::Or => l::Ty::Bool,
            _ => l::Ty::Num,
        };
        self.assign(t, Rv::Bin(op, a, b))
    }
    pub fn un(&mut self, op: Un, a: Operand) -> Operand {
        let t = match op {
            Un::Not | Un::NumToBool => l::Ty::Bool,
            _ => l::Ty::Num,
        };
        self.assign(t, Rv::Un(op, a))
    }
    pub fn select(&mut self, t: l::Ty, c: Operand, a: Operand, b: Operand) -> Operand {
        self.assign(t, Rv::Select(c, a, b))
    }
    pub fn wrap(&mut self, x: Operand, bits: u32, signed: bool) -> Operand {
        if let Operand::Num(n) = x {
            return N(ik(bits, signed).wrap_const(n));
        }
        self.un(Un::Wrap(ik(bits, signed)), x)
    }
    /// Convert a small integer between signed and unsigned canonical forms.
    pub fn conv(&mut self, x: Operand, bits: u32, from: bool, to: bool) -> Operand {
        if from == to { x } else { self.wrap(x, bits, to) }
    }
    pub fn call_ext(&mut self, name: &str, args: Vec<Operand>, rets: &[l::Ty]) -> Vec<Operand> {
        let dests: Vec<VarId> = rets.iter().map(|t| self.var(*t)).collect();
        self.push(Stmt::Call { dests: dests.clone(), callee: LCallee::Extern(name.to_string()), args });
        dests.into_iter().map(Operand::Var).collect()
    }
    pub fn new_block(&mut self) -> BlockId {
        self.out.new_block()
    }

    /// Allocate a frame slot; returns its offset from the frame pointer.
    pub fn alloc_slot(&mut self, size: u64, align: u64) -> u64 {
        let align = align.max(1);
        let off = self.frame_size.div_ceil(align) * align;
        self.frame_size = off + size.max(1);
        self.frame_align = self.frame_align.max(align);
        self.frame_objs.push((off, off + size.max(1)));
        off
    }
    pub fn slot_addr(&mut self, off: u64) -> Operand {
        self.num(Rv::Bin(Bin::Add, Operand::Var(self.fp), N(off as f64)))
    }
    pub fn trap(&mut self, msg: &str) {
        self.term(Term::Trap(vec![TrapPart::Str(msg.to_string())]));
        let b = self.new_block();
        self.cur = b;
    }

    // ------------------------------------------------------------------ memory

    pub fn load_leaf(&mut self, leaf: Leaf, addr: Operand, off: i64, signed: bool) -> Vec<Operand> {
        let off32 = off as i32;
        let ld = |s: &mut Self, mem: Mem, o: i32| -> Operand {
            let t = if mem == Mem::Bool { l::Ty::Bool } else { l::Ty::Num };
            s.assign(t, Rv::Load { mem, addr, off: o })
        };
        match leaf {
            Leaf::Bool => vec![ld(self, Mem::Bool, off32)],
            Leaf::Int(bits) => match bits {
                8 | 16 | 32 => vec![ld(self, Mem::for_int(ik(bits, signed)), off32)],
                _ => {
                    let v = self.load_bytes(addr, off32, (bits as usize).div_ceil(8));
                    let v = if bits % 8 != 0 { self.bin(Bin::BAnd, v, N((1u64 << bits) as f64 - 1.0)) } else { v };
                    vec![self.conv(v, bits, false, signed)]
                }
            },
            Leaf::I64(bits) | Leaf::I128(bits) => {
                // exactly the store size: odd widths (i48, i56...) share bytes with neighbours
                let nlimbs = leaf.width();
                let nbytes = (bits as usize).div_ceil(8);
                let mut v = vec![];
                for i in 0..nlimbs {
                    let start = 4 * i;
                    let x = if start >= nbytes {
                        N(0.0)
                    } else if nbytes - start >= 4 {
                        ld(self, Mem::U32, off32 + start as i32)
                    } else {
                        self.load_bytes(addr, off32 + start as i32, nbytes - start)
                    };
                    v.push(x);
                }
                self.norm_limbs(bits, v)
            }
            Leaf::F32 => vec![ld(self, Mem::F32, off32)],
            Leaf::F64 => vec![ld(self, Mem::F64, off32)],
            Leaf::Ptr => vec![ld(self, Mem::U32, off32)],
        }
    }

    fn load_bytes(&mut self, addr: Operand, off: i32, n: usize) -> Operand {
        let mut acc = N(0.0);
        let mut i = 0;
        while i < n {
            let (mem, sz) = if n - i >= 2 { (Mem::U16, 2) } else { (Mem::U8, 1) };
            let b = self.num(Rv::Load { mem, addr, off: off + i as i32 });
            let b = if i > 0 { self.bin(Bin::Mul, b, N((1u64 << (8 * i)) as f64)) } else { b };
            acc = if i == 0 { b } else { self.bin(Bin::Add, acc, b) };
            i += sz;
        }
        acc
    }

    /// Store the low `n` bytes of an unsigned value.
    fn store_bytes(&mut self, addr: Operand, off: i32, v: Operand, n: usize) {
        let mut i = 0;
        while i < n {
            let (mem, sz) = if n - i >= 2 { (Mem::U16, 2) } else { (Mem::U8, 1) };
            let b = if i == 0 { v } else { self.bin(Bin::Shr, v, N((8 * i) as f64)) };
            self.push(Stmt::Store { mem, addr, off: off + i as i32, val: b });
            i += sz;
        }
    }

    pub fn store_leaf(&mut self, leaf: Leaf, addr: Operand, off: i64, vals: &[Operand], signed: bool) {
        let off32 = off as i32;
        match leaf {
            Leaf::Bool => self.push(Stmt::Store { mem: Mem::Bool, addr, off: off32, val: vals[0] }),
            Leaf::Int(bits) => match bits {
                8 | 16 | 32 => self.push(Stmt::Store { mem: Mem::for_int(ik(bits, signed)), addr, off: off32, val: vals[0] }),
                _ => {
                    let v = self.conv(vals[0], bits, signed, false);
                    self.store_bytes(addr, off32, v, (bits as usize).div_ceil(8));
                }
            },
            Leaf::I64(bits) | Leaf::I128(bits) => {
                let nbytes = (bits as usize).div_ceil(8);
                for (i, v) in vals.iter().enumerate() {
                    let start = 4 * i;
                    if start >= nbytes {
                        break;
                    }
                    let n = (nbytes - start).min(4);
                    if n == 4 {
                        self.push(Stmt::Store { mem: Mem::U32, addr, off: off32 + start as i32, val: *v });
                    } else {
                        self.store_bytes(addr, off32 + start as i32, *v, n);
                    }
                }
            }
            Leaf::F32 => self.push(Stmt::Store { mem: Mem::F32, addr, off: off32, val: vals[0] }),
            Leaf::F64 => self.push(Stmt::Store { mem: Mem::F64, addr, off: off32, val: vals[0] }),
            Leaf::Ptr => self.push(Stmt::Store { mem: Mem::U32, addr, off: off32, val: vals[0] }),
        }
    }

    /// Load a whole value of type `ty`; small scalar integers in the requested form.
    pub fn load(&mut self, ty: &Type, addr: Operand, signed: bool) -> Vec<Operand> {
        let leaves = self.lay().leaves(ty);
        let mut out = vec![];
        for (o, leaf) in leaves {
            out.extend(self.load_leaf(leaf, addr, o as i64, signed));
        }
        out
    }

    pub fn store(&mut self, ty: &Type, addr: Operand, vals: &[Operand], signed: bool) {
        let leaves = self.lay().leaves(ty);
        let mut k = 0;
        for (o, leaf) in leaves {
            let w = leaf.width();
            self.store_leaf(leaf, addr, o as i64, &vals[k..k + w], signed);
            k += w;
        }
    }

    // ------------------------------------------------------------------ wide integers

    /// Clear limb bits above `bits` (canonical zero-extended form).
    pub fn norm_limbs(&mut self, bits: u32, mut v: Vec<Operand>) -> Vec<Operand> {
        for (i, x) in v.iter_mut().enumerate() {
            let lo = 32 * i as u32;
            if lo >= bits {
                *x = N(0.0);
            } else if lo + 32 > bits {
                let m = (1u64 << (bits - lo)) as f64 - 1.0;
                *x = self.bin(Bin::BAnd, *x, N(m));
            }
        }
        v
    }

    /// Sign-extend limbs from `bits` to the full limb width.
    pub fn sext_limbs(&mut self, bits: u32, mut v: Vec<Operand>) -> Vec<Operand> {
        let total = 32 * v.len() as u32;
        if bits >= total {
            return v;
        }
        let top = ((bits - 1) / 32) as usize;
        let tb = bits - 32 * top as u32;
        if tb < 32 {
            let s = self.wrap(v[top], tb, true);
            v[top] = self.wrap(s, 32, false);
        }
        let neg = self.bin(Bin::Le, N(2147483648.0), v[top]);
        let fill = self.select(l::Ty::Num, neg, N(4294967295.0), N(0.0));
        for x in v.iter_mut().skip(top + 1) {
            *x = fill;
        }
        v
    }

    /// Integer of any width as u32 limbs (`n` limbs, zero- or sign-extended).
    pub fn to_limbs(&mut self, bits: u32, v: &[Operand], signed_src: bool, sext: bool, n: usize) -> Vec<Operand> {
        if bits <= 32 {
            let (lo, fill) = if bits == 1 {
                let x = self.un(Un::BoolToNum, v[0]);
                if sext {
                    let f = self.select(l::Ty::Num, v[0], N(4294967295.0), N(0.0));
                    (f, f)
                } else {
                    (x, N(0.0))
                }
            } else if sext {
                let s = self.conv(v[0], bits, signed_src, true);
                let lo = self.wrap(s, 32, false);
                let neg = self.bin(Bin::Lt, s, N(0.0));
                (lo, self.select(l::Ty::Num, neg, N(4294967295.0), N(0.0)))
            } else {
                (self.conv(v[0], bits, signed_src, false), N(0.0))
            };
            let mut out = vec![lo];
            out.resize(n, fill);
            return out;
        }
        let mut out = if sext { self.sext_limbs(bits, v.to_vec()) } else { v.to_vec() };
        let fill = if sext && out.len() < n {
            let top = *out.last().unwrap();
            let neg = self.bin(Bin::Le, N(2147483648.0), top);
            self.select(l::Ty::Num, neg, N(4294967295.0), N(0.0))
        } else {
            N(0.0)
        };
        out.resize(n, fill);
        out.truncate(n);
        out
    }

    fn mul32_inline(&mut self, a: Operand, b: Operand) -> Operand {
        let a0 = self.bin(Bin::BAnd, a, N(65535.0));
        let a1 = self.bin(Bin::Shr, a, N(16.0));
        let b0 = self.bin(Bin::BAnd, b, N(65535.0));
        let p0 = self.bin(Bin::Mul, a0, b);
        let p1 = self.bin(Bin::Mul, a1, b0);
        let p1 = self.bin(Bin::BAnd, p1, N(65535.0));
        let p1 = self.bin(Bin::Mul, p1, N(65536.0));
        let t = self.bin(Bin::Add, p0, p1);
        self.wrap(t, 32, false)
    }

    fn mul64_inline(&mut self, al: Operand, ah: Operand, bl: Operand, bh: Operand) -> Vec<Operand> {
        let a0 = self.bin(Bin::BAnd, al, N(65535.0));
        let a1 = self.bin(Bin::Shr, al, N(16.0));
        let b0 = self.bin(Bin::BAnd, bl, N(65535.0));
        let b1 = self.bin(Bin::Shr, bl, N(16.0));
        let m1 = self.bin(Bin::Mul, a0, b1);
        let m2 = self.bin(Bin::Mul, a1, b0);
        let mid = self.bin(Bin::Add, m1, m2);
        let midlo = self.bin(Bin::BAnd, mid, N(65535.0));
        let p00 = self.bin(Bin::Mul, a0, b0);
        let ml = self.bin(Bin::Mul, midlo, N(65536.0));
        let lofull = self.bin(Bin::Add, p00, ml);
        let lo = self.wrap(lofull, 32, false);
        let d = self.bin(Bin::Sub, lofull, lo);
        let carry = self.bin(Bin::Mul, d, N(1.0 / TWO32));
        let mh = self.bin(Bin::Sub, mid, midlo);
        let mh = self.bin(Bin::Mul, mh, N(1.0 / 65536.0));
        let p11 = self.bin(Bin::Mul, a1, b1);
        let h = self.bin(Bin::Add, p11, mh);
        let h = self.bin(Bin::Add, h, carry);
        let c1 = self.mul32_inline(al, bh);
        let c2 = self.mul32_inline(ah, bl);
        let h = self.bin(Bin::Add, h, c1);
        let h = self.bin(Bin::Add, h, c2);
        vec![lo, self.wrap(h, 32, false)]
    }

    fn shift64_const(&mut self, a: &[Operand], n: u32, kind: u8) -> Vec<Operand> {
        let (lo, hi) = (a[0], a[1]);
        if n == 0 {
            return vec![lo, hi];
        }
        let k = |x: u32| N(x as f64);
        match kind {
            0 if n < 32 => {
                let l = self.bin(Bin::Shl, lo, k(n));
                let h1 = self.bin(Bin::Shl, hi, k(n));
                let h2 = self.bin(Bin::Shr, lo, k(32 - n));
                vec![l, self.bin(Bin::BOr, h1, h2)]
            }
            0 => vec![N(0.0), self.bin(Bin::Shl, lo, k(n - 32))],
            _ if n < 32 => {
                let l1 = self.bin(Bin::Shr, lo, k(n));
                let l2 = self.bin(Bin::Shl, hi, k(32 - n));
                let l = self.bin(Bin::BOr, l1, l2);
                let h = self.bin(if kind == 2 { Bin::Sar } else { Bin::Shr }, hi, k(n));
                vec![l, h]
            }
            1 => vec![self.bin(Bin::Shr, hi, k(n - 32)), N(0.0)],
            _ => vec![self.bin(Bin::Sar, hi, k(n - 32)), self.bin(Bin::Sar, hi, k(31))],
        }
    }

    /// The amount of a shift by a variable, kept within 0..31. A shift by the bit width or more
    /// is poison, but LLVM computes some ahead of the test that discards them (shifts are safe to
    /// speculate), and native code leaves for the interpreter on a `bit32` shift by 32 or more
    /// (see `shift64_var`).
    fn shift_amount(&mut self, y: Operand) -> Operand {
        match y {
            Operand::Num(_) => y,
            _ => self.bin(Bin::BAnd, y, N(31.0)),
        }
    }

    /// Shift by a variable amount `n` (below 64). Every `bit32` shift amount is kept within
    /// 0..31: Luau's native code handles others (as the language does: 32 and up give 0) by
    /// leaving native code for the interpreter, for the rest of the function's call. So the
    /// amount is taken mod 32 (`n - 32` is that for n >= 32), and a shift by `32 - m` is done
    /// as one by 1 and one by `31 - m` (which gives 0 for m = 0, as needed).
    fn shift64_var(&mut self, a: &[Operand], n: Operand, kind: u8) -> Vec<Operand> {
        let (lo, hi) = (a[0], a[1]);
        let small = self.bin(Bin::Lt, n, N(32.0));
        let m = self.bin(Bin::BAnd, n, N(31.0));
        let inv = self.bin(Bin::Sub, N(31.0), m);
        if kind == 0 {
            let l = self.bin(Bin::Shl, lo, m);
            let h1 = self.bin(Bin::Shl, hi, m);
            let lo1 = self.bin(Bin::Shr, lo, N(1.0));
            let h2 = self.bin(Bin::Shr, lo1, inv);
            let h = self.bin(Bin::BOr, h1, h2);
            vec![self.select(l::Ty::Num, small, l, N(0.0)), self.select(l::Ty::Num, small, h, l)]
        } else {
            let sar = kind == 2;
            let l1 = self.bin(Bin::Shr, lo, m);
            let hi1 = self.bin(Bin::Shl, hi, N(1.0));
            let l2 = self.bin(Bin::Shl, hi1, inv);
            let l = self.bin(Bin::BOr, l1, l2);
            let h = self.bin(if sar { Bin::Sar } else { Bin::Shr }, hi, m);
            let hb = if sar { self.bin(Bin::Sar, hi, N(31.0)) } else { N(0.0) };
            vec![self.select(l::Ty::Num, small, l, h), self.select(l::Ty::Num, small, h, hb)]
        }
    }

    /// Arithmetic on integers wider than 32 bits (limb form).
    fn wide_bin(&mut self, op: BinOp, bits: u32, a: Vec<Operand>, b: Vec<Operand>) -> R<Vec<Operand>> {
        use BinOp::*;
        let n = a.len();
        let signed_op = matches!(op, SDiv | SRem | AShr);
        let (a, b) = if signed_op && bits % 32 != 0 {
            let a = self.sext_limbs(bits, a);
            let b = if op == AShr { b } else { self.sext_limbs(bits, b) };
            (a, b)
        } else {
            (a, b)
        };
        let r = match (op, n) {
            (And | Or | Xor, _) => {
                let bop = match op {
                    And => Bin::BAnd,
                    Or => Bin::BOr,
                    _ => Bin::BXor,
                };
                (0..n).map(|i| self.bin(bop, a[i], b[i])).collect()
            }
            (Add, 2) => {
                let t = self.bin(Bin::Add, a[0], b[0]);
                let lo = self.wrap(t, 32, false);
                let d = self.bin(Bin::Sub, t, lo);
                let c = self.bin(Bin::Mul, d, N(1.0 / TWO32));
                let h = self.bin(Bin::Add, a[1], b[1]);
                let h = self.bin(Bin::Add, h, c);
                vec![lo, self.wrap(h, 32, false)]
            }
            (Sub, 2) => {
                let t = self.bin(Bin::Sub, a[0], b[0]);
                let lo = self.wrap(t, 32, false);
                let d = self.bin(Bin::Sub, lo, t);
                let c = self.bin(Bin::Mul, d, N(1.0 / TWO32));
                let h = self.bin(Bin::Sub, a[1], b[1]);
                let h = self.bin(Bin::Sub, h, c);
                vec![lo, self.wrap(h, 32, false)]
            }
            (Mul, 2) => self.mul64_inline(a[0], a[1], b[0], b[1]),
            (UDiv | SDiv | URem | SRem, 2) => {
                let name = match op {
                    UDiv => "udiv64",
                    SDiv => "idiv64",
                    URem => "urem64",
                    _ => "irem64",
                };
                self.call_ext(name, vec![a[0], a[1], b[0], b[1]], &[l::Ty::Num, l::Ty::Num])
            }
            (Shl | LShr | AShr, 2) => {
                let kind = match op {
                    Shl => 0,
                    LShr => 1,
                    _ => 2,
                };
                if let Operand::Num(c) = b[0] {
                    self.shift64_const(&a, c as u32 & 63, kind)
                } else {
                    let amt = self.bin(Bin::BAnd, b[0], N(63.0));
                    self.shift64_var(&a, amt, kind)
                }
            }
            (Shl | LShr | AShr, 4) => {
                let name = match op {
                    Shl => "shl128",
                    LShr => "shr128",
                    _ => "sar128",
                };
                let amt = self.bin(Bin::BAnd, b[0], N(127.0));
                let mut args = a.clone();
                args.push(amt);
                self.call_ext(name, args, &[l::Ty::Num; 4])
            }
            (_, 4) => {
                let name = match op {
                    Add => "add128",
                    Sub => "sub128",
                    Mul => "mul128",
                    UDiv => "udiv128",
                    SDiv => "idiv128",
                    URem => "urem128",
                    SRem => "irem128",
                    o => return Err(format!("unsupported 128-bit operation {o:?}")),
                };
                let mut args = a.clone();
                args.extend(b);
                self.call_ext(name, args, &[l::Ty::Num; 4])
            }
            (o, _) => return Err(format!("unsupported wide operation {o:?}")),
        };
        Ok(self.norm_limbs(bits, r))
    }

    /// Compare wide integers (limbs).
    fn wide_cmp(&mut self, pred: ICmp, bits: u32, a: Vec<Operand>, b: Vec<Operand>) -> Operand {
        let signed = matches!(pred, ICmp::Sgt | ICmp::Sge | ICmp::Slt | ICmp::Sle);
        match pred {
            ICmp::Eq | ICmp::Ne => {
                let mut acc = None;
                for i in 0..a.len() {
                    let e = self.bin(Bin::Eq, a[i], b[i]);
                    acc = Some(match acc {
                        None => e,
                        Some(x) => self.bin(Bin::And, x, e),
                    });
                }
                let e = acc.unwrap();
                if pred == ICmp::Eq { e } else { self.un(Un::Not, e) }
            }
            _ => {
                let (a, b) = if signed { (self.sext_limbs(bits, a), self.sext_limbs(bits, b)) } else { (a, b) };
                // lexicographic from the top limb (signed on the top limb only)
                let (x, y, strict) = match pred {
                    ICmp::Ult | ICmp::Slt => (&a, &b, true),
                    ICmp::Ule | ICmp::Sle => (&a, &b, false),
                    ICmp::Ugt | ICmp::Sgt => (&b, &a, true),
                    _ => (&b, &a, false),
                };
                let (x, y) = (x.clone(), y.clone());
                let n = x.len();
                let mut res = self.bin(if strict { Bin::Lt } else { Bin::Le }, x[0], y[0]);
                for i in 1..n {
                    let (xi, yi) = if i == n - 1 && signed {
                        (self.wrap(x[i], 32, true), self.wrap(y[i], 32, true))
                    } else {
                        (x[i], y[i])
                    };
                    let eq = self.bin(Bin::Eq, xi, yi);
                    let lt = self.bin(Bin::Lt, xi, yi);
                    res = self.select(l::Ty::Bool, eq, res, lt);
                }
                res
            }
        }
    }

    // ------------------------------------------------------------------ values

    fn local_vars(&self, l: u32) -> Vec<Operand> {
        self.vars[l as usize].iter().map(|v| Operand::Var(*v)).collect()
    }

    pub fn is_signed(&self, v: &Value) -> bool {
        match v {
            Value::Local(l) => self.info.signed.get(*l as usize).copied().unwrap_or(false),
            _ => false,
        }
    }

    /// A value's leaf operands in its natural form (constants unsigned).
    pub fn ops(&mut self, ty: &Type, v: &Value) -> R<Vec<Operand>> {
        match v {
            Value::Local(l) => Ok(self.local_vars(*l)),
            Value::Const(c) => self.const_ops(ty, c),
        }
    }

    pub fn const_ops(&mut self, ty: &Type, c: &Const) -> R<Vec<Operand>> {
        let lay = self.lay();
        let rty = lay.resolve(ty).clone();
        let leaves = lay.leaves(ty);
        let zero = |leaves: &[(u64, Leaf)]| -> Vec<Operand> {
            let mut out = vec![];
            for (_, l) in leaves {
                for _ in 0..l.width() {
                    out.push(if *l == Leaf::Bool { Operand::Bool(false) } else { N(0.0) });
                }
            }
            out
        };
        match c {
            Const::Zero | Const::Undef | Const::Poison | Const::Null | Const::None => Ok(zero(&leaves)),
            Const::Struct(fs) | Const::Array(fs) | Const::Vector(fs) => {
                let mut out = vec![];
                for f in fs {
                    out.extend(self.ops(&f.ty, &f.v)?);
                }
                Ok(out)
            }
            Const::Bytes(b) => Ok(b.iter().map(|x| N(*x as f64)).collect()),
            _ if matches!(rty, Type::Struct(..) | Type::Array(..)) => Err(format!("unsupported aggregate constant {c:?}")),
            _ => {
                let vals = self.cx.const_scalar(self.mi, ty, c)?;
                let leaf = leaves.first().map(|l| l.1);
                Ok(vals
                    .into_iter()
                    .map(|x| if leaf == Some(Leaf::Bool) { Operand::Bool(x != 0.0) } else { N(x) })
                    .collect())
            }
        }
    }

    /// A small integer (2..=32 bits) in the requested form.
    pub fn int(&mut self, bits: u32, v: &Value, signed: bool) -> R<Operand> {
        match v {
            Value::Local(l) => {
                let from = self.info.signed[*l as usize];
                let x = Operand::Var(self.vars[*l as usize][0]);
                Ok(self.conv(x, bits, from, signed))
            }
            Value::Const(Const::Int(n)) => Ok(N(ik(bits, signed).wrap_const(*n as f64))),
            Value::Const(c) => {
                let o = self.const_ops(&Type::Int(bits), c)?[0];
                Ok(self.conv(o, bits, false, signed))
            }
        }
    }

    /// Any scalar value as one operand: booleans, small ints (natural form), floats, pointers.
    fn scalar(&mut self, ty: &Type, v: &Value) -> R<Operand> {
        Ok(self.ops(ty, v)?[0])
    }

    /// Define a local from operands. Small integers given in form `signed` are converted.
    fn def(&mut self, res: Option<u32>, ty: &Type, ops: Vec<Operand>, signed: bool) {
        let Some(r) = res else { return };
        let mut ops = ops;
        // (a call through a prototype that doesn't match the function, as configure scripts
        // make on purpose: `char f(); return f();` for a void f): what it didn't return is 0
        let want_n = self.vars[r as usize].len();
        ops.resize(want_n, Operand::Num(0.0));
        if ops.is_empty() {
            return;
        }
        if let Type::Int(bits) = self.lay().resolve(ty).clone() {
            if (2..=32).contains(&bits) {
                let want = self.info.signed[r as usize];
                ops[0] = self.conv(ops[0], bits, signed, want);
            }
        }
        let vars = self.vars[r as usize].clone();
        assert_eq!(vars.len(), ops.len(), "leaf count mismatch defining %{}", r);
        for (v, o) in vars.into_iter().zip(ops) {
            self.push(Stmt::Assign(v, Rv::Use(o)));
        }
    }

    // ------------------------------------------------------------------ function body

    pub fn lower_body(mut self, fi: usize) -> R<l::Function> {
        let mods = self.mods.clone();
        let f = &mods[self.mi].functions[fi];
        let lay = Layout { types: &mods[self.mi].types };
        self.info = infer::analyze(&lay, f);
        self.ret_signed = self.info.ret_signed;
        // variables for every local
        for t in self.info.types.clone() {
            let leaves = lay.leaves(&t);
            let mut vs = vec![];
            for (_, leaf) in leaves {
                for _ in 0..leaf.width() {
                    vs.push(self.out.new_var(leaf.lty()));
                }
            }
            self.vars.push(vs);
        }
        for p in &f.params {
            self.out.params.extend(self.vars[p.local as usize].clone());
        }
        if f.varargs {
            let v = self.var(l::Ty::Num);
            self.out.params.push(v);
            self.va_param = Some(v);
        }
        for (_, leaf) in lay.leaves(&f.ret) {
            for _ in 0..leaf.width() {
                self.out.rets.push(leaf.lty());
            }
        }
        for _ in &f.blocks {
            let b = self.new_block();
            self.blocks.push(b);
        }
        for (bi, b) in f.blocks.iter().enumerate() {
            self.cur = self.blocks[bi];
            for ins in &b.instrs {
                self.instr(f, bi, ins).map_err(|e| format!("{e}\n  in @{} block %{}", f.name, b.name))?;
            }
        }
        self.finish();
        Ok(self.out)
    }

    /// Blocks that resume at the setjmp site whose token is `a` (with value `b`), or else
    /// propagate (status, a, b) as an error. Returns the entry block.
    fn sj_dispatch(&mut self, status: Operand, a: VarId, b: VarId) -> BlockId {
        let sites = self.sj_sites.clone();
        let entry = self.new_block();
        let mut check = entry;
        for (tok, sp, r, site_cont) in &sites {
            let m = self.out.new_var(l::Ty::Bool);
            let hit = self.new_block();
            let next = self.new_block();
            self.out.blocks[check as usize].stmts.push(Stmt::Assign(m, Rv::Bin(Bin::Eq, Operand::Var(a), Operand::Var(*tok))));
            self.out.blocks[check as usize].term = Term::Br(Operand::Var(m), hit, next);
            self.out.blocks[hit as usize].stmts.push(Stmt::SetSp(Operand::Var(*sp)));
            self.out.blocks[hit as usize].stmts.push(Stmt::Assign(*r, Rv::Use(Operand::Var(b))));
            self.out.blocks[hit as usize].term = Term::Goto(*site_cont);
            check = next;
        }
        self.out.blocks[check as usize].stmts.push(Stmt::Call {
            dests: vec![],
            callee: LCallee::Extern("rt_rethrow".into()),
            args: vec![status, Operand::Var(a), Operand::Var(b)],
        });
        self.out.blocks[check as usize].term = Term::Unreachable;
        entry
    }

    /// In a function that calls setjmp, run every call to C code under `pcall`: a longjmp to
    /// one of this function's setjmp sites resumes there; anything else propagates. A longjmp
    /// made directly in this function (after inlining) jumps without raising.
    fn protect_calls(&mut self) {
        let glue = PCALL_GLUE.to_string();
        let mut bi = 0;
        while bi < self.out.blocks.len() {
            let pos = self.out.blocks[bi].stmts.iter().position(|s| match s {
                Stmt::Call { callee: LCallee::Func(_) | LCallee::Indirect(_), .. } => true,
                Stmt::Call { callee: LCallee::Extern(n), .. } => n == "rt_longjmp" || calls_back(n),
                _ => false,
            });
            let Some(i) = pos else {
                bi += 1;
                continue;
            };
            let rest: Vec<Stmt> = self.out.blocks[bi].stmts.split_off(i + 1);
            let Some(Stmt::Call { dests, callee, args }) = self.out.blocks[bi].stmts.pop() else { unreachable!() };
            let term = std::mem::replace(&mut self.out.blocks[bi].term, Term::Unreachable);
            let back = matches!(&callee, LCallee::Extern(n) if calls_back(n));
            if let LCallee::Extern(_) = callee.clone() {
                if back {
                    // a Luau import that calls C code (FN[...]): under pcall too
                    let LCallee::Extern(n) = &callee else { unreachable!() };
                    let code = n.strip_prefix("luau::").unwrap();
                    let glue = format!(
                        "luau::function(...) local ok, x1, x2, x3, x4 = xpcall({code}, rt_trace, ...) if ok then return 0, 0, 0, x1, x2, x3, x4 end return rt_catch(x1) end"
                    );
                    self.protect_one(bi, dests, LCallee::Extern(glue), args, rest, term);
                    bi += 1;
                    continue;
                }
                // local longjmp(token, v)
                let a = self.out.new_var(l::Ty::Num);
                let b = self.out.new_var(l::Ty::Num);
                let z = self.out.new_var(l::Ty::Bool);
                self.out.blocks[bi].stmts.push(Stmt::Assign(a, Rv::Use(args[0])));
                self.out.blocks[bi].stmts.push(Stmt::Assign(z, Rv::Bin(Bin::Eq, args[1], N(0.0))));
                self.out.blocks[bi].stmts.push(Stmt::Assign(b, Rv::Select(Operand::Var(z), N(1.0), args[1])));
                let d = self.sj_dispatch(N(1.0), a, b);
                self.out.blocks[bi].term = Term::Goto(d);
                // whatever followed the longjmp is unreachable
                let dead = self.new_block();
                self.out.blocks[dead as usize].stmts = rest;
                self.out.blocks[dead as usize].term = term;
                bi += 1;
                continue;
            }
            let slot = match callee {
                LCallee::Func(fid) => N(self.cx.slot(fid) as f64),
                LCallee::Indirect(o) => o,
                LCallee::Extern(_) => unreachable!(),
            };
            let mut pargs = vec![slot];
            pargs.extend(args);
            self.protect_one(bi, dests, LCallee::Extern(glue.clone()), pargs, rest, term);
            bi += 1;
        }
    }

    /// The call in block `bi` (already removed) as a protected call through `glue`, which
    /// returns (status, a, b, results...): `rest` and `term` follow it on success.
    fn protect_one(&mut self, bi: usize, dests: Vec<VarId>, glue: LCallee, pargs: Vec<Operand>, rest: Vec<Stmt>, term: Term) {
        let status = self.var(l::Ty::Num);
        let a = self.var(l::Ty::Num);
        let b = self.var(l::Ty::Num);
        let mut all = vec![status, a, b];
        all.extend(dests);
        self.out.blocks[bi].stmts.push(Stmt::Call { dests: all, callee: glue, args: pargs });
        let cont = self.new_block();
        self.out.blocks[cont as usize].stmts = rest;
        self.out.blocks[cont as usize].term = term;
        let ok = self.out.new_var(l::Ty::Bool);
        self.out.blocks[bi].stmts.push(Stmt::Assign(ok, Rv::Bin(Bin::Eq, Operand::Var(status), N(0.0))));
        // status 1 is a longjmp; others (C++ exceptions) propagate
        let check = self.new_block();
        self.out.blocks[bi].term = Term::Br(Operand::Var(ok), cont, check);
        let is_sj = self.out.new_var(l::Ty::Bool);
        let d = self.sj_dispatch(Operand::Var(status), a, b);
        let other = self.sj_dispatch_rethrow(status, a, b);
        self.out.blocks[check as usize].stmts.push(Stmt::Assign(is_sj, Rv::Bin(Bin::Eq, Operand::Var(status), N(1.0))));
        self.out.blocks[check as usize].term = Term::Br(Operand::Var(is_sj), d, other);
    }

    fn sj_dispatch_rethrow(&mut self, status: VarId, a: VarId, b: VarId) -> BlockId {
        let blk = self.new_block();
        self.out.blocks[blk as usize].stmts.push(Stmt::Call {
            dests: vec![],
            callee: LCallee::Extern("rt_rethrow".into()),
            args: vec![Operand::Var(status), Operand::Var(a), Operand::Var(b)],
        });
        self.out.blocks[blk as usize].term = Term::Unreachable;
        blk
    }

    /// Prologue (frame setup) into the entry block; strip unneeded SP restores.
    fn finish(&mut self) {
        if !self.sj_sites.is_empty() {
            self.protect_calls();
            // tokens start out unset: no longjmp can match them yet
            let entry = self.out.entry as usize;
            for (tok, ..) in self.sj_sites.clone() {
                self.out.blocks[entry].stmts.insert(0, Stmt::Assign(tok, Rv::Use(N(0.0))));
            }
        }
        let entry = self.out.entry;
        self.cur = entry;
        let first = if self.blocks.is_empty() { None } else { Some(self.blocks[0]) };
        let uses_frame = self.frame_size > 0;
        if uses_frame || self.dyn_stack {
            self.push(Stmt::GetSp(self.sp_top));
        }
        if uses_frame {
            // frames are multiples of 16 bytes, so the stack pointer stays 16-aligned and a
            // frame aligned to at most 16 needs no rounding
            let size = self.frame_size.div_ceil(self.frame_align) * self.frame_align;
            let size = size.div_ceil(16) * 16;
            let fp_rv = if self.frame_align <= 16 {
                Rv::Bin(Bin::Sub, Operand::Var(self.sp_top), N(size as f64))
            } else {
                let a = self.frame_align as f64;
                let t = self.num(Rv::Bin(Bin::Sub, Operand::Var(self.sp_top), N(size as f64)));
                let t2 = self.num(Rv::Bin(Bin::FloorDiv, t, N(a)));
                Rv::Bin(Bin::Mul, t2, N(a))
            };
            self.push(Stmt::Assign(self.fp, fp_rv));
            self.push(Stmt::SetSp(Operand::Var(self.fp)));
            if self.frame_align <= 16 {
                for (a, b) in &self.frame_objs {
                    self.out.frame_objects.push((self.sp_top, *a as i64 - size as i64, *b as i64 - size as i64));
                }
            }
        }
        // the entry block may have been used for parameter setup already
        if let Some(fb) = first {
            self.term(Term::Goto(fb));
        }
        if !uses_frame && !self.dyn_stack {
            let top = self.sp_top;
            for b in &mut self.out.blocks {
                b.stmts.retain(|s| !matches!(s, Stmt::SetSp(Operand::Var(v)) if *v == top));
            }
        }
    }

    /// The block to branch to for the edge `from -> to`, with phi copies on the edge.
    fn edge(&mut self, f: &ll::Function, from: usize, to: u32) -> R<BlockId> {
        let target = &f.blocks[to as usize];
        let phis: Vec<&ll::Instr> = target.instrs.iter().take_while(|i| matches!(i.op, Op::Phi { .. })).collect();
        if phis.is_empty() {
            return Ok(self.blocks[to as usize]);
        }
        let saved = self.cur;
        let eb = self.new_block();
        self.cur = eb;
        // parallel copy: read every incoming value first
        let mut moves = vec![];
        for p in &phis {
            let Op::Phi { ty, incoming } = &p.op else { unreachable!() };
            let r = p.res.unwrap();
            let Some((v, _)) = incoming.iter().find(|(_, b)| *b as usize == from) else {
                return Err(format!("phi %{} has no incoming value for this edge", f.local_names[r as usize]));
            };
            let ops = match self.lay().resolve(ty).clone() {
                Type::Int(bits) if (2..=32).contains(&bits) => vec![self.int(bits, v, self.info.signed[r as usize])?],
                _ => self.ops(ty, v)?,
            };
            let tmps: Vec<Operand> = ops
                .into_iter()
                .map(|o| match o {
                    Operand::Var(x) => {
                        let t = self.out.ty(x);
                        let nv = self.var(t);
                        self.push(Stmt::Assign(nv, Rv::Use(o)));
                        Operand::Var(nv)
                    }
                    o => o,
                })
                .collect();
            moves.push((r, tmps));
        }
        for (r, tmps) in moves {
            let vars = self.vars[r as usize].clone();
            for (v, o) in vars.into_iter().zip(tmps) {
                self.push(Stmt::Assign(v, Rv::Use(o)));
            }
        }
        self.term(Term::Goto(self.blocks[to as usize]));
        self.cur = saved;
        Ok(eb)
    }

    fn ret(&mut self, ops: Vec<Operand>) {
        self.push(Stmt::SetSp(Operand::Var(self.sp_top)));
        self.term(Term::Return(ops));
    }

    fn instr(&mut self, f: &ll::Function, bi: usize, ins: &ll::Instr) -> R<()> {
        let res = ins.res;
        let rty = res.map(|r| self.info.types[r as usize].clone()).unwrap_or(Type::Void);
        let lay_types = self.mods.clone();
        let lay = Layout { types: &lay_types[self.mi].types };
        match &ins.op {
            Op::Phi { .. } => {}
            Op::Bin { op, flags, ty, a, b } => {
                let r = self.binop(*op, *flags, ty, a, b, res)?;
                let s = res.map(|r| self.info.signed[r as usize]).unwrap_or(false);
                self.def(res, ty, r, s);
            }
            Op::FNeg { ty, a } => {
                let x = self.scalar(ty, a)?;
                let r = self.un(Un::Neg, x);
                self.def(res, ty, vec![r], false);
            }
            Op::ICmp { pred, ty, a, b } => {
                let r = self.icmp(*pred, ty, a, b)?;
                self.def(res, &Type::Int(1), vec![r], false);
            }
            Op::FCmp { pred, ty, a, b } => {
                let x = self.scalar(ty, a)?;
                let y = self.scalar(ty, b)?;
                let r = self.fcmp(*pred, x, y);
                self.def(res, &Type::Int(1), vec![r], false);
            }
            Op::Select { cond, a, b } => {
                let c = self.scalar(&cond.ty, &cond.v)?;
                let want = res.map(|r| self.info.signed[r as usize]).unwrap_or(false);
                let (x, y) = match lay.resolve(&a.ty) {
                    Type::Int(bits) if (2..=32).contains(bits) => (vec![self.int(*bits, &a.v, want)?], vec![self.int(*bits, &b.v, want)?]),
                    _ => (self.ops(&a.ty, &a.v)?, self.ops(&b.ty, &b.v)?),
                };
                let mut out = vec![];
                for (xi, yi) in x.into_iter().zip(y) {
                    let t = self.ty_of(xi);
                    out.push(self.select(t, c, xi, yi));
                }
                self.def(res, &a.ty, out, want);
            }
            Op::Alloca { ty, count, align } => {
                let size = lay.stride(ty);
                let a = (*align as u64).max(lay.size_align(ty).1);
                match &count.v {
                    Value::Const(Const::Int(n)) if bi == 0 => {
                        let off = self.alloc_slot(size * (*n as u64), a);
                        let p = self.slot_addr(off);
                        self.def(res, &Type::Ptr, vec![p], false);
                    }
                    _ => {
                        // dynamic: bump the stack pointer
                        self.dyn_stack = true;
                        let n = match lay.resolve(&count.ty) {
                            Type::Int(b) if *b <= 32 => self.int(*b, &count.v, false)?,
                            _ => self.ops(&count.ty, &count.v)?[0],
                        };
                        let bytes = self.bin(Bin::Mul, n, N(size as f64));
                        let sp = self.var(l::Ty::Num);
                        self.push(Stmt::GetSp(sp));
                        let t = self.bin(Bin::Sub, Operand::Var(sp), bytes);
                        let al = a.max(16) as f64;
                        let t = self.bin(Bin::FloorDiv, t, N(al));
                        let p = self.bin(Bin::Mul, t, N(al));
                        self.push(Stmt::SetSp(p));
                        self.def(res, &Type::Ptr, vec![p], false);
                    }
                }
            }
            Op::Load { ty, ptr, .. } => {
                let p = self.scalar(&Type::Ptr, ptr)?;
                let s = res.map(|r| self.info.signed[r as usize]).unwrap_or(false);
                let v = self.load(ty, p, s);
                self.def(res, ty, v, s);
            }
            Op::Store { val, ptr, .. } => {
                let p = self.scalar(&Type::Ptr, ptr)?;
                let s = self.is_signed(&val.v);
                let v = self.ops(&val.ty, &val.v)?;
                self.store(&val.ty, p, &v, s);
            }
            Op::Gep { src, base, indices, nuw, .. } => {
                let b = self.scalar(&base.ty, &base.v)?;
                let p = self.gep(src, b, indices, *nuw)?;
                self.def(res, &Type::Ptr, vec![p], false);
            }
            Op::Cast { op, flags, val, to } => {
                let (v, s) = self.cast(*op, *flags, val, to, res)?;
                self.def(res, to, v, s);
            }
            Op::Call { ret, fnty, callee, args } => {
                let r = self.call(ret, fnty.as_ref(), callee, args, res)?;
                if let Some((ops, s)) = r {
                    self.def(res, &rty, ops, s);
                }
            }
            Op::Invoke { ret, fnty, callee, args, normal, unwind } => {
                let sp_save = self.var(l::Ty::Num);
                self.push(Stmt::GetSp(sp_save));
                self.dyn_stack = true;
                let r = self.call(ret, fnty.as_ref(), callee, args, res)?;
                // run the call protected: a C++ exception enters the landing pad
                let last = self.out.blocks[self.cur as usize].stmts.last().cloned();
                if let Some(Stmt::Call { dests, callee: lc @ (LCallee::Func(_) | LCallee::Indirect(_)), args: cargs }) = last {
                    self.out.blocks[self.cur as usize].stmts.pop();
                    let slot = match lc {
                        LCallee::Func(fid) => N(self.cx.slot(fid) as f64),
                        LCallee::Indirect(o) => o,
                        LCallee::Extern(_) => unreachable!(),
                    };
                    let status = self.var(l::Ty::Num);
                    let a = self.var(l::Ty::Num);
                    let b = self.var(l::Ty::Num);
                    let mut all = vec![status, a, b];
                    all.extend(dests);
                    let mut pargs = vec![slot];
                    pargs.extend(cargs);
                    self.push(Stmt::Call { dests: all, callee: LCallee::Extern(PCALL_CXX_GLUE.into()), args: pargs });
                    let ok_b = self.new_block();
                    let pad = self.new_block();
                    // (a longjmp passing through was raised again in the glue)
                    let ok = self.bin(Bin::Eq, Operand::Var(status), N(0.0));
                    self.term(Term::Br(ok, ok_b, pad));
                    self.cur = pad;
                    let exn = self.eh_exn_var();
                    self.push(Stmt::Assign(exn, Rv::Use(Operand::Var(a))));
                    self.push(Stmt::SetSp(Operand::Var(sp_save)));
                    let ub = self.edge(f, bi, *unwind)?;
                    self.term(Term::Goto(ub));
                    self.cur = ok_b;
                }
                if let Some((ops, s)) = r {
                    self.def(res, &rty, ops, s);
                }
                let t = self.edge(f, bi, *normal)?;
                self.term(Term::Goto(t));
            }
            Op::LandingPad { cleanup, clauses, .. } => {
                let exn = Operand::Var(self.eh_exn_var());
                let sel = self.var(l::Ty::Num);
                self.push(Stmt::Assign(sel, Rv::Use(N(0.0))));
                let done = self.new_block();
                let mut handled = false;
                for (is_catch, tv) in clauses {
                    if !*is_catch {
                        continue; // exception specifications: treated as cleanups
                    }
                    let ti = self.scalar(&tv.ty, &tv.v)?;
                    if ti == N(0.0) {
                        // catch (...)
                        self.term(Term::Goto(done));
                        handled = true;
                        break;
                    }
                    let can = self.runtime_call("__cobalt_eh_can_catch", vec![ti, exn], 1)?[0];
                    let hit = self.new_block();
                    let next = self.new_block();
                    let m = self.bin(Bin::Ne, can, N(0.0));
                    self.term(Term::Br(m, hit, next));
                    self.cur = hit;
                    self.push(Stmt::Assign(sel, Rv::Use(ti)));
                    self.term(Term::Goto(done));
                    self.cur = next;
                }
                if !handled {
                    if *cleanup {
                        self.term(Term::Goto(done));
                    } else {
                        self.call_ext("rt_rethrow", vec![N(2.0), exn, N(0.0)], &[]);
                        self.term(Term::Unreachable);
                    }
                }
                self.cur = done;
                self.def(res, &rty, vec![exn, Operand::Var(sel)], false);
            }
            Op::Resume { val } => {
                let v = self.ops(&val.ty, &val.v)?;
                self.call_ext("rt_rethrow", vec![N(2.0), v[0], N(0.0)], &[]);
                self.term(Term::Unreachable);
            }
            Op::ExtractValue { agg, idx } => {
                let ops = self.ops(&agg.ty, &agg.v)?;
                let (start, n, _) = lay.leaf_span(&agg.ty, idx);
                self.def(res, &rty, ops[start..start + n].to_vec(), false);
            }
            Op::InsertValue { agg, val, idx } => {
                let mut ops = self.ops(&agg.ty, &agg.v)?;
                let (start, n, fty) = lay.leaf_span(&agg.ty, idx);
                let mut v = self.ops(&val.ty, &val.v)?;
                if let Type::Int(bits) = lay.resolve(&fty) {
                    if (2..=32).contains(bits) {
                        v[0] = self.conv(v[0], *bits, self.is_signed(&val.v), false);
                    }
                }
                ops.splice(start..start + n, v);
                self.def(res, &rty, ops, false);
            }
            Op::Freeze { val } => {
                let v = self.ops(&val.ty, &val.v)?;
                let s = self.is_signed(&val.v);
                self.def(res, &val.ty, v, s);
            }
            Op::VaArg { list, ty } => {
                // list points at a pointer into the argument buffer
                let lp = self.scalar(&list.ty, &list.v)?;
                let cur = self.num(Rv::Load { mem: Mem::U32, addr: lp, off: 0 });
                let (size, align) = lay.size_align(ty);
                let a = align.max(4) as f64;
                let t = self.bin(Bin::Add, cur, N(a - 1.0));
                let t = self.bin(Bin::FloorDiv, t, N(a));
                let p = self.bin(Bin::Mul, t, N(a));
                let next = self.bin(Bin::Add, p, N(size.max(4) as f64));
                self.push(Stmt::Store { mem: Mem::U32, addr: lp, off: 0, val: next });
                let s = res.map(|r| self.info.signed[r as usize]).unwrap_or(false);
                let v = self.load(ty, p, s);
                self.def(res, ty, v, s);
            }
            Op::AtomicRmw { op, ptr, val } => {
                // single-threaded: load, modify, store
                let p = self.scalar(&Type::Ptr, ptr)?;
                let old = self.load(&val.ty, p, false);
                let v = self.ops(&val.ty, &val.v)?;
                let new = self.rmw(*op, &val.ty, old.clone(), v, self.is_signed(&val.v))?;
                self.store(&val.ty, p, &new, false);
                self.def(res, &val.ty, old, false);
            }
            Op::CmpXchg { ptr, cmp, new } => {
                let p = self.scalar(&Type::Ptr, ptr)?;
                let old = self.load(&cmp.ty, p, false);
                let c = self.ops(&cmp.ty, &cmp.v)?;
                let c = self.unsigned_leaves(&cmp.ty, &cmp.v, c);
                let mut eq = None;
                for (o, x) in old.iter().zip(&c) {
                    let e = self.bin(Bin::Eq, *o, *x);
                    eq = Some(match eq {
                        None => e,
                        Some(a) => self.bin(Bin::And, a, e),
                    });
                }
                let eq = eq.unwrap();
                let nv = self.ops(&new.ty, &new.v)?;
                let nv = self.unsigned_leaves(&new.ty, &new.v, nv);
                let mut stored = vec![];
                for (o, x) in old.iter().zip(&nv) {
                    let t = self.ty_of(*x);
                    stored.push(self.select(t, eq, *x, *o));
                }
                self.store(&cmp.ty, p, &stored, false);
                let mut r = old;
                r.push(eq);
                self.def(res, &rty, r, false);
            }
            Op::Fence => {}
            // (vector::scalarize leaves only constant lane indexes)
            Op::ExtractElement { vec, idx } => {
                let Value::Const(Const::Int(k)) = idx.v else { return Err("extractelement with a variable index".into()) };
                let Type::Vector(_, e) = lay.resolve(&vec.ty).clone() else { return Err("extractelement on a non-vector".into()) };
                let w = lay.width(&e);
                let all = self.ops(&vec.ty, &vec.v)?;
                let all = self.unsigned_leaves(&vec.ty, &vec.v, all);
                let lane = all[k as usize * w..(k as usize + 1) * w].to_vec();
                self.def(res, &e, lane, false);
            }
            Op::InsertElement { vec, val, idx } => {
                let Value::Const(Const::Int(k)) = idx.v else { return Err("insertelement with a variable index".into()) };
                let Type::Vector(_, e) = lay.resolve(&vec.ty).clone() else { return Err("insertelement on a non-vector".into()) };
                let w = lay.width(&e);
                let all = self.ops(&vec.ty, &vec.v)?;
                let mut all = self.unsigned_leaves(&vec.ty, &vec.v, all);
                let x = self.ops(&val.ty, &val.v)?;
                let x = self.unsigned_leaves(&val.ty, &val.v, x);
                all.splice(k as usize * w..(k as usize + 1) * w, x);
                self.def(res, &vec.ty, all, false);
            }
            Op::ShuffleVector { .. } => {
                return Err("shufflevector should have been scalarized".into());
            }
            Op::Ret(v) => {
                let ops = match v {
                    None => vec![],
                    Some(tv) => match lay.resolve(&tv.ty) {
                        Type::Int(bits) if (2..=32).contains(bits) => vec![self.int(*bits, &tv.v, self.ret_signed)?],
                        _ => self.ops(&tv.ty, &tv.v)?,
                    },
                };
                self.ret(ops);
            }
            Op::Br(t) => {
                let b = self.edge(f, bi, *t)?;
                self.term(Term::Goto(b));
            }
            Op::CondBr { cond, t, f: e } => {
                let c = self.scalar(&Type::Int(1), cond)?;
                let tb = self.edge(f, bi, *t)?;
                let eb = self.edge(f, bi, *e)?;
                self.term(Term::Br(c, tb, eb));
            }
            Op::Switch { val, default, cases } => {
                let d = self.edge(f, bi, *default)?;
                let mut targets = vec![];
                for (c, t) in cases {
                    targets.push((*c, self.edge(f, bi, *t)?));
                }
                match lay.resolve(&val.ty).clone() {
                    Type::Int(1) => {
                        let c = self.scalar(&val.ty, &val.v)?;
                        let mut tb = d;
                        let mut fb = d;
                        for (k, t) in &targets {
                            if *k & 1 == 1 { tb = *t } else { fb = *t }
                        }
                        self.term(Term::Br(c, tb, fb));
                    }
                    Type::Int(bits) if bits <= 32 => {
                        let s = self.is_signed(&val.v);
                        let x = self.int(bits, &val.v, s)?;
                        let cs = targets.iter().map(|(k, t)| (ik(bits, s).wrap_const(*k as f64), *t)).collect();
                        self.term(Term::Switch(x, cs, d));
                    }
                    Type::Int(bits) => {
                        let x = self.ops(&val.ty, &val.v)?;
                        for (k, t) in targets {
                            let kv = crate::cx::int_limbs(k, int_leaf(bits)).into_iter().map(N).collect();
                            let e = self.wide_cmp(ICmp::Eq, bits, x.clone(), kv);
                            let next = self.new_block();
                            self.term(Term::Br(e, t, next));
                            self.cur = next;
                        }
                        self.term(Term::Goto(d));
                    }
                    t => return Err(format!("switch on {t:?}")),
                }
            }
            Op::IndirectBr { addr, dests } => {
                // computed goto: label addresses are block numbers (see cx::const_scalar)
                let x = self.scalar(&addr.ty, &addr.v)?;
                let mut cases = vec![];
                let mut seen = vec![];
                for d in dests {
                    if seen.contains(d) {
                        continue;
                    }
                    seen.push(*d);
                    cases.push(((*d + 1) as f64, self.edge(f, bi, *d)?));
                }
                let dead = self.new_block();
                self.out.blocks[dead as usize].term = Term::Unreachable;
                self.term(Term::Switch(x, cases, dead));
            }
            Op::Unreachable => self.term(Term::Unreachable),
        }
        Ok(())
    }

    fn eh_exn_var(&mut self) -> VarId {
        if let Some(v) = self.eh_exn {
            return v;
        }
        let v = self.var(l::Ty::Num);
        self.eh_exn = Some(v);
        v
    }

    /// Call a function of Cobalt's runtime libraries (defined in C/C++) by name, with
    /// unsigned integer arguments; returns `nret` results.
    pub fn runtime_call(&mut self, name: &str, args: Vec<Operand>, nret: usize) -> R<Vec<Operand>> {
        let Some((Sym::Func(m, fi), 0)) = self.cx.resolve_sym(self.mi, name) else {
            return Err(format!("{name} is missing: the C++ runtime is not linked"));
        };
        let sig = self.cx_sig(m, fi);
        let fid = self.cx.fn_id(FnKind::Body(m, fi));
        let mut ops = vec![];
        for ((pty, ps), a) in sig.params.iter().zip(args) {
            let a = match self.lay().resolve(pty).clone() {
                Type::Int(bits) if (2..=32).contains(&bits) => self.conv(a, bits, false, *ps),
                _ => a,
            };
            ops.push(a);
        }
        let rets = self.ret_vars(&sig.ret.0);
        self.push(Stmt::Call { dests: rets.clone(), callee: LCallee::Func(fid), args: ops });
        Ok(rets.into_iter().take(nret).map(Operand::Var).collect())
    }

    pub fn va_param(&self) -> Option<VarId> {
        self.va_param
    }
    pub fn set_dyn_stack(&mut self) {
        self.dyn_stack = true;
    }
    /// Compare integers of any width given as operands (small: in the predicate's form).
    pub fn cmp_values(&mut self, pred: ICmp, bits: u32, a: Vec<Operand>, b: Vec<Operand>) -> Operand {
        if bits > 32 {
            return self.wide_cmp(pred, bits, a, b);
        }
        let (op, swap) = match pred {
            ICmp::Eq => (Bin::Eq, false),
            ICmp::Ne => (Bin::Ne, false),
            ICmp::Ult | ICmp::Slt => (Bin::Lt, false),
            ICmp::Ule | ICmp::Sle => (Bin::Le, false),
            ICmp::Ugt | ICmp::Sgt => (Bin::Lt, true),
            ICmp::Uge | ICmp::Sge => (Bin::Le, true),
        };
        if swap { self.bin(op, b[0], a[0]) } else { self.bin(op, a[0], b[0]) }
    }
    pub fn wide(&mut self, op: BinOp, bits: u32, a: Vec<Operand>, b: Vec<Operand>) -> R<Vec<Operand>> {
        self.wide_bin(op, bits, a, b)
    }

    fn unsigned_leaves(&mut self, ty: &Type, v: &Value, mut ops: Vec<Operand>) -> Vec<Operand> {
        if let Type::Int(bits) = self.lay().resolve(ty).clone() {
            if (2..=32).contains(&bits) {
                let s = self.is_signed(v);
                ops[0] = self.conv(ops[0], bits, s, false);
            }
        }
        ops
    }

    pub fn ty_of(&self, o: Operand) -> l::Ty {
        match o {
            Operand::Var(v) => self.out.ty(v),
            Operand::Bool(_) => l::Ty::Bool,
            Operand::Num(_) => l::Ty::Num,
        }
    }

    // ------------------------------------------------------------------ operations

    fn binop(&mut self, op: BinOp, flags: ll::Flags, ty: &Type, a: &Value, b: &Value, res: Option<u32>) -> R<Vec<Operand>> {
        use BinOp::*;
        let rty = self.lay().resolve(ty).clone();
        match rty {
            Type::Int(1) => {
                let x = self.scalar(ty, a)?;
                let y = self.scalar(ty, b)?;
                Ok(vec![match op {
                    And | Mul => self.bin(Bin::And, x, y),
                    Or => self.bin(Bin::Or, x, y),
                    Xor | Add | Sub => {
                        if y == Operand::Bool(true) {
                            self.un(Un::Not, x)
                        } else if x == Operand::Bool(true) {
                            self.un(Un::Not, y)
                        } else {
                            self.bin(Bin::Ne, x, y)
                        }
                    }
                    UDiv | SDiv | Shl | LShr | AShr => x,
                    URem | SRem => Operand::Bool(false),
                    o => return Err(format!("unsupported i1 operation {o:?}")),
                }])
            }
            Type::Int(bits) if bits <= 32 => {
                let d = res.map(|r| self.info.signed[r as usize]).unwrap_or(false);
                Ok(vec![self.small_bin(op, flags, bits, a, b, d)?])
            }
            Type::Int(bits) => {
                let x = self.ops(ty, a)?;
                let y = self.ops(ty, b)?;
                // shift amounts use only the low limb
                self.wide_bin(op, bits, x, y)
            }
            t if t.is_float() => {
                let x = self.scalar(ty, a)?;
                let y = self.scalar(ty, b)?;
                let r = match op {
                    FAdd => self.bin(Bin::Add, x, y),
                    FSub => self.bin(Bin::Sub, x, y),
                    FMul => self.bin(Bin::Mul, x, y),
                    FDiv => self.bin(Bin::Div, x, y),
                    FRem => self.bin(Bin::FMod, x, y),
                    o => return Err(format!("integer operation {o:?} on float")),
                };
                // (a float result is rounded to single precision, unless the program allows
                // more precision: then it stays a double until stored or converted, as with
                // -ffast-math, and no rounding is paid for between operations)
                let round = matches!(t, Type::Float | Type::Half | Type::BFloat) && !(flags.reassoc && matches!(t, Type::Float));
                Ok(vec![if round { self.un(Un::F32Round, r) } else { r }])
            }
            t => Err(format!("binary operation on {t:?}")),
        }
    }

    /// A binary operation on integers of 2..=32 bits; result in form `d`.
    fn small_bin(&mut self, op: BinOp, flags: ll::Flags, bits: u32, a: &Value, b: &Value, d: bool) -> R<Operand> {
        use BinOp::*;
        let nat_a = self.is_signed(a);
        let nat_b = self.is_signed(b);
        let const_b = match b {
            Value::Const(Const::Int(n)) => Some(*n),
            _ => None,
        };
        Ok(match op {
            Add | Sub | Mul => {
                let bop = match op {
                    Add => Bin::Add,
                    Sub => Bin::Sub,
                    _ => Bin::Mul,
                };
                // no overflow in the result's form: exact arithmetic, no wrap
                if (flags.nsw && d) || (flags.nuw && !d) {
                    let x = self.int(bits, a, d)?;
                    let y = self.int(bits, b, d)?;
                    return Ok(self.bin(bop, x, y));
                }
                if op == Mul {
                    let small = |o: &Operand| matches!(o, Operand::Num(n) if n.abs() < 2097152.0);
                    let x = self.int(bits, a, nat_a)?;
                    let y = self.int(bits, b, nat_b)?;
                    if bits <= 16 || small(&x) || small(&y) {
                        let r = self.bin(Bin::Mul, x, y);
                        return Ok(self.wrap(r, bits, d));
                    }
                    let xu = self.conv(x, bits, nat_a, false);
                    let yu = self.conv(y, bits, nat_b, false);
                    let r = self.bin(Bin::IMul32, xu, yu);
                    return Ok(if d || bits < 32 { self.wrap(r, bits, d) } else { r });
                }
                let x = self.int(bits, a, nat_a)?;
                let y = self.int(bits, b, nat_b)?;
                let r = self.bin(bop, x, y);
                self.wrap(r, bits, d)
            }
            UDiv | URem => {
                let x = self.int(bits, a, false)?;
                let y = self.int(bits, b, false)?;
                let r = self.bin(if op == UDiv { Bin::FloorDiv } else { Bin::Mod }, x, y);
                self.conv(r, bits, false, d)
            }
            SDiv | SRem => {
                let x = self.int(bits, a, true)?;
                let y = self.int(bits, b, true)?;
                let r = if op == SDiv {
                    // division by a power of two of a known non-negative... keep exact truncation
                    self.bin(Bin::IDivTrunc, x, y)
                } else {
                    self.bin(Bin::FMod, x, y)
                };
                // INT_MIN / -1 overflows (undefined behaviour): no wrap needed
                self.conv(r, bits, true, d)
            }
            Shl => {
                if let Some(k) = const_b {
                    let k = (k as u32) & 31;
                    if (flags.nsw && d) || (flags.nuw && !d) {
                        let x = self.int(bits, a, d)?;
                        return Ok(self.bin(Bin::Mul, x, N((1u64 << k) as f64)));
                    }
                    if bits < 32 && k + bits <= 32 && !nat_a {
                        let x = self.int(bits, a, false)?;
                        let r = self.bin(Bin::Mul, x, N((1u64 << k) as f64));
                        return Ok(self.wrap(r, bits, d));
                    }
                }
                let x = self.int(bits, a, nat_a)?;
                let y = self.int(bits, b, false)?;
                let y = self.shift_amount(y);
                let r = self.bin(Bin::Shl, x, y);
                if bits < 32 || d { self.wrap(r, bits, d) } else { r }
            }
            LShr => {
                let x = self.int(bits, a, false)?;
                let r = if let Some(k) = const_b {
                    self.bin(Bin::FloorDiv, x, N((1u64 << ((k as u32) & 31)) as f64))
                } else {
                    let y = self.int(bits, b, false)?;
                    let y = self.shift_amount(y);
                    self.bin(Bin::Shr, x, y)
                };
                self.conv(r, bits, false, d)
            }
            AShr => {
                let x = self.int(bits, a, true)?;
                if let Some(k) = const_b {
                    let r = self.bin(Bin::FloorDiv, x, N((1u64 << ((k as u32) & 31)) as f64));
                    return Ok(self.conv(r, bits, true, d));
                }
                let y = self.int(bits, b, false)?;
                let y = self.shift_amount(y);
                let r = self.bin(Bin::Sar, x, y);
                self.wrap(r, bits, d)
            }
            And | Or | Xor => {
                if op == Xor && const_b.is_some_and(|k| ik(bits, false).wrap_const(k as f64) == ik(bits, false).max()) {
                    let x = self.int(bits, a, nat_a)?;
                    let r = self.un(Un::BNot, x);
                    return Ok(if bits < 32 || d { self.wrap(r, bits, d) } else { r });
                }
                if op == Or && flags.disjoint {
                    let x = self.int(bits, a, false)?;
                    let y = self.int(bits, b, false)?;
                    let r = self.bin(Bin::Add, x, y);
                    return Ok(self.conv(r, bits, false, d));
                }
                let bop = match op {
                    And => Bin::BAnd,
                    Or => Bin::BOr,
                    _ => Bin::BXor,
                };
                // `and` with a small non-negative mask fits either form
                if op == And {
                    if let Some(k) = const_b {
                        let m = ik(bits, false).wrap_const(k as f64);
                        if m <= ik(bits, true).max() {
                            let x = self.int(bits, a, nat_a)?;
                            return Ok(self.bin(Bin::BAnd, x, N(m)));
                        }
                    }
                }
                let x = self.int(bits, a, nat_a)?;
                let y = self.int(bits, b, nat_b)?;
                let r = self.bin(bop, x, y);
                let may_have_high_bits = bits < 32 && (nat_a || nat_b || const_b.is_some_and(|k| k < 0));
                if may_have_high_bits || d { self.wrap(r, bits, d) } else { r }
            }
            o => return Err(format!("float operation {o:?} on integers")),
        })
    }

    fn icmp(&mut self, pred: ICmp, ty: &Type, a: &Value, b: &Value) -> R<Operand> {
        let rty = self.lay().resolve(ty).clone();
        let (lop, swap) = match pred {
            ICmp::Eq => (Bin::Eq, false),
            ICmp::Ne => (Bin::Ne, false),
            ICmp::Ult | ICmp::Slt => (Bin::Lt, false),
            ICmp::Ule | ICmp::Sle => (Bin::Le, false),
            ICmp::Ugt | ICmp::Sgt => (Bin::Lt, true),
            ICmp::Uge | ICmp::Sge => (Bin::Le, true),
        };
        let signed = matches!(pred, ICmp::Slt | ICmp::Sle | ICmp::Sgt | ICmp::Sge);
        let (x, y) = match rty {
            Type::Int(1) => {
                let x = self.scalar(ty, a)?;
                let y = self.scalar(ty, b)?;
                if matches!(pred, ICmp::Eq | ICmp::Ne) {
                    (x, y)
                } else {
                    // true is 1 unsigned and -1 signed
                    let xn = self.un(Un::BoolToNum, x);
                    let yn = self.un(Un::BoolToNum, y);
                    if signed { (self.un(Un::Neg, xn), self.un(Un::Neg, yn)) } else { (xn, yn) }
                }
            }
            Type::Int(bits) if bits <= 32 => {
                let form = if matches!(pred, ICmp::Eq | ICmp::Ne) {
                    match (a, b) {
                        (Value::Local(_), _) => self.is_signed(a),
                        _ => self.is_signed(b),
                    }
                } else {
                    signed
                };
                (self.int(bits, a, form)?, self.int(bits, b, form)?)
            }
            Type::Int(bits) => {
                let x = self.ops(ty, a)?;
                let y = self.ops(ty, b)?;
                return Ok(self.wide_cmp(pred, bits, x, y));
            }
            Type::Ptr => {
                let x = self.scalar(ty, a)?;
                let y = self.scalar(ty, b)?;
                // pointers are unsigned numbers; a signed comparison (LLVM folds
                // `(intptr_t)p < 0` into `icmp slt ptr %p, null`) sees the top bit as the sign
                if signed {
                    (self.conv(x, 32, false, true), self.conv(y, 32, false, true))
                } else {
                    // address arithmetic is not wrapped, so a pointer just below null (as
                    // `container_of(NULL, ...)` makes, which list walks compare against) is a
                    // negative number: wrap it before comparing with such a constant
                    let high = |o: &Operand| matches!(o, Operand::Num(n) if *n >= 2147483648.0);
                    match (high(&x), high(&y)) {
                        (false, true) => (self.wrap(x, 32, false), y),
                        (true, false) => (x, self.wrap(y, 32, false)),
                        _ => (x, y),
                    }
                }
            }
            t => return Err(format!("icmp on {t:?}")),
        };
        Ok(if swap { self.bin(lop, y, x) } else { self.bin(lop, x, y) })
    }

    fn fcmp(&mut self, pred: FCmp, x: Operand, y: Operand) -> Operand {
        use FCmp::*;
        match pred {
            False => Operand::Bool(false),
            True => Operand::Bool(true),
            Oeq => self.bin(Bin::Eq, x, y),
            Olt => self.bin(Bin::Lt, x, y),
            Ole => self.bin(Bin::Le, x, y),
            Ogt => self.bin(Bin::Lt, y, x),
            Oge => self.bin(Bin::Le, y, x),
            One => {
                let a = self.bin(Bin::Lt, x, y);
                let b = self.bin(Bin::Lt, y, x);
                self.bin(Bin::Or, a, b)
            }
            Une => self.bin(Bin::Ne, x, y),
            Ult => {
                let t = self.bin(Bin::Le, y, x);
                self.un(Un::Not, t)
            }
            Ule => {
                let t = self.bin(Bin::Lt, y, x);
                self.un(Un::Not, t)
            }
            Ugt => {
                let t = self.bin(Bin::Le, x, y);
                self.un(Un::Not, t)
            }
            Uge => {
                let t = self.bin(Bin::Lt, x, y);
                self.un(Un::Not, t)
            }
            Ueq => {
                let a = self.bin(Bin::Lt, x, y);
                let b = self.bin(Bin::Lt, y, x);
                let o = self.bin(Bin::Or, a, b);
                self.un(Un::Not, o)
            }
            Ord => {
                let a = self.bin(Bin::Eq, x, x);
                let b = self.bin(Bin::Eq, y, y);
                self.bin(Bin::And, a, b)
            }
            Uno => {
                let a = self.bin(Bin::Ne, x, x);
                let b = self.bin(Bin::Ne, y, y);
                self.bin(Bin::Or, a, b)
            }
        }
    }

    fn rmw(&mut self, op: ll::RmwOp, ty: &Type, old: Vec<Operand>, v: Vec<Operand>, vsigned: bool) -> R<Vec<Operand>> {
        use ll::RmwOp::*;
        let rty = self.lay().resolve(ty).clone();
        match rty {
            Type::Int(bits) if bits <= 32 && bits > 1 => {
                let x = old[0];
                let y = self.conv(v[0], bits, vsigned, false);
                let r = match op {
                    Xchg => y,
                    Add => {
                        let t = self.bin(Bin::Add, x, y);
                        self.wrap(t, bits, false)
                    }
                    Sub => {
                        let t = self.bin(Bin::Sub, x, y);
                        self.wrap(t, bits, false)
                    }
                    And => self.bin(Bin::BAnd, x, y),
                    Or => self.bin(Bin::BOr, x, y),
                    Xor => self.bin(Bin::BXor, x, y),
                    Nand => {
                        let t = self.bin(Bin::BAnd, x, y);
                        let t = self.un(Un::BNot, t);
                        self.wrap(t, bits, false)
                    }
                    UMax => self.bin(Bin::Max, x, y),
                    UMin => self.bin(Bin::Min, x, y),
                    Max | Min => {
                        let xs = self.wrap(x, bits, true);
                        let ys = self.wrap(y, bits, true);
                        let t = self.bin(if op == Max { Bin::Max } else { Bin::Min }, xs, ys);
                        self.wrap(t, bits, false)
                    }
                    o => return Err(format!("atomicrmw {o:?} on integers")),
                };
                Ok(vec![r])
            }
            Type::Int(bits) if bits > 32 => match op {
                Xchg => Ok(v),
                Add => self.wide_bin(BinOp::Add, bits, old, v),
                Sub => self.wide_bin(BinOp::Sub, bits, old, v),
                And => self.wide_bin(BinOp::And, bits, old, v),
                Or => self.wide_bin(BinOp::Or, bits, old, v),
                Xor => self.wide_bin(BinOp::Xor, bits, old, v),
                o => Err(format!("atomicrmw {o:?} on wide integers")),
            },
            _ => match op {
                Xchg => Ok(v),
                FAdd => Ok(vec![self.bin(Bin::Add, old[0], v[0])]),
                FSub => Ok(vec![self.bin(Bin::Sub, old[0], v[0])]),
                FMax => Ok(vec![self.call_ext("fmax", vec![old[0], v[0]], &[l::Ty::Num])[0]]),
                FMin => Ok(vec![self.call_ext("fmin", vec![old[0], v[0]], &[l::Ty::Num])[0]]),
                o => Err(format!("atomicrmw {o:?} on {ty:?}")),
            },
        }
    }

    fn gep(&mut self, src: &Type, base: Operand, indices: &[TV], nuw: bool) -> R<Operand> {
        let lay_mods = self.mods.clone();
        let lay = Layout { types: &lay_mods[self.mi].types };
        let mut addr = base;
        let mut off: f64 = 0.0;
        let mut t = src.clone();
        for (k, idx) in indices.iter().enumerate() {
            let (stride, next) = if k == 0 {
                (lay.stride(&t), t.clone())
            } else {
                let rt = lay.resolve(&t).clone();
                match &rt {
                    Type::Struct(..) => {
                        let Value::Const(c) = &idx.v else { return Err("non-constant struct index".into()) };
                        let i = match c {
                            Const::Int(n) => *n as usize,
                            _ => 0,
                        };
                        off += lay.field_offset(&rt, i) as f64;
                        t = lay.field_type(&rt, i);
                        continue;
                    }
                    Type::Array(_, e) | Type::Vector(_, e) => (lay.stride(e), (**e).clone()),
                    other => return Err(format!("getelementptr into {other:?}")),
                }
            };
            match &idx.v {
                Value::Const(Const::Int(n)) => off += *n as f64 * stride as f64,
                Value::Const(Const::Zero) | Value::Const(Const::Null) => {}
                v => {
                    let i = match lay.resolve(&idx.ty) {
                        // `nuw`: the offset is non-negative, so either form is the same value
                        Type::Int(b) if *b <= 32 && nuw => self.int(*b, v, self.is_signed(v))?,
                        Type::Int(b) if *b <= 32 => self.int(*b, v, true)?,
                        Type::Int(_) => {
                            let o = self.ops(&idx.ty, v)?[0];
                            self.wrap(o, 32, true)
                        }
                        t => return Err(format!("getelementptr index of type {t:?}")),
                    };
                    let term = if stride == 1 { i } else { self.bin(Bin::Mul, i, N(stride as f64)) };
                    addr = self.bin(Bin::Add, addr, term);
                }
            }
            t = next;
        }
        Ok(if off != 0.0 { self.bin(Bin::Add, addr, N(off)) } else { addr })
    }

    fn cast(&mut self, op: CastOp, _flags: ll::Flags, val: &TV, to: &Type, res: Option<u32>) -> R<(Vec<Operand>, bool)> {
        let lay_mods = self.mods.clone();
        let lay = Layout { types: &lay_mods[self.mi].types };
        let from = lay.resolve(&val.ty).clone();
        let to_r = lay.resolve(to).clone();
        let d = res.map(|r| self.info.signed[r as usize]).unwrap_or(false);
        let nat = self.is_signed(&val.v);
        Ok(match op {
            CastOp::Trunc => {
                let Type::Int(fb) = from else { return Err("trunc of non-integer".into()) };
                let Type::Int(tb) = to_r else { return Err("trunc to non-integer".into()) };
                let v = self.ops(&val.ty, &val.v)?;
                if tb == 1 {
                    let lo = if fb <= 32 { v[0] } else { v[0] };
                    let b = self.bin(Bin::BAnd, lo, N(1.0));
                    (vec![self.bin(Bin::Ne, b, N(0.0))], false)
                } else if tb <= 32 {
                    let lo = v[0];
                    let from_signed = fb <= 32 && nat;
                    if fb <= 32 && fb == tb {
                        (vec![lo], from_signed)
                    } else if tb == 32 && fb > 32 {
                        (vec![self.conv(lo, 32, false, d)], d)
                    } else {
                        (vec![self.wrap(lo, tb, d)], d)
                    }
                } else {
                    let n = lay.width(to);
                    let mut limbs = v;
                    limbs.truncate(n);
                    (self.norm_limbs(tb, limbs), false)
                }
            }
            CastOp::ZExt | CastOp::SExt => {
                let Type::Int(fb) = from else { return Err("extension of non-integer".into()) };
                let Type::Int(tb) = to_r else { return Err("extension to non-integer".into()) };
                let sext = op == CastOp::SExt;
                let v = self.ops(&val.ty, &val.v)?;
                if tb <= 32 {
                    if fb == 1 {
                        let r = if sext {
                            self.select(l::Ty::Num, v[0], N(if d { -1.0 } else { ik(tb, false).max() }), N(0.0))
                        } else {
                            self.un(Un::BoolToNum, v[0])
                        };
                        (vec![r], d)
                    } else if sext {
                        let s = self.int(fb, &val.v, true)?;
                        (vec![s], true)
                    } else {
                        // a zero-extended value is valid in both forms of the wider type
                        let u = self.int(fb, &val.v, false)?;
                        (vec![u], d)
                    }
                } else {
                    let n = lay.width(to);
                    let limbs = self.to_limbs(fb, &v, nat, sext, n);
                    (self.norm_limbs(tb, limbs), false)
                }
            }
            CastOp::PtrToInt => {
                let p = self.scalar(&val.ty, &val.v)?;
                match to_r {
                    Type::Int(tb) if tb <= 32 => {
                        let p = if tb < 32 { self.wrap(p, tb, false) } else { p };
                        (vec![p], false)
                    }
                    Type::Int(tb) => {
                        let n = lay.width(to);
                        let mut v = vec![p];
                        v.resize(n, N(0.0));
                        (self.norm_limbs(tb, v), false)
                    }
                    t => return Err(format!("ptrtoint to {t:?}")),
                }
            }
            CastOp::IntToPtr => {
                let Type::Int(fb) = from else { return Err("inttoptr of non-integer".into()) };
                let p = if fb <= 32 { self.int(fb, &val.v, false)? } else { self.ops(&val.ty, &val.v)?[0] };
                (vec![p], false)
            }
            CastOp::BitCast | CastOp::AddrSpaceCast => {
                let v = self.ops(&val.ty, &val.v)?;
                match (&from, &to_r) {
                    (a, b) if a == b => (v, nat),
                    (Type::Ptr, Type::Ptr) => (v, false),
                    (Type::Float, Type::Int(32)) => {
                        let r = self.call_ext("f32_bits", vec![v[0]], &[l::Ty::Num])[0];
                        (vec![r], false)
                    }
                    (Type::Int(32), Type::Float) => {
                        let u = self.int(32, &val.v, false)?;
                        (self.call_ext("bits_f32", vec![u], &[l::Ty::Num]), false)
                    }
                    (Type::Double, Type::Int(64)) => (self.call_ext("f64_bits", vec![v[0]], &[l::Ty::Num, l::Ty::Num]), false),
                    (Type::Int(64), Type::Double) => (self.call_ext("bits_f64", vec![v[0], v[1]], &[l::Ty::Num]), false),
                    (a, b) if lay.leaves(a).iter().map(|l| l.1).collect::<Vec<_>>() == lay.leaves(b).iter().map(|l| l.1).collect::<Vec<_>>() => (v, false),
                    (a, b) => return Err(format!("unsupported bitcast {a:?} -> {b:?}")),
                }
            }
            CastOp::FPTrunc => {
                let x = self.scalar(&val.ty, &val.v)?;
                let r = if matches!(to_r, Type::Float | Type::Half | Type::BFloat) { self.un(Un::F32Round, x) } else { x };
                (vec![r], false)
            }
            CastOp::FPExt => (vec![self.scalar(&val.ty, &val.v)?], false),
            CastOp::FPToSI | CastOp::FPToUI => {
                let x = self.scalar(&val.ty, &val.v)?;
                let signed = op == CastOp::FPToSI;
                match to_r {
                    Type::Int(1) => {
                        let t = self.un(Un::Trunc, x);
                        (vec![self.bin(Bin::Ne, t, N(0.0))], false)
                    }
                    Type::Int(tb) if tb <= 32 => {
                        // out-of-range conversions are poison: plain truncation
                        let t = self.un(Un::Trunc, x);
                        (vec![t], signed)
                    }
                    Type::Int(tb) if tb <= 64 => {
                        let r = self.call_ext(if signed { "ftoi64" } else { "ftou64" }, vec![x], &[l::Ty::Num, l::Ty::Num]);
                        (self.norm_limbs(tb, r), false)
                    }
                    Type::Int(tb) => {
                        let r = self.call_ext("ftoi128", vec![x, Operand::Bool(signed)], &[l::Ty::Num; 4]);
                        (self.norm_limbs(tb, r), false)
                    }
                    t => return Err(format!("float to {t:?}")),
                }
            }
            CastOp::SIToFP | CastOp::UIToFP => {
                let signed = op == CastOp::SIToFP;
                let Type::Int(fb) = from else { return Err("int-to-float of non-integer".into()) };
                let x = if fb == 1 {
                    let b = self.scalar(&val.ty, &val.v)?;
                    let n = self.un(Un::BoolToNum, b);
                    if signed { self.un(Un::Neg, n) } else { n }
                } else if fb <= 32 {
                    self.int(fb, &val.v, signed)?
                } else if fb <= 64 {
                    let v = self.ops(&val.ty, &val.v)?;
                    let v = if signed { self.sext_limbs(fb, v) } else { v };
                    self.call_ext(if signed { "i64tof" } else { "u64tof" }, v, &[l::Ty::Num])[0]
                } else {
                    let mut v = self.ops(&val.ty, &val.v)?;
                    if signed {
                        v = self.sext_limbs(fb, v);
                    }
                    v.push(Operand::Bool(signed));
                    self.call_ext("i128tof", v, &[l::Ty::Num])[0]
                };
                let r = if matches!(to_r, Type::Float | Type::Half | Type::BFloat) && fb > 24 { self.un(Un::F32Round, x) } else { x };
                (vec![r], false)
            }
        })
    }

    // ------------------------------------------------------------------ calls

    fn arg_values(&mut self, args: &[Arg]) -> R<Vec<ArgV>> {
        let mut out = vec![];
        for a in args {
            if let Some(bt) = &a.byval {
                // the callee owns a copy
                let lay = self.lay();
                let (size, align) = lay.size_align(bt);
                let off = self.alloc_slot(size, align);
                let dst = self.slot_addr(off);
                let src = self.scalar(&a.tv.ty, &a.tv.v)?;
                self.push(Stmt::Copy { dst, src, len: N(size as f64) });
                out.push(ArgV { ty: Type::Ptr, ops: vec![dst], signed: false });
                continue;
            }
            let ops = self.ops(&a.tv.ty, &a.tv.v)?;
            out.push(ArgV { ty: a.tv.ty.clone(), ops, signed: self.is_signed(&a.tv.v) });
        }
        Ok(out)
    }

    /// Convert an argument's small-integer leaf to the wanted form.
    pub fn arg_as(&mut self, a: &ArgV, signed: bool) -> Vec<Operand> {
        let mut ops = a.ops.clone();
        if let Type::Int(bits) = self.lay().resolve(&a.ty).clone() {
            if (2..=32).contains(&bits) {
                ops[0] = self.conv(ops[0], bits, a.signed, signed);
            }
        }
        ops
    }

    /// Store variadic arguments into a frame buffer; returns its address.
    fn va_buffer(&mut self, extra: &[ArgV]) -> Operand {
        if extra.is_empty() {
            return N(0.0);
        }
        let lay_mods = self.mods.clone();
        let lay = Layout { types: &lay_mods[self.mi].types };
        let mut offs = vec![];
        let mut size = 0u64;
        let mut align = 4u64;
        for a in extra {
            let (s, al) = lay.size_align(&a.ty);
            let al = al.max(4);
            size = size.div_ceil(al) * al;
            offs.push(size);
            size += s.max(4);
            align = align.max(al);
        }
        let base = self.alloc_slot(size, align);
        let p = self.slot_addr(base);
        for (a, o) in extra.iter().zip(offs) {
            let v = self.arg_as(a, false);
            let leaves = lay.leaves(&a.ty);
            let mut k = 0;
            for (lo, leaf) in leaves {
                let w = leaf.width();
                self.store_leaf(leaf, p, (o + lo) as i64, &v[k..k + w], false);
                k += w;
            }
        }
        p
    }

    /// Lower a call; returns result operands and their form (for small integers).
    fn call(&mut self, ret: &Type, fnty: Option<&Type>, callee: &ll::Callee, args: &[Arg], res: Option<u32>) -> R<Option<(Vec<Operand>, bool)>> {
        let ret_ty = match fnty {
            Some(Type::Func(r, _, _)) => (**r).clone(),
            _ => ret.clone(),
        };
        match callee {
            ll::Callee::Global(name) if name.starts_with("llvm.") => {
                let av = self.arg_values(args)?;
                let want = res.map(|r| self.info.signed[r as usize]).unwrap_or(false);
                crate::intrinsics::intrinsic(self, name, &av, &ret_ty, want)
            }
            ll::Callee::Global(name) => match self.cx.resolve_sym(self.mi, name) {
                Some((Sym::Func(cm, cf), 0)) => {
                    let av = self.arg_values(args)?;
                    let sig = self.cx_sig(cm, cf);
                    let fid = self.cx.fn_id(FnKind::Body(cm, cf));
                    let mut ops = vec![];
                    for (i, (pty, ps)) in sig.params.iter().enumerate() {
                        match av.get(i) {
                            Some(a) => ops.extend(self.arg_as(a, *ps)),
                            None => {
                                // fewer arguments than parameters (old-style C): pass zeros
                                let z = self.const_ops(pty, &Const::Zero)?;
                                ops.extend(z);
                            }
                        }
                    }
                    if sig.varargs {
                        let extra = av.get(sig.params.len()..).unwrap_or(&[]).to_vec();
                        ops.push(self.va_buffer(&extra));
                    }
                    let rets = self.ret_vars(&sig.ret.0);
                    self.push(Stmt::Call { dests: rets.clone(), callee: LCallee::Func(fid), args: ops });
                    Ok(Some((rets.into_iter().map(Operand::Var).collect(), sig.ret.1)))
                }
                Some((s, off)) => {
                    let addr = self.cx.sym_value(s) + off as f64;
                    self.indirect(&ret_ty, fnty, N(addr), args)
                }
                // __cobalt_setjmp: setjmp for headers that cannot include <setjmp.h> (it
                // takes any pointer to a jmp_buf)
                None if matches!(name.as_str(), "setjmp" | "_setjmp" | "sigsetjmp" | "__sigsetjmp" | "__cobalt_setjmp") => {
                    let buf = self.scalar(&args[0].tv.ty, &args[0].tv.v)?;
                    let tok = self.var(l::Ty::Num);
                    let sp = self.var(l::Ty::Num);
                    let r = self.var(l::Ty::Num);
                    let t = self.call_ext("rt_sjtok", vec![], &[l::Ty::Num])[0];
                    self.push(Stmt::Assign(tok, Rv::Use(t)));
                    self.push(Stmt::Store { mem: Mem::U32, addr: buf, off: 0, val: Operand::Var(tok) });
                    self.push(Stmt::GetSp(sp));
                    self.push(Stmt::Assign(r, Rv::Use(N(0.0))));
                    let cont = self.new_block();
                    self.term(Term::Goto(cont));
                    self.cur = cont;
                    self.sj_sites.push((tok, sp, r, cont));
                    Ok(Some((vec![Operand::Var(r)], true)))
                }
                None if matches!(name.as_str(), "longjmp" | "_longjmp" | "siglongjmp") => {
                    let buf = self.scalar(&args[0].tv.ty, &args[0].tv.v)?;
                    let v = self.int(32, &args[1].tv.v, true)?;
                    let tok = self.num(Rv::Load { mem: Mem::U32, addr: buf, off: 0 });
                    self.call_ext("rt_longjmp", vec![tok, v], &[]);
                    self.term(Term::Unreachable);
                    let b = self.new_block();
                    self.cur = b;
                    Ok(Some((vec![], false)))
                }
                None => {
                    let av = self.arg_values(args)?;
                    let want = res.map(|r| self.info.signed[r as usize]).unwrap_or(false);
                    match crate::intrinsics::builtin(self, name, &av, &ret_ty, want)? {
                        Some(r) => Ok(Some(r)),
                        // an undefined weak function: programs check it is non-null first
                        None if self.cx.is_extern_weak(self.mi, name) => {
                            self.trap(&format!("call to undefined weak function {name}"));
                            Ok(Some((self.const_ops(&ret_ty, &Const::Zero)?, false)))
                        }
                        None => Err(format!("undefined function: {name}")),
                    }
                }
            },
            ll::Callee::Value(v) => {
                let p = self.scalar(&Type::Ptr, v)?;
                self.indirect(&ret_ty, fnty, p, args)
            }
            ll::Callee::Asm(code) => {
                // nothing but whitespace and comments: a compiler barrier, as an empty asm
                let only_comments = code.lines().all(|l| {
                    let t = l.trim();
                    t.is_empty() || t.starts_with('#') || t.starts_with("//") || (t.starts_with("/*") && t.ends_with("*/"))
                });
                if only_comments {
                    // an empty asm is an optimization barrier: outputs tied to inputs
                    // (`"+r"(x)`) come back unchanged, in order
                    if ret_ty == Type::Void {
                        return Ok(None);
                    }
                    let lay_mods = self.mods.clone();
                    let lay = Layout { types: &lay_mods[self.mi].types };
                    let outs: Vec<Type> = match lay.resolve(&ret_ty) {
                        Type::Struct(fs, _) => fs.clone(),
                        _ => vec![ret_ty.clone()],
                    };
                    let mut ops = vec![];
                    for (k, t) in outs.iter().enumerate() {
                        match args.get(k) {
                            Some(a) if lay.width(&a.tv.ty) == lay.width(t) => {
                                let v = self.ops(&a.tv.ty, &a.tv.v)?;
                                let v = self.unsigned_leaves(&a.tv.ty, &a.tv.v, v);
                                ops.extend(v);
                            }
                            _ => ops.extend(self.const_ops(t, &Const::Zero)?),
                        }
                    }
                    Ok(Some((ops, false)))
                } else {
                    Err(format!("inline assembly is not supported: {code:?}"))
                }
            }
        }
    }

    /// Call through a function pointer (table slot) with the canonical ABI.
    fn indirect(&mut self, ret_ty: &Type, fnty: Option<&Type>, slot: Operand, args: &[Arg]) -> R<Option<(Vec<Operand>, bool)>> {
        let av = self.arg_values(args)?;
        let (nfixed, va) = match fnty {
            Some(Type::Func(_, ps, va)) => (ps.len(), *va),
            _ => (av.len(), false),
        };
        // the canonical ABI of function pointers: small integers in signed form (C's `int`)
        let mut ops = vec![];
        for a in av.iter().take(nfixed) {
            ops.extend(self.arg_as(a, true));
        }
        if va {
            let extra = av[nfixed.min(av.len())..].to_vec();
            ops.push(self.va_buffer(&extra));
        }
        let rets = self.ret_vars(ret_ty);
        self.push(Stmt::Call { dests: rets.clone(), callee: LCallee::Indirect(slot), args: ops });
        Ok(Some((rets.into_iter().map(Operand::Var).collect(), true)))
    }

    pub fn ret_vars(&mut self, ty: &Type) -> Vec<VarId> {
        let leaves = self.lay().leaves(ty);
        let mut out = vec![];
        for (_, leaf) in leaves {
            for _ in 0..leaf.width() {
                out.push(self.var(leaf.lty()));
            }
        }
        out
    }

    pub fn cx_sig(&mut self, mi: usize, fi: usize) -> Sig {
        crate::sig(self.cx, mi, fi)
    }

    // ------------------------------------------------------------------ wrappers

    /// Build a wrapper around function body (mi, fi). `abi` chooses how the wrapper's own
    /// parameters and results look: canonical (table thunks) or Luau-facing (exports).
    pub fn lower_wrapper(mut self, mi: usize, fi: usize, export: bool) -> R<l::Function> {
        let mods = self.mods.clone();
        let f = &mods[mi].functions[fi];
        let sig = self.cx_sig(mi, fi);
        let lay = Layout { types: &mods[mi].types };
        let body = self.new_block();
        self.term(Term::Goto(body));
        self.cur = body;
        let mut args = vec![];
        for (pty, ps) in &sig.params {
            let leaves = lay.leaves(pty);
            if export {
                match leaves.as_slice() {
                    [(_, Leaf::Int(bits))] => {
                        let v = self.var(l::Ty::Num);
                        self.out.params.push(v);
                        let x = self.wrap(Operand::Var(v), *bits, true);
                        args.push(self.conv(x, *bits, true, *ps));
                    }
                    [(_, Leaf::I64(bits))] => {
                        let v = self.var(l::Ty::Num);
                        self.out.params.push(v);
                        let r = self.call_ext("ftoi64", vec![Operand::Var(v)], &[l::Ty::Num, l::Ty::Num]);
                        args.extend(self.norm_limbs(*bits, r));
                    }
                    [(_, Leaf::F32)] => {
                        let v = self.var(l::Ty::Num);
                        self.out.params.push(v);
                        args.push(self.un(Un::F32Round, Operand::Var(v)));
                    }
                    [(_, Leaf::Bool)] | [(_, Leaf::F64)] | [(_, Leaf::Ptr)] => {
                        let v = self.var(leaves[0].1.lty());
                        self.out.params.push(v);
                        args.push(Operand::Var(v));
                    }
                    _ => return Err(format!("@{}: exported functions take numbers, booleans and pointers only", f.name)),
                }
            } else {
                for (_, leaf) in &leaves {
                    for k in 0..leaf.width() {
                        let v = self.var(leaf.lty());
                        self.out.params.push(v);
                        let mut o = Operand::Var(v);
                        if k == 0 {
                            if let Leaf::Int(bits) = leaf {
                                o = self.conv(o, *bits, true, *ps);
                            }
                        }
                        args.push(o);
                    }
                }
            }
        }
        if sig.varargs {
            if export {
                args.push(N(0.0));
            } else {
                let v = self.var(l::Ty::Num);
                self.out.params.push(v);
                args.push(Operand::Var(v));
            }
        }
        let mut fid = self.cx.fn_id(FnKind::Body(mi, fi));
        // with the POSIX kernel, main runs through musl's startup (__cobalt_start_main(main))
        if export && crate::is_main(&f.name) {
            if let Some((Sym::Func(sm, sf), 0)) = self.cx.resolve_sym(mi, "__cobalt_start_main") {
                let main_ptr = self.cx.sym_value(Sym::Func(mi, fi));
                args = vec![N(main_ptr)];
                fid = self.cx.fn_id(FnKind::Body(sm, sf));
            }
        }
        let rets = self.ret_vars(&sig.ret.0);
        self.push(Stmt::Call { dests: rets.clone(), callee: LCallee::Func(fid), args });
        let rleaves = lay.leaves(&sig.ret.0);
        let mut out = vec![];
        if export && crate::is_main(&f.name) {
            if let Some((Sym::Func(am, af), 0)) = self.cx.resolve_sym(mi, "__cobalt_run_atexit") {
                let id = self.cx.fn_id(FnKind::Body(am, af));
                self.push(Stmt::Call { dests: vec![], callee: LCallee::Func(id), args: vec![] });
            }
            self.call_ext("rt_flush", vec![], &[]);
        }
        match (export, rleaves.as_slice()) {
            (_, []) => {}
            (true, [(_, Leaf::Int(bits))]) => {
                out.push(self.conv(Operand::Var(rets[0]), *bits, sig.ret.1, true));
                self.out.rets.push(l::Ty::Num);
            }
            (true, [(_, Leaf::I64(bits))]) => {
                let v: Vec<Operand> = rets.iter().map(|r| Operand::Var(*r)).collect();
                let v = self.sext_limbs(*bits, v);
                out.push(self.call_ext("i64tof", v, &[l::Ty::Num])[0]);
                self.out.rets.push(l::Ty::Num);
            }
            (true, [(_, leaf)]) if !matches!(leaf, Leaf::I128(_)) => {
                out.push(Operand::Var(rets[0]));
                self.out.rets.push(leaf.lty());
            }
            (true, _) => return Err(format!("@{}: exported functions return a number, boolean or pointer", f.name)),
            (false, _) => {
                for (i, r) in rets.iter().enumerate() {
                    let mut o = Operand::Var(*r);
                    if i == 0 {
                        if let [(_, Leaf::Int(bits))] = rleaves.as_slice() {
                            o = self.conv(o, *bits, sig.ret.1, true);
                        }
                    }
                    out.push(o);
                    let t = self.out.ty(*r);
                    self.out.rets.push(t);
                }
            }
        }
        self.term(Term::Return(out));
        Ok(self.out)
    }
}
