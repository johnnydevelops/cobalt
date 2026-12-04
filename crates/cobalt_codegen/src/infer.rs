//! Per-function analysis before lowering: the type of every local, and for integers of up to 32
//! bits the canonical form they are kept in (signed or unsigned).
//!
//! LLVM integers have no sign; the operations do. A value is kept in the form most of its uses
//! want (`icmp slt`, `sext`, `sdiv`, `nsw` arithmetic and GEP indices vote signed; `icmp ult`,
//! `zext`, `udiv`, `lshr` and bitwise results vote unsigned). Values joined by `phi`/`select`
//! share a form. A use that wants the other form gets an explicit conversion, which range
//! analysis usually removes.

use cobalt_ll::*;

use crate::layout::Layout;

/// The ABI of a lowered function body.
#[derive(Clone, Debug)]
pub struct Sig {
    pub params: Vec<(Type, bool)>,
    pub ret: (Type, bool),
    pub varargs: bool,
}

pub struct FnInfo {
    pub types: Vec<Type>,
    pub signed: Vec<bool>,
    pub ret_signed: bool,
}

/// Result type of an instruction.
pub fn result_type(lay: &Layout, op: &Op, types: &[Type]) -> Type {
    let tv_ty = |tv: &TV| tv.ty.clone();
    match op {
        Op::Bin { ty, .. } | Op::FNeg { ty, .. } => ty.clone(),
        Op::ICmp { ty, .. } | Op::FCmp { ty, .. } => match lay.resolve(ty) {
            Type::Vector(n, _) => Type::Vector(*n, Box::new(Type::Int(1))),
            _ => Type::Int(1),
        },
        Op::Select { a, .. } => tv_ty(a),
        Op::Phi { ty, .. } => ty.clone(),
        Op::Alloca { .. } | Op::Gep { .. } => Type::Ptr,
        Op::Load { ty, .. } => ty.clone(),
        Op::Cast { to, .. } => to.clone(),
        Op::Call { ret, fnty, .. } | Op::Invoke { ret, fnty, .. } => match fnty {
            Some(Type::Func(r, _, _)) => (**r).clone(),
            _ => ret.clone(),
        },
        Op::LandingPad { ty, .. } => ty.clone(),
        Op::ExtractValue { agg, idx } => lay.leaf_span(&agg.ty, idx).2,
        Op::InsertValue { agg, .. } => tv_ty(agg),
        Op::ExtractElement { vec, .. } => match lay.resolve(&vec.ty) {
            Type::Vector(_, e) => (**e).clone(),
            _ => Type::Void,
        },
        Op::InsertElement { vec, .. } => tv_ty(vec),
        Op::ShuffleVector { a, mask, .. } => match (lay.resolve(&a.ty), lay.resolve(&mask.ty)) {
            (Type::Vector(_, e), Type::Vector(n, _)) => Type::Vector(*n, e.clone()),
            _ => Type::Void,
        },
        Op::Freeze { val } => tv_ty(val),
        Op::VaArg { ty, .. } => ty.clone(),
        Op::AtomicRmw { val, .. } => tv_ty(val),
        Op::CmpXchg { cmp, .. } => Type::Struct(vec![cmp.ty.clone(), Type::Int(1)], false),
        _ => {
            let _ = types;
            Type::Void
        }
    }
}

struct Uf {
    p: Vec<usize>,
}
impl Uf {
    fn find(&mut self, x: usize) -> usize {
        let mut r = x;
        while self.p[r] != r {
            r = self.p[r];
        }
        let mut x = x;
        while self.p[x] != r {
            let n = self.p[x];
            self.p[x] = r;
            x = n;
        }
        r
    }
    fn union(&mut self, a: usize, b: usize) {
        let (a, b) = (self.find(a), self.find(b));
        if a != b {
            self.p[a] = b;
        }
    }
}

pub fn analyze(lay: &Layout, f: &Function) -> FnInfo {
    let n = f.local_names.len();
    let mut types = vec![Type::Void; n];
    for p in &f.params {
        types[p.local as usize] = p.ty.clone();
    }
    for b in &f.blocks {
        for ins in &b.instrs {
            if let Some(r) = ins.res {
                types[r as usize] = result_type(lay, &ins.op, &types);
            }
        }
    }
    // node n = the return value
    let ret = n;
    let mut uf = Uf { p: (0..=n).collect() };
    let mut score = vec![0i32; n + 1];
    let small = |t: &Type| matches!(lay.resolve(t), Type::Int(b) if (2..=32).contains(b));
    let loc = |v: &Value| match v {
        Value::Local(l) => Some(*l as usize),
        _ => None,
    };
    let vote = |score: &mut Vec<i32>, v: &Value, s: i32| {
        if let Some(l) = loc(v) {
            score[l] += s;
        }
    };
    for b in &f.blocks {
        for ins in &b.instrs {
            let res = ins.res.map(|r| r as usize);
            let rv = |score: &mut Vec<i32>, s: i32| {
                if let Some(r) = res {
                    score[r] += s;
                }
            };
            match &ins.op {
                Op::Bin { op, flags, ty, a, b } if small(ty) => {
                    use BinOp::*;
                    let s = match op {
                        Add | Sub | Mul | Shl if flags.nsw && !flags.nuw => 2,
                        Add | Sub | Mul | Shl if flags.nuw && !flags.nsw => -2,
                        SDiv | SRem => 3,
                        UDiv | URem | LShr => -3,
                        And | Or | Xor => -1,
                        _ => 0,
                    };
                    match op {
                        AShr => {
                            vote(&mut score, a, 3);
                            rv(&mut score, 3);
                        }
                        Shl | LShr => {
                            vote(&mut score, a, s);
                            rv(&mut score, s);
                        }
                        _ => {
                            vote(&mut score, a, s);
                            vote(&mut score, b, s);
                            rv(&mut score, s);
                        }
                    }
                }
                Op::ICmp { pred, ty, a, b } if small(ty) => {
                    let s = match pred {
                        ICmp::Sgt | ICmp::Sge | ICmp::Slt | ICmp::Sle => 3,
                        ICmp::Ugt | ICmp::Uge | ICmp::Ult | ICmp::Ule => -3,
                        _ => 0,
                    };
                    vote(&mut score, a, s);
                    vote(&mut score, b, s);
                    // eq/ne: compare in a shared form
                    if s == 0 {
                        if let (Some(x), Some(y)) = (loc(a), loc(b)) {
                            uf.union(x, y);
                        }
                    }
                }
                Op::Cast { op, flags, val, .. } => {
                    let s = match op {
                        CastOp::SExt | CastOp::SIToFP => 3,
                        CastOp::ZExt | CastOp::UIToFP if !flags.disjoint => -3,
                        CastOp::PtrToInt | CastOp::IntToPtr => -2,
                        _ => 0,
                    };
                    if small(&val.ty) {
                        vote(&mut score, &val.v, s);
                    }
                    match op {
                        CastOp::FPToSI => rv(&mut score, 3),
                        CastOp::FPToUI | CastOp::PtrToInt => rv(&mut score, -3),
                        CastOp::SExt => rv(&mut score, 2),
                        CastOp::ZExt => rv(&mut score, -1),
                        _ => {}
                    }
                }
                Op::Gep { indices, nuw, .. } => {
                    // indices are sign-extended, unless `nuw` says they are non-negative
                    for i in indices {
                        if small(&i.ty) {
                            vote(&mut score, &i.v, if *nuw { -1 } else { 2 });
                        }
                    }
                }
                Op::Phi { ty, incoming } if small(ty) => {
                    for (v, _) in incoming {
                        if let Some(l) = loc(v) {
                            uf.union(res.unwrap(), l);
                        }
                    }
                }
                Op::Select { a, b, .. } if small(&a.ty) => {
                    for v in [&a.v, &b.v] {
                        if let Some(l) = loc(v) {
                            uf.union(res.unwrap(), l);
                        }
                    }
                }
                Op::Ret(Some(tv)) if small(&tv.ty) => {
                    if let Some(l) = loc(&tv.v) {
                        uf.union(ret, l);
                    }
                }
                Op::Call { callee: Callee::Global(name), args, .. } => {
                    let s = if name.starts_with("llvm.smax") || name.starts_with("llvm.smin") || name.starts_with("llvm.abs") {
                        3
                    } else if name.starts_with("llvm.umax") || name.starts_with("llvm.umin") {
                        -3
                    } else {
                        0
                    };
                    if s != 0 {
                        for a in args.iter().take(2) {
                            vote(&mut score, &a.tv.v, s);
                        }
                        rv(&mut score, s);
                    }
                }
                Op::Switch { val, .. } => vote(&mut score, &val.v, 0),
                _ => {}
            }
        }
    }
    let mut class_score = vec![0i32; n + 1];
    for i in 0..=n {
        let r = uf.find(i);
        class_score[r] += score[i];
    }
    let mut signed = vec![false; n];
    for (i, s) in signed.iter_mut().enumerate() {
        *s = class_score[uf.find(i)] > 0 && small(&types[i]);
    }
    let ret_signed = class_score[uf.find(ret)] > 0;
    FnInfo { types, signed, ret_signed }
}

pub fn sig_of(f: &Function, info: &FnInfo) -> Sig {
    Sig {
        params: f.params.iter().map(|p| (p.ty.clone(), info.signed[p.local as usize])).collect(),
        ret: (f.ret.clone(), info.ret_signed),
        varargs: f.varargs,
    }
}
