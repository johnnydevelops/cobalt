//! Vector scalarization: rewrite LLVM vector operations into per-lane scalar instructions.
//!
//! Vectors (`<N x T>`) are laid out like arrays and already move through loads, stores, phis,
//! calls and plain selects as one variable per lane. This pass rewrites everything that
//! computes on lanes: arithmetic, comparisons, casts, selects with a vector condition,
//! shuffles, element access with a variable index, bit casts that change the lane shape, and
//! vector intrinsics. A lane of a vector value is read with `extractelement` (constant index)
//! and results are assembled with `insertelement` (constant index); the lowering turns both
//! into plain variable moves.

use cobalt_ll::{Arg, BinOp, Block, Callee, CastOp, Const, Function, ICmp, Instr, Module, Op, Type, Value, TV};

pub fn scalarize(m: &mut Module) -> Result<(), String> {
    let types = m.types.clone();
    for f in &mut m.functions {
        if f.is_decl() || !uses_vectors(f) {
            continue;
        }
        let mut s = Scalarizer { f_locals: f.local_names.len() as u32, new_names: vec![], entry_allocas: vec![], types: &types };
        let blocks = std::mem::take(&mut f.blocks);
        let mut out_blocks = vec![];
        for b in blocks {
            let mut out = vec![];
            for ins in b.instrs {
                s.instr(ins, &mut out).map_err(|e| format!("{e}\n  in function @{}", f.name))?;
            }
            out_blocks.push(Block { name: b.name, instrs: out });
        }
        if !s.entry_allocas.is_empty() {
            let mut e = std::mem::take(&mut s.entry_allocas);
            e.extend(std::mem::take(&mut out_blocks[0].instrs));
            out_blocks[0].instrs = e;
        }
        f.blocks = out_blocks;
        f.local_names.extend(s.new_names);
    }
    Ok(())
}

fn is_vec(t: &Type) -> bool {
    matches!(t, Type::Vector(..))
}

fn uses_vectors(f: &Function) -> bool {
    f.blocks.iter().flat_map(|b| &b.instrs).any(|i| match &i.op {
        Op::Bin { ty, .. } | Op::FNeg { ty, .. } | Op::ICmp { ty, .. } | Op::FCmp { ty, .. } => is_vec(ty),
        Op::Select { cond, .. } => is_vec(&cond.ty),
        Op::Cast { val, to, .. } => is_vec(&val.ty) || is_vec(to),
        Op::ExtractElement { .. } | Op::InsertElement { .. } | Op::ShuffleVector { .. } => true,
        Op::Call { ret, args, .. } => is_vec(ret) || args.iter().any(|a| is_vec(&a.tv.ty)),
        Op::Load { ty, .. } => is_bool_vec(ty),
        Op::Store { val, .. } => is_bool_vec(&val.ty),
        _ => false,
    })
}

fn is_bool_vec(t: &Type) -> bool {
    matches!(t, Type::Vector(_, e) if **e == Type::Int(1))
}

fn lanes_of(t: &Type) -> (u32, Type) {
    match t {
        Type::Vector(n, e) => (*n, (**e).clone()),
        _ => (1, t.clone()),
    }
}

fn i32c(v: i128) -> TV {
    TV { ty: Type::Int(32), v: Value::Const(Const::Int(v)) }
}

/// Type-mangling suffix of a scalar type in an intrinsic name.
fn suffix(t: &Type) -> String {
    match t {
        Type::Int(n) => format!("i{n}"),
        Type::Float => "f32".into(),
        Type::Double => "f64".into(),
        Type::Half => "f16".into(),
        Type::Ptr => "p0".into(),
        _ => "f64".into(),
    }
}

struct Scalarizer<'a> {
    f_locals: u32,
    new_names: Vec<String>,
    entry_allocas: Vec<Instr>,
    #[allow(dead_code)]
    types: &'a std::collections::HashMap<String, Type>,
}

impl Scalarizer<'_> {
    fn local(&mut self) -> u32 {
        let id = self.f_locals;
        self.f_locals += 1;
        self.new_names.push(format!("vec.{id}"));
        id
    }

    fn emit(&mut self, out: &mut Vec<Instr>, op: Op) -> Value {
        let r = self.local();
        out.push(Instr { res: Some(r), op });
        Value::Local(r)
    }

    /// Lane `i` of a vector value.
    fn lane(&mut self, out: &mut Vec<Instr>, v: &TV, i: u32) -> Value {
        let (_, e) = lanes_of(&v.ty);
        match &v.v {
            Value::Const(Const::Vector(els)) => els[i as usize].v.clone(),
            Value::Const(c @ (Const::Zero | Const::Undef | Const::Poison)) => Value::Const(c.clone()),
            Value::Const(c) => {
                // a constant expression of vector type: go through a temporary
                let _ = (c, &e);
                self.emit(out, Op::ExtractElement { vec: v.clone(), idx: i32c(i as i128) })
            }
            Value::Local(_) => self.emit(out, Op::ExtractElement { vec: v.clone(), idx: i32c(i as i128) }),
        }
    }

    fn lanes(&mut self, out: &mut Vec<Instr>, v: &TV) -> Vec<Value> {
        let (n, _) = lanes_of(&v.ty);
        (0..n).map(|i| self.lane(out, v, i)).collect()
    }

    /// Assemble a vector of type `ty` from its lanes; the last insert defines `res`.
    fn build(&mut self, out: &mut Vec<Instr>, ty: &Type, lanes: Vec<Value>, res: Option<u32>) {
        let (n, e) = lanes_of(ty);
        let mut cur = TV { ty: ty.clone(), v: Value::Const(Const::Poison) };
        for (i, l) in lanes.into_iter().enumerate() {
            let r = if i as u32 + 1 == n { res.unwrap_or_else(|| self.local()) } else { self.local() };
            out.push(Instr {
                res: Some(r),
                op: Op::InsertElement { vec: cur, val: TV { ty: e.clone(), v: l }, idx: i32c(i as i128) },
            });
            cur = TV { ty: ty.clone(), v: Value::Local(r) };
        }
        if n == 0 {
            if let Some(r) = res {
                out.push(Instr { res: Some(r), op: Op::Freeze { val: cur } });
            }
        }
    }

    fn instr(&mut self, ins: Instr, out: &mut Vec<Instr>) -> Result<(), String> {
        let res = ins.res;
        match ins.op {
            Op::Bin { op, flags, ty, a, b } if is_vec(&ty) => {
                let (n, e) = lanes_of(&ty);
                let (ta, tb) = (TV { ty: ty.clone(), v: a }, TV { ty: ty.clone(), v: b });
                let mut ls = vec![];
                for i in 0..n {
                    let x = self.lane(out, &ta, i);
                    let y = self.lane(out, &tb, i);
                    ls.push(self.emit(out, Op::Bin { op, flags, ty: e.clone(), a: x, b: y }));
                }
                self.build(out, &ty, ls, res);
            }
            Op::FNeg { ty, a } if is_vec(&ty) => {
                let (n, e) = lanes_of(&ty);
                let ta = TV { ty: ty.clone(), v: a };
                let mut ls = vec![];
                for i in 0..n {
                    let x = self.lane(out, &ta, i);
                    ls.push(self.emit(out, Op::FNeg { ty: e.clone(), a: x }));
                }
                self.build(out, &ty, ls, res);
            }
            Op::ICmp { pred, ty, a, b } if is_vec(&ty) => {
                let (n, e) = lanes_of(&ty);
                let (ta, tb) = (TV { ty: ty.clone(), v: a }, TV { ty: ty.clone(), v: b });
                let mut ls = vec![];
                for i in 0..n {
                    let x = self.lane(out, &ta, i);
                    let y = self.lane(out, &tb, i);
                    ls.push(self.emit(out, Op::ICmp { pred, ty: e.clone(), a: x, b: y }));
                }
                self.build(out, &Type::Vector(n, Box::new(Type::Int(1))), ls, res);
            }
            Op::FCmp { pred, ty, a, b } if is_vec(&ty) => {
                let (n, e) = lanes_of(&ty);
                let (ta, tb) = (TV { ty: ty.clone(), v: a }, TV { ty: ty.clone(), v: b });
                let mut ls = vec![];
                for i in 0..n {
                    let x = self.lane(out, &ta, i);
                    let y = self.lane(out, &tb, i);
                    ls.push(self.emit(out, Op::FCmp { pred, ty: e.clone(), a: x, b: y }));
                }
                self.build(out, &Type::Vector(n, Box::new(Type::Int(1))), ls, res);
            }
            Op::Select { cond, a, b } if is_vec(&cond.ty) => {
                let (n, e) = lanes_of(&a.ty);
                let mut ls = vec![];
                for i in 0..n {
                    let c = self.lane(out, &cond, i);
                    let x = self.lane(out, &a, i);
                    let y = self.lane(out, &b, i);
                    ls.push(self.emit(
                        out,
                        Op::Select {
                            cond: TV { ty: Type::Int(1), v: c },
                            a: TV { ty: e.clone(), v: x },
                            b: TV { ty: e.clone(), v: y },
                        },
                    ));
                }
                self.build(out, &a.ty, ls, res);
            }
            Op::Cast { op, flags, val, to } if is_vec(&val.ty) || is_vec(&to) => self.cast(op, flags, val, to, res, out)?,
            Op::ExtractElement { vec, idx } if !matches!(idx.v, Value::Const(Const::Int(_))) => {
                let (n, e) = lanes_of(&vec.ty);
                let mut r = self.lane(out, &vec, 0);
                for i in 1..n {
                    let li = self.lane(out, &vec, i);
                    let c = self.emit(out, Op::ICmp { pred: ICmp::Eq, ty: idx.ty.clone(), a: idx.v.clone(), b: Value::Const(Const::Int(i as i128)) });
                    let last = i + 1 == n;
                    let sel = Op::Select { cond: TV { ty: Type::Int(1), v: c }, a: TV { ty: e.clone(), v: li }, b: TV { ty: e.clone(), v: r.clone() } };
                    if last && res.is_some() {
                        out.push(Instr { res, op: sel });
                        return Ok(());
                    }
                    r = self.emit(out, sel);
                }
                out.push(Instr { res, op: Op::Freeze { val: TV { ty: e, v: r } } });
            }
            Op::InsertElement { vec, val, idx } if !matches!(idx.v, Value::Const(Const::Int(_))) => {
                let (n, e) = lanes_of(&vec.ty);
                let mut ls = vec![];
                for i in 0..n {
                    let li = self.lane(out, &vec, i);
                    let c = self.emit(out, Op::ICmp { pred: ICmp::Eq, ty: idx.ty.clone(), a: idx.v.clone(), b: Value::Const(Const::Int(i as i128)) });
                    ls.push(self.emit(
                        out,
                        Op::Select { cond: TV { ty: Type::Int(1), v: c }, a: val.clone(), b: TV { ty: e.clone(), v: li } },
                    ));
                }
                self.build(out, &vec.ty, ls, res);
            }
            Op::ShuffleVector { a, b, mask } => {
                let (na, e) = lanes_of(&a.ty);
                let (nm, _) = lanes_of(&mask.ty);
                let idxs: Vec<Option<i128>> = match &mask.v {
                    Value::Const(Const::Vector(els)) => els
                        .iter()
                        .map(|t| match &t.v {
                            Value::Const(Const::Int(k)) if *k >= 0 => Some(*k),
                            _ => None,
                        })
                        .collect(),
                    Value::Const(Const::Zero) => vec![Some(0); nm as usize],
                    Value::Const(Const::Undef | Const::Poison) => vec![None; nm as usize],
                    _ => return Err("shufflevector with a non-constant mask".into()),
                };
                let mut ls = vec![];
                for k in idxs {
                    ls.push(match k {
                        Some(k) if (k as u32) < na => self.lane(out, &a, k as u32),
                        Some(k) => self.lane(out, &b, k as u32 - na),
                        None => Value::Const(Const::Zero),
                    });
                }
                self.build(out, &Type::Vector(nm, Box::new(e)), ls, res);
            }
            Op::Call { ret, fnty, callee: Callee::Global(name), args } if name.starts_with("llvm.") && (is_vec(&ret) || args.iter().any(|a| is_vec(&a.tv.ty))) => {
                self.intrinsic(&name, ret, fnty, args, res, out)?
            }
            Op::Load { ty, ptr, align, volatile } if is_bool_vec(&ty) => {
                // <N x i1> is packed into bits in memory
                let (n, _) = lanes_of(&ty);
                let bits = n.div_ceil(8) * 8;
                let w = self.emit(out, Op::Load { ty: Type::Int(bits), ptr, align, volatile });
                let w = if bits != n {
                    self.emit(out, Op::Cast { op: CastOp::Trunc, flags: Default::default(), val: TV { ty: Type::Int(bits), v: w }, to: Type::Int(n) })
                } else {
                    w
                };
                self.cast(CastOp::BitCast, Default::default(), TV { ty: Type::Int(n), v: w }, ty, res, out)?;
            }
            Op::Store { val, ptr, align, volatile } if is_bool_vec(&val.ty) => {
                let (n, _) = lanes_of(&val.ty);
                let bits = n.div_ceil(8) * 8;
                let w = self.local();
                self.cast(CastOp::BitCast, Default::default(), val, Type::Int(n), Some(w), out)?;
                let w = if bits != n {
                    self.emit(out, Op::Cast { op: CastOp::ZExt, flags: Default::default(), val: TV { ty: Type::Int(n), v: Value::Local(w) }, to: Type::Int(bits) })
                } else {
                    Value::Local(w)
                };
                out.push(Instr { res: None, op: Op::Store { val: TV { ty: Type::Int(bits), v: w }, ptr, align, volatile } });
            }
            op => out.push(Instr { res, op }),
        }
        Ok(())
    }

    fn cast(&mut self, op: CastOp, flags: cobalt_ll::Flags, val: TV, to: Type, res: Option<u32>, out: &mut Vec<Instr>) -> Result<(), String> {
        let (nf, ef) = lanes_of(&val.ty);
        let (nt, et) = lanes_of(&to);
        let lanewise = op != CastOp::BitCast && nf == nt && is_vec(&val.ty) && is_vec(&to);
        if lanewise || (op == CastOp::BitCast && nf == nt && is_vec(&val.ty) && is_vec(&to) && ef != Type::Int(1)) {
            let mut ls = vec![];
            for i in 0..nf {
                let x = self.lane(out, &val, i);
                ls.push(self.emit(out, Op::Cast { op, flags, val: TV { ty: ef.clone(), v: x }, to: et.clone() }));
            }
            self.build(out, &to, ls, res);
            return Ok(());
        }
        if op != CastOp::BitCast {
            return Err(format!("vector cast {op:?} from {:?} to {to:?}", val.ty));
        }
        // <N x i1> <-> iN: one bit per lane
        if ef == Type::Int(1) && is_vec(&val.ty) && to == Type::Int(nf) {
            let mut acc = Value::Const(Const::Int(0));
            for i in 0..nf {
                let b = self.lane(out, &val, i);
                let z = self.emit(out, Op::Cast { op: CastOp::ZExt, flags: Default::default(), val: TV { ty: Type::Int(1), v: b }, to: to.clone() });
                let s = self.emit(out, Op::Bin { op: BinOp::Shl, flags: Default::default(), ty: to.clone(), a: z, b: Value::Const(Const::Int(i as i128)) });
                let last = i + 1 == nf;
                let or = Op::Bin { op: BinOp::Or, flags: Default::default(), ty: to.clone(), a: acc.clone(), b: s };
                if last {
                    out.push(Instr { res: Some(res.unwrap_or_else(|| self.local())), op: or });
                    return Ok(());
                }
                acc = self.emit(out, or);
            }
            return Ok(());
        }
        if et == Type::Int(1) && is_vec(&to) && val.ty == Type::Int(nt) {
            let mut ls = vec![];
            for i in 0..nt {
                let s = self.emit(out, Op::Bin { op: BinOp::LShr, flags: Default::default(), ty: val.ty.clone(), a: val.v.clone(), b: Value::Const(Const::Int(i as i128)) });
                ls.push(self.emit(out, Op::Cast { op: CastOp::Trunc, flags: Default::default(), val: TV { ty: val.ty.clone(), v: s }, to: Type::Int(1) }));
            }
            self.build(out, &to, ls, res);
            return Ok(());
        }
        // any other reinterpretation goes through memory (promoted back to variables later)
        let slot = self.local();
        let size_ty = Type::Array(16, Box::new(Type::Int(64)));
        self.entry_allocas.push(Instr { res: Some(slot), op: Op::Alloca { ty: size_ty, count: i32c(1), align: 16 } });
        out.push(Instr { res: None, op: Op::Store { val, ptr: Value::Local(slot), align: 16, volatile: false } });
        out.push(Instr { res, op: Op::Load { ty: to, ptr: Value::Local(slot), align: 16, volatile: false } });
        Ok(())
    }

    fn intrinsic(&mut self, name: &str, ret: Type, fnty: Option<Type>, args: Vec<Arg>, res: Option<u32>, out: &mut Vec<Instr>) -> Result<(), String> {
        let _ = fnty;
        let n = name.strip_prefix("llvm.").unwrap_or(name);
        if let Some(kind) = n.strip_prefix("vector.reduce.") {
            let kind = kind.split('.').next().unwrap_or(kind);
            // fadd/fmul take a start value first
            let (start, v) = if matches!(kind, "fadd" | "fmul") { (Some(args[0].tv.clone()), args[1].tv.clone()) } else { (None, args[0].tv.clone()) };
            let (_, e) = lanes_of(&v.ty);
            let ls = self.lanes(out, &v);
            let mut acc = match start {
                Some(s) => s.v,
                None => ls[0].clone(),
            };
            let rest = if matches!(kind, "fadd" | "fmul") { &ls[..] } else { &ls[1..] };
            for (k, l) in rest.iter().enumerate() {
                let op = match kind {
                    "add" => Op::Bin { op: BinOp::Add, flags: Default::default(), ty: e.clone(), a: acc.clone(), b: l.clone() },
                    "mul" => Op::Bin { op: BinOp::Mul, flags: Default::default(), ty: e.clone(), a: acc.clone(), b: l.clone() },
                    "and" => Op::Bin { op: BinOp::And, flags: Default::default(), ty: e.clone(), a: acc.clone(), b: l.clone() },
                    "or" => Op::Bin { op: BinOp::Or, flags: Default::default(), ty: e.clone(), a: acc.clone(), b: l.clone() },
                    "xor" => Op::Bin { op: BinOp::Xor, flags: Default::default(), ty: e.clone(), a: acc.clone(), b: l.clone() },
                    "fadd" => Op::Bin { op: BinOp::FAdd, flags: Default::default(), ty: e.clone(), a: acc.clone(), b: l.clone() },
                    "fmul" => Op::Bin { op: BinOp::FMul, flags: Default::default(), ty: e.clone(), a: acc.clone(), b: l.clone() },
                    "smax" | "smin" | "umax" | "umin" | "fmax" | "fmin" | "fmaximum" | "fminimum" => {
                        let f = match kind {
                            "fmax" => "maxnum",
                            "fmin" => "minnum",
                            "fmaximum" => "maximum",
                            "fminimum" => "minimum",
                            k => k,
                        };
                        Op::Call {
                            ret: e.clone(),
                            fnty: None,
                            callee: Callee::Global(format!("llvm.{f}.{}", suffix(&e))),
                            args: vec![
                                Arg { tv: TV { ty: e.clone(), v: acc.clone() }, byval: None },
                                Arg { tv: TV { ty: e.clone(), v: l.clone() }, byval: None },
                            ],
                        }
                    }
                    _ => return Err(format!("unsupported vector reduction llvm.{n}")),
                };
                if k + 1 == rest.len() {
                    out.push(Instr { res, op });
                    return Ok(());
                }
                acc = self.emit(out, op);
            }
            out.push(Instr { res, op: Op::Freeze { val: TV { ty: e, v: acc } } });
            return Ok(());
        }
        // element-wise intrinsics: one scalar call per lane
        let base = crate::intrinsics::base_name(name).to_string();
        if matches!(base.as_str(), "masked.load" | "masked.store" | "masked.gather" | "masked.scatter" | "vector.splice" | "experimental.vector.reverse") {
            return Err(format!("unsupported vector intrinsic {name}"));
        }
        let lanes_n = if is_vec(&ret) { lanes_of(&ret).0 } else { args.iter().find(|a| is_vec(&a.tv.ty)).map(|a| lanes_of(&a.tv.ty).0).unwrap_or(1) };
        let (_, re) = lanes_of(&ret);
        let elem_ty = args.iter().find(|a| is_vec(&a.tv.ty)).map(|a| lanes_of(&a.tv.ty).1).unwrap_or(re.clone());
        let scalar_name = format!("llvm.{base}.{}", suffix(if is_vec(&ret) { &re } else { &elem_ty }));
        let mut ls = vec![];
        for i in 0..lanes_n {
            let mut largs = vec![];
            for a in &args {
                if is_vec(&a.tv.ty) {
                    let (_, e) = lanes_of(&a.tv.ty);
                    let x = self.lane(out, &a.tv, i);
                    largs.push(Arg { tv: TV { ty: e, v: x }, byval: None });
                } else {
                    largs.push(a.clone());
                }
            }
            let op = Op::Call { ret: re.clone(), fnty: None, callee: Callee::Global(scalar_name.clone()), args: largs };
            if is_vec(&ret) {
                ls.push(self.emit(out, op));
            } else {
                return Err(format!("unsupported vector intrinsic {name}"));
            }
        }
        self.build(out, &ret, ls, res);
        Ok(())
    }
}
