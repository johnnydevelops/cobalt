//! The parsed form of an LLVM IR module: only what code generation needs. Debug info,
//! metadata and most attributes are dropped while parsing.

use std::collections::HashMap;

#[derive(Clone, Debug, PartialEq)]
pub enum Type {
    Void,
    Int(u32),
    Half,
    BFloat,
    Float,
    Double,
    /// `fp128`, `x86_fp80`, `ppc_fp128`: carried as doubles.
    LongDouble(u32),
    Ptr,
    Label,
    Metadata,
    Token,
    Array(u64, Box<Type>),
    Vector(u32, Box<Type>),
    Struct(Vec<Type>, bool),
    /// A named struct type, resolved through [`Module::types`].
    Named(String),
    Func(Box<Type>, Vec<Type>, bool),
    /// `opaque` named struct body.
    Opaque,
}

impl Type {
    pub fn is_float(&self) -> bool {
        matches!(self, Type::Half | Type::BFloat | Type::Float | Type::Double | Type::LongDouble(_))
    }
    pub fn int_bits(&self) -> Option<u32> {
        match self {
            Type::Int(n) => Some(*n),
            _ => None,
        }
    }
}

#[derive(Clone, Debug, PartialEq)]
pub enum Const {
    /// An integer constant, sign-extended to 128 bits (its type gives the width).
    Int(i128),
    Float(f64),
    Null,
    Undef,
    Poison,
    Zero,
    None,
    Global(String),
    Array(Vec<TV>),
    Vector(Vec<TV>),
    Struct(Vec<TV>),
    /// `c"..."`
    Bytes(Vec<u8>),
    Expr(Box<ConstExpr>),
    BlockAddress(String, String),
}

#[derive(Clone, Debug, PartialEq)]
pub enum ConstExpr {
    Gep { src: Type, base: TV, indices: Vec<TV> },
    Cast { op: CastOp, val: TV, to: Type },
    Bin { op: BinOp, a: TV, b: TV },
}

/// A value: an SSA local (per-function index) or a constant.
#[derive(Clone, Debug, PartialEq)]
pub enum Value {
    Local(u32),
    Const(Const),
}

/// A typed value.
#[derive(Clone, Debug, PartialEq)]
pub struct TV {
    pub ty: Type,
    pub v: Value,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum BinOp {
    Add,
    Sub,
    Mul,
    UDiv,
    SDiv,
    URem,
    SRem,
    Shl,
    LShr,
    AShr,
    And,
    Or,
    Xor,
    FAdd,
    FSub,
    FMul,
    FDiv,
    FRem,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum CastOp {
    Trunc,
    ZExt,
    SExt,
    FPTrunc,
    FPExt,
    FPToUI,
    FPToSI,
    UIToFP,
    SIToFP,
    PtrToInt,
    IntToPtr,
    BitCast,
    AddrSpaceCast,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum ICmp {
    Eq,
    Ne,
    Ugt,
    Uge,
    Ult,
    Ule,
    Sgt,
    Sge,
    Slt,
    Sle,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum FCmp {
    False,
    Oeq,
    Ogt,
    Oge,
    Olt,
    Ole,
    One,
    Ord,
    Ueq,
    Ugt,
    Uge,
    Ult,
    Ule,
    Une,
    Uno,
    True,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum RmwOp {
    Xchg,
    Add,
    Sub,
    And,
    Nand,
    Or,
    Xor,
    Max,
    Min,
    UMax,
    UMin,
    FAdd,
    FSub,
    FMax,
    FMin,
}

/// Flags on integer arithmetic.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Flags {
    pub nuw: bool,
    pub nsw: bool,
    pub exact: bool,
    /// `or disjoint`, `zext nneg`, `uitofp nneg`
    pub disjoint: bool,
    /// a float operation with `reassoc` (or `fast`): the program allows its result in more
    /// precision than its type (`-fassociative-math`, `-ffast-math`)
    pub reassoc: bool,
}

/// Call argument with the attributes code generation cares about.
#[derive(Clone, Debug, PartialEq)]
pub struct Arg {
    pub tv: TV,
    /// `byval(T)`: the callee gets its own copy of the pointee.
    pub byval: Option<Type>,
}

#[derive(Clone, Debug, PartialEq)]
pub enum Callee {
    Global(String),
    /// Through a pointer value (function pointer) or inline asm.
    Value(Value),
    Asm(String),
}

#[derive(Clone, Debug, PartialEq)]
pub enum Op {
    Bin { op: BinOp, flags: Flags, ty: Type, a: Value, b: Value },
    FNeg { ty: Type, a: Value },
    ICmp { pred: ICmp, ty: Type, a: Value, b: Value },
    FCmp { pred: FCmp, ty: Type, a: Value, b: Value },
    Select { cond: TV, a: TV, b: TV },
    Phi { ty: Type, incoming: Vec<(Value, u32)> },
    Alloca { ty: Type, count: TV, align: u32 },
    Load { ty: Type, ptr: Value, align: u32, volatile: bool },
    Store { val: TV, ptr: Value, align: u32, volatile: bool },
    Gep { src: Type, base: TV, indices: Vec<TV>, inbounds: bool, nuw: bool },
    Cast { op: CastOp, flags: Flags, val: TV, to: Type },
    Call { ret: Type, fnty: Option<Type>, callee: Callee, args: Vec<Arg> },
    Invoke { ret: Type, fnty: Option<Type>, callee: Callee, args: Vec<Arg>, normal: u32, unwind: u32 },
    LandingPad { ty: Type, cleanup: bool, clauses: Vec<(bool, TV)> },
    Resume { val: TV },
    ExtractValue { agg: TV, idx: Vec<u32> },
    InsertValue { agg: TV, val: TV, idx: Vec<u32> },
    ExtractElement { vec: TV, idx: TV },
    InsertElement { vec: TV, val: TV, idx: TV },
    ShuffleVector { a: TV, b: TV, mask: TV },
    Freeze { val: TV },
    VaArg { list: TV, ty: Type },
    AtomicRmw { op: RmwOp, ptr: Value, val: TV },
    CmpXchg { ptr: Value, cmp: TV, new: TV },
    Fence,
    // terminators
    Ret(Option<TV>),
    Br(u32),
    CondBr { cond: Value, t: u32, f: u32 },
    Switch { val: TV, default: u32, cases: Vec<(i128, u32)> },
    IndirectBr { addr: TV, dests: Vec<u32> },
    Unreachable,
}

impl Op {
    pub fn is_terminator(&self) -> bool {
        matches!(
            self,
            Op::Ret(_)
                | Op::Br(_)
                | Op::CondBr { .. }
                | Op::Switch { .. }
                | Op::IndirectBr { .. }
                | Op::Unreachable
                | Op::Invoke { .. }
                | Op::Resume { .. }
        )
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct Instr {
    /// Local index of the result, if the instruction produces one.
    pub res: Option<u32>,
    pub op: Op,
}

#[derive(Clone, Debug)]
pub struct Block {
    pub name: String,
    pub instrs: Vec<Instr>,
}

#[derive(Clone, Debug)]
pub struct Param {
    pub ty: Type,
    pub byval: Option<Type>,
    pub sret: Option<Type>,
    pub local: u32,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Linkage {
    External,
    Internal,
    Private,
    Weak,
    LinkOnce,
    Common,
    Appending,
    ExternWeak,
    AvailableExternally,
}

impl Linkage {
    /// Not visible outside its own module.
    pub fn is_local(&self) -> bool {
        matches!(self, Linkage::Internal | Linkage::Private)
    }
    /// May be overridden by (or merged with) another definition of the same name.
    pub fn is_weak(&self) -> bool {
        matches!(self, Linkage::Weak | Linkage::LinkOnce | Linkage::Common | Linkage::ExternWeak)
    }
}

#[derive(Clone, Debug)]
pub struct Function {
    pub name: String,
    pub linkage: Linkage,
    pub ret: Type,
    pub params: Vec<Param>,
    pub varargs: bool,
    /// Function attributes that matter: string attributes (`"wasm-export-name"="f"`) and
    /// keywords (`noreturn`, `returns_twice`...). Attribute groups are resolved.
    pub attrs: Vec<(String, Option<String>)>,
    /// Attribute group ids, resolved into `attrs` once the whole module is parsed.
    pub attr_groups: Vec<u32>,
    pub personality: Option<TV>,
    /// Empty for declarations.
    pub blocks: Vec<Block>,
    /// Names of locals by index (for diagnostics).
    pub local_names: Vec<String>,
}

impl Function {
    pub fn is_decl(&self) -> bool {
        self.blocks.is_empty()
    }
    pub fn attr(&self, key: &str) -> Option<&Option<String>> {
        self.attrs.iter().find(|(k, _)| k == key).map(|(_, v)| v)
    }
    pub fn export_name(&self) -> Option<&str> {
        self.attrs.iter().find(|(k, _)| k == "wasm-export-name").and_then(|(_, v)| v.as_deref())
    }
}

#[derive(Clone, Debug)]
pub struct Global {
    pub name: String,
    pub linkage: Linkage,
    pub constant: bool,
    pub ty: Type,
    /// `None` for external declarations.
    pub init: Option<Const>,
    pub align: u32,
    pub section: Option<String>,
    pub thread_local: bool,
}

#[derive(Clone, Debug)]
pub struct Alias {
    pub name: String,
    pub linkage: Linkage,
    pub ty: Type,
    pub target: TV,
}

#[derive(Clone, Debug, Default)]
pub struct Module {
    pub source: String,
    pub triple: String,
    pub datalayout: String,
    pub types: HashMap<String, Type>,
    pub globals: Vec<Global>,
    pub functions: Vec<Function>,
    pub aliases: Vec<Alias>,
    /// Attribute groups: `#N` -> (key, value) list.
    pub attr_groups: HashMap<u32, Vec<(String, Option<String>)>>,
    /// Module-level inline asm (unsupported; kept for diagnostics).
    pub asm: Vec<String>,
    /// Attribute groups of globals (index into `globals`, group), while parsing.
    pub global_attr_refs: Vec<(usize, u32)>,
}
