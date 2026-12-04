//! Sizes, alignments and field offsets of LLVM types under the ILP32 data layout
//! (`e-m:e-p:32:32-i64:64-i128:128-n32:64-S128`), and the split of values into leaves.

use std::collections::HashMap;

use cobalt_ll::Type;

/// One scalar piece of a value, as it lives in LIR variables.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Leaf {
    /// `i1`: a Luau boolean.
    Bool,
    /// An integer of 2..=32 bits: one number.
    Int(u32),
    /// An integer of 33..=64 bits: two u32 limbs (lo, hi), hi zero-extended above the width.
    I64(u32),
    /// An integer of 65..=128 bits: four u32 limbs, little-endian.
    I128(u32),
    F32,
    /// `double` and the long double types (carried as doubles).
    F64,
    Ptr,
}

impl Leaf {
    /// LIR variables this leaf occupies.
    pub fn width(self) -> usize {
        match self {
            Leaf::I64(_) => 2,
            Leaf::I128(_) => 4,
            _ => 1,
        }
    }
    pub fn lty(self) -> luau_lir::ir::Ty {
        if self == Leaf::Bool { luau_lir::ir::Ty::Bool } else { luau_lir::ir::Ty::Num }
    }
}

pub fn int_leaf(bits: u32) -> Leaf {
    match bits {
        1 => Leaf::Bool,
        2..=32 => Leaf::Int(bits),
        33..=64 => Leaf::I64(bits),
        _ => Leaf::I128(bits),
    }
}

pub struct Layout<'m> {
    pub types: &'m HashMap<String, Type>,
}

impl<'m> Layout<'m> {
    pub fn resolve<'t>(&'t self, t: &'t Type) -> &'t Type {
        let mut t = t;
        while let Type::Named(n) = t {
            t = self.types.get(n).unwrap_or(&Type::Opaque);
        }
        t
    }

    /// (size, alignment) in bytes.
    pub fn size_align(&self, t: &Type) -> (u64, u64) {
        match self.resolve(t) {
            Type::Void | Type::Label | Type::Metadata | Type::Token | Type::Opaque | Type::Func(..) => (0, 1),
            Type::Int(n) => {
                let bytes = (*n as u64).div_ceil(8);
                let size = bytes.next_power_of_two().max(1);
                // i64:64, i128:128; other widths round up to a power of two
                let align = size.min(16);
                (size, align)
            }
            Type::Half | Type::BFloat => (2, 2),
            Type::Float => (4, 4),
            Type::Double => (8, 8),
            Type::LongDouble(80) => (16, 16),
            Type::LongDouble(_) => (16, 16),
            Type::Ptr => (4, 4),
            Type::Array(n, e) => {
                let (s, a) = self.size_align(e);
                (s * n, a)
            }
            Type::Vector(n, e) => {
                let (s, _) = self.size_align(e);
                let size = (s * *n as u64).next_power_of_two();
                (size, size.min(16))
            }
            Type::Struct(fields, packed) => {
                let mut off = 0u64;
                let mut align = 1u64;
                for f in fields {
                    let (s, a) = self.size_align(f);
                    let a = if *packed { 1 } else { a };
                    off = off.div_ceil(a) * a + s;
                    align = align.max(a);
                }
                (off.div_ceil(align) * align, align)
            }
            Type::Named(_) => unreachable!(),
        }
    }

    pub fn size(&self, t: &Type) -> u64 {
        self.size_align(t).0
    }

    /// The allocation size of one array element / GEP step (size rounded up to alignment).
    pub fn stride(&self, t: &Type) -> u64 {
        let (s, a) = self.size_align(t);
        s.div_ceil(a) * a
    }

    pub fn field_offset(&self, t: &Type, idx: usize) -> u64 {
        match self.resolve(t) {
            Type::Struct(fields, packed) => {
                let mut off = 0u64;
                for (i, f) in fields.iter().enumerate() {
                    let (s, a) = self.size_align(f);
                    let a = if *packed { 1 } else { a };
                    off = off.div_ceil(a) * a;
                    if i == idx {
                        return off;
                    }
                    off += s;
                }
                off
            }
            Type::Array(_, e) | Type::Vector(_, e) => self.stride(e) * idx as u64,
            _ => 0,
        }
    }

    /// Type of element/field `idx` of an aggregate.
    pub fn field_type(&self, t: &Type, idx: usize) -> Type {
        match self.resolve(t) {
            Type::Struct(fields, _) => fields[idx].clone(),
            Type::Array(_, e) | Type::Vector(_, e) => (**e).clone(),
            t => panic!("field of non-aggregate {t:?}"),
        }
    }

    /// Leaves with their byte offsets, in order.
    pub fn leaves(&self, t: &Type) -> Vec<(u64, Leaf)> {
        let mut out = vec![];
        self.leaves_into(t, 0, &mut out);
        out
    }

    fn leaves_into(&self, t: &Type, base: u64, out: &mut Vec<(u64, Leaf)>) {
        match self.resolve(t) {
            Type::Int(n) => out.push((base, int_leaf(*n))),
            Type::Half | Type::BFloat | Type::Float => out.push((base, Leaf::F32)),
            Type::Double | Type::LongDouble(_) => out.push((base, Leaf::F64)),
            Type::Ptr => out.push((base, Leaf::Ptr)),
            Type::Array(n, e) if *n <= 4096 => {
                let n = *n;
                let st = self.stride(e);
                for i in 0..n {
                    self.leaves_into(e, base + i * st, out);
                }
            }
            Type::Vector(n, e) => {
                let n = *n as u64;
                let st = self.stride(e);
                for i in 0..n {
                    self.leaves_into(e, base + i * st, out);
                }
            }
            Type::Struct(fields, _) => {
                for (i, f) in fields.iter().enumerate() {
                    let off = self.field_offset(t, i);
                    self.leaves_into(f, base + off, out);
                }
            }
            _ => {}
        }
    }

    /// Number of LIR variables a value of this type occupies.
    pub fn width(&self, t: &Type) -> usize {
        self.leaves(t).iter().map(|l| l.1.width()).sum()
    }

    /// Range of leaf variables (start, count) for the aggregate path `idx` inside `t`.
    pub fn leaf_span(&self, t: &Type, idx: &[u32]) -> (usize, usize, Type) {
        let mut start = 0;
        let mut t = t.clone();
        for &i in idx {
            let rt = self.resolve(&t).clone();
            for j in 0..i as usize {
                start += self.width(&self.field_type(&rt, j));
            }
            t = self.field_type(&rt, i as usize);
        }
        (start, self.width(&t), t)
    }
}
