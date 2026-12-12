//! Whole-program state: symbol resolution across modules, function ids, the function-pointer
//! table and the static data image.

use std::collections::{HashMap, HashSet, VecDeque};
use std::rc::Rc;

use cobalt_ll::{Const, ConstExpr, Linkage, Module, TV, Type, Value};

use crate::layout::{Layout, Leaf};

/// Bytes at address 0 that stay unused, so null is never a valid object.
pub const NULL_GUARD: u32 = 16;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Sym {
    Func(usize, usize),
    Global(usize, usize),
}

/// What a LIR function id stands for.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub enum FnKind {
    /// The function itself, with its own (inferred) ABI.
    Body(usize, usize),
    /// Table thunk: canonical ABI (small integers signed) calling the body.
    Thunk(usize, usize),
    /// Export wrapper: Luau-facing ABI (numbers in, numbers out).
    Export(usize, usize),
    /// A builtin (runtime-implemented function) made callable through a function pointer.
    BuiltinThunk(String),
    /// Runs static constructors.
    Init,
    /// Runs the static constructors of a load group (when it loads).
    GroupInit(u32),
}

pub struct Cx {
    pub mods: Rc<Vec<Module>>,
    /// Non-local definitions by name.
    pub global_syms: HashMap<String, Sym>,
    /// Local-linkage definitions per module.
    pub local_syms: Vec<HashMap<String, Sym>>,
    /// Aliases: (module, name) -> target value in that module.
    pub aliases: HashMap<(usize, String), TV>,
    pub global_aliases: HashMap<String, (usize, TV)>,
    pub fn_ids: HashMap<FnKind, u32>,
    pub fn_kinds: Vec<FnKind>,
    pub queue: VecDeque<u32>,
    /// Function-pointer table: slot -> LIR function id (slot 0 is null).
    pub table: Vec<u32>,
    pub slots: HashMap<u32, u32>,
    pub data: Vec<u8>,
    pub data_base: u32,
    pub global_addr: HashMap<Sym, u32>,
    /// Globals whose initializer still has to be written.
    pub init_queue: VecDeque<Sym>,
    /// Inferred ABI (signedness of integer leaves) per function body.
    pub sigs: HashMap<(usize, usize), crate::infer::Sig>,
    /// Names of undefined globals that were referenced (reported as errors).
    pub undefined: Vec<String>,
    /// The thread-local image (start, end, alignment): every `thread_local` global, together.
    pub tls: Option<(u32, u32, u32)>,
    /// Namespace of each module (0: the program's). Modules of a namespace that has an export
    /// list (an object whose other symbols were made local, like `objcopy -G`) see each other's
    /// definitions; the rest of the program sees only the exported ones.
    pub group: Vec<u32>,
    pub group_syms: HashMap<(u32, String), Sym>,
    pub group_aliases: HashMap<(u32, String), (usize, TV)>,
    /// Symbols that linker scripts (and `__start_`/`__stop_` of sections) define, per namespace.
    pub script_syms: HashMap<(u32, String), ScriptSym>,
}

/// How the program is linked beyond its modules: namespaces and linker scripts.
#[derive(Clone, Debug, Default)]
pub struct LinkSpec {
    /// Namespace per module (missing: 0).
    pub groups: Vec<u32>,
    /// The exported names of namespaces that hide the rest of their symbols.
    pub exports: HashMap<u32, HashSet<String>>,
    /// Linker scripts and the namespace whose modules they lay out.
    pub scripts: Vec<(u32, String)>,
}

#[derive(Clone, Debug)]
pub enum ScriptSym {
    Addr(u32),
    /// A value that refers to program symbols: evaluated when used, with `.` as it was.
    Expr(crate::script::Expr, u32),
}

impl Cx {
    pub fn new(mods: Vec<Module>, data_base: u32, library_from: usize, spec: &LinkSpec) -> Result<Cx, String> {
        let group: Vec<u32> = (0..mods.len()).map(|mi| spec.groups.get(mi).copied().unwrap_or(0)).collect();
        let pulled = pulled_modules(&mods, library_from, &group, spec);
        // a name a namespace keeps to itself
        let hidden = |mi: usize, name: &str| spec.exports.get(&group[mi]).is_some_and(|e| !e.contains(name));
        let mut global_syms: HashMap<String, Sym> = HashMap::new();
        let mut group_syms: HashMap<(u32, String), Sym> = HashMap::new();
        let mut local_syms = vec![HashMap::new(); mods.len()];
        let mut aliases = HashMap::new();
        let mut global_aliases = HashMap::new();
        let mut group_aliases = HashMap::new();
        let mut errors = vec![];
        // strong definitions win over weak ones; the first weak definition is kept
        let mut weak: HashMap<String, bool> = HashMap::new();
        let mut group_weak: HashMap<(u32, String), bool> = HashMap::new();
        let mut define = |name: &str, link: Linkage, sym: Sym, mi: usize, local_syms: &mut Vec<HashMap<String, Sym>>| {
            if link.is_local() {
                local_syms[mi].insert(name.to_string(), sym);
                return;
            }
            if hidden(mi, name) {
                let key = (group[mi], name.to_string());
                let is_weak = link.is_weak() || link == Linkage::AvailableExternally;
                match group_weak.get(&key).copied() {
                    None => {
                        group_syms.insert(key.clone(), sym);
                        group_weak.insert(key, is_weak);
                    }
                    Some(true) if !is_weak => {
                        group_syms.insert(key.clone(), sym);
                        group_weak.insert(key, false);
                    }
                    Some(false) if !is_weak && link != Linkage::AvailableExternally => {
                        errors.push(format!("duplicate symbol: {name}"))
                    }
                    _ => {}
                }
                return;
            }
            if link == Linkage::AvailableExternally {
                // an inline copy; the real definition lives elsewhere, use this one if not
                if !global_syms.contains_key(name) {
                    global_syms.insert(name.to_string(), sym);
                    weak.insert(name.to_string(), true);
                }
                return;
            }
            let is_weak = link.is_weak();
            match (global_syms.get(name), weak.get(name).copied()) {
                (None, _) => {
                    global_syms.insert(name.to_string(), sym);
                    weak.insert(name.to_string(), is_weak);
                }
                (Some(_), Some(true)) if !is_weak => {
                    global_syms.insert(name.to_string(), sym);
                    weak.insert(name.to_string(), false);
                }
                (Some(_), Some(false)) if !is_weak => errors.push(format!("duplicate symbol: {name}")),
                _ => {}
            }
        };
        for (mi, m) in mods.iter().enumerate() {
            if !pulled[mi] {
                continue;
            }
            for (fi, f) in m.functions.iter().enumerate() {
                if !f.is_decl() {
                    define(&f.name, f.linkage, Sym::Func(mi, fi), mi, &mut local_syms);
                }
            }
            for (gi, g) in m.globals.iter().enumerate() {
                if g.init.is_some() && g.linkage != Linkage::Appending {
                    // a zero-initialized variable defined in more than one module (`int x;` in
                    // a header): merged, as a linker does with tentative definitions (-fcommon;
                    // clang makes none in a section, and Cobalt programs may name one)
                    let zero = matches!(g.init, Some(Const::Zero) | Some(Const::Null) | Some(Const::Int(0)));
                    let link = if g.linkage == Linkage::External && !g.constant && !g.thread_local && zero {
                        Linkage::Common
                    } else {
                        g.linkage
                    };
                    define(&g.name, link, Sym::Global(mi, gi), mi, &mut local_syms);
                }
            }
            for a in &m.aliases {
                if a.linkage.is_local() {
                    aliases.insert((mi, a.name.clone()), a.target.clone());
                } else if hidden(mi, &a.name) {
                    group_aliases.insert((group[mi], a.name.clone()), (mi, a.target.clone()));
                } else {
                    global_aliases.insert(a.name.clone(), (mi, a.target.clone()));
                }
            }
        }
        if !errors.is_empty() {
            return Err(errors.join("\n"));
        }
        let mut cx = Cx {
            mods: Rc::new(mods),
            global_syms,
            local_syms,
            aliases,
            global_aliases,
            group,
            group_syms,
            group_aliases,
            script_syms: HashMap::new(),
            fn_ids: HashMap::new(),
            fn_kinds: vec![],
            queue: VecDeque::new(),
            table: vec![0],
            slots: HashMap::new(),
            data: vec![],
            data_base,
            global_addr: HashMap::new(),
            tls: None,
            init_queue: VecDeque::new(),
            sigs: HashMap::new(),
            undefined: vec![],
        };
        cx.layout_sections(spec, &pulled)?;
        Ok(cx)
    }

    pub fn layout(&self, mi: usize) -> Layout<'_> {
        Layout { types: &self.mods[mi].types }
    }

    /// Resolve a name referenced from module `mi`.
    pub fn resolve(&self, mi: usize, name: &str) -> Resolved {
        if let Some(s) = self.local_syms[mi].get(name) {
            return Resolved::Sym(*s);
        }
        if let Some(t) = self.aliases.get(&(mi, name.to_string())) {
            return Resolved::Alias(mi, t.clone());
        }
        let g = self.group[mi];
        if g != 0 {
            let key = (g, name.to_string());
            if let Some(s) = self.group_syms.get(&key) {
                return Resolved::Sym(*s);
            }
            if let Some((ami, t)) = self.group_aliases.get(&key) {
                return Resolved::Alias(*ami, t.clone());
            }
        }
        if let Some(s) = self.global_syms.get(name) {
            return Resolved::Sym(*s);
        }
        if let Some((ami, t)) = self.global_aliases.get(name) {
            return Resolved::Alias(*ami, t.clone());
        }
        Resolved::Undefined
    }

    /// Resolve through aliases to a symbol plus a constant byte offset.
    pub fn resolve_sym(&self, mi: usize, name: &str) -> Option<(Sym, i64)> {
        match self.resolve(mi, name) {
            Resolved::Sym(s) => Some((s, 0)),
            Resolved::Alias(ami, tv) => match &tv.v {
                Value::Const(Const::Global(n)) => self.resolve_sym(ami, n),
                Value::Const(Const::Expr(e)) => match &**e {
                    ConstExpr::Gep { src, base, indices } => {
                        let Value::Const(Const::Global(n)) = &base.v else { return None };
                        let (s, o) = self.resolve_sym(ami, n)?;
                        let off = const_gep_offset(&self.layout(ami), src, indices)?;
                        Some((s, o + off))
                    }
                    ConstExpr::Cast { val, .. } => match &val.v {
                        Value::Const(Const::Global(n)) => self.resolve_sym(ami, n),
                        _ => None,
                    },
                    _ => None,
                },
                _ => None,
            },
            Resolved::Undefined => None,
        }
    }

    /// Linker-defined symbols for the thread-local image (the alignment is the symbol's value).
    pub fn tls_symbol(&mut self, name: &str) -> Option<f64> {
        let i = ["__cobalt_tls_start", "__cobalt_tls_end", "__cobalt_tls_align"].iter().position(|n| *n == name)?;
        let t = self.layout_tls();
        Some([t.0, t.1, t.2][i] as f64)
    }

    /// Whether `name` is declared `extern_weak` (and may stay undefined) in module `mi`.
    pub fn is_extern_weak(&self, mi: usize, name: &str) -> bool {
        let m = &self.mods[mi];
        m.globals.iter().any(|g| g.name == name && g.linkage == Linkage::ExternWeak)
            || m.functions.iter().any(|f| f.name == name && f.linkage == Linkage::ExternWeak)
    }

    pub fn fn_id(&mut self, kind: FnKind) -> u32 {
        if let Some(id) = self.fn_ids.get(&kind) {
            return *id;
        }
        let id = self.fn_kinds.len() as u32;
        self.fn_kinds.push(kind.clone());
        self.fn_ids.insert(kind, id);
        self.queue.push_back(id);
        id
    }

    /// Table slot of a LIR function (for function pointers).
    pub fn slot(&mut self, fid: u32) -> u32 {
        if let Some(s) = self.slots.get(&fid) {
            return *s;
        }
        let s = self.table.len() as u32;
        self.table.push(fid);
        self.slots.insert(fid, s);
        s
    }

    /// Address of a global variable, placing it in the data image on first use.
    pub fn global_address(&mut self, s: Sym) -> u32 {
        if let Some(a) = self.global_addr.get(&s) {
            return *a;
        }
        let Sym::Global(mi, gi) = s else { panic!("not a global") };
        if self.mods[mi].globals[gi].thread_local {
            if self.tls.is_none() {
                self.layout_tls();
                if let Some(a) = self.global_addr.get(&s) {
                    return *a;
                }
            }
            // (every thread-local is in the image each thread copies: one outside it would be
            // reached at an address past the thread's copy)
            eprintln!("cobalt: internal error: thread-local {} is not in the thread-local image", self.mods[mi].globals[gi].name);
        }
        self.place_global(s)
    }

    /// Lay out every linked `thread_local` definition as one block: the initial image that
    /// each thread's copy starts from.
    pub fn layout_tls(&mut self) -> (u32, u32, u32) {
        if let Some(t) = self.tls {
            return t;
        }
        let mut syms: Vec<Sym> = vec![];
        let mut seen = std::collections::HashSet::new();
        // (a bundle's own: those its namespace keeps to itself (group_syms) too, else they would
        // be laid out with the data, past the image each thread has a copy of)
        let all = std::iter::once(&self.global_syms)
            .chain(self.local_syms.iter())
            .flat_map(|m| m.values())
            .chain(self.group_syms.values());
        for s in all {
            if let Sym::Global(mi, gi) = *s {
                if self.mods[mi].globals[gi].thread_local && seen.insert(*s) {
                    syms.push(*s);
                }
            }
        }
        syms.sort_by_key(|s| match s {
            Sym::Global(mi, gi) => (*mi, *gi),
            _ => (0, 0),
        });
        let mut align = 4u32;
        for s in &syms {
            let Sym::Global(mi, gi) = *s else { continue };
            let g = &self.mods[mi].globals[gi];
            let (_, a) = self.layout(mi).size_align(&g.ty);
            align = align.max(a.max(g.align as u64) as u32);
        }
        let mut start = self.data_base + self.data.len() as u32;
        start = start.div_ceil(align) * align;
        self.data.resize((start - self.data_base) as usize, 0);
        for s in &syms {
            if !self.global_addr.contains_key(s) {
                self.place_global(*s);
            }
        }
        let end = (self.data_base + self.data.len() as u32).max(start + 1);
        self.data.resize((end - self.data_base) as usize, 0);
        self.tls = Some((start, end, align));
        (start, end, align)
    }

    fn place_global(&mut self, s: Sym) -> u32 {
        let Sym::Global(mi, gi) = s else { panic!("not a global") };
        let mods = self.mods.clone();
        let g = &mods[mi].globals[gi];
        let lay = self.layout(mi);
        let (size, align) = lay.size_align(&g.ty);
        let align = (align.max(g.align as u64)).max(1) as u32;
        let size = size.max(1) as u32;
        let mut at = self.data_base + self.data.len() as u32;
        at = at.div_ceil(align) * align;
        let end = (at + size - self.data_base) as usize;
        self.data.resize(end, 0);
        self.global_addr.insert(s, at);
        self.init_queue.push_back(s);
        at
    }

    /// Value of a symbol used as a pointer: data address, or table slot for functions.
    pub fn sym_value(&mut self, s: Sym) -> f64 {
        match s {
            Sym::Global(..) => self.global_address(s) as f64,
            Sym::Func(mi, fi) => {
                let fid = self.fn_id(FnKind::Thunk(mi, fi));
                self.slot(fid) as f64
            }
        }
    }

    /// Write pending global initializers into the data image.
    pub fn flush_initializers(&mut self) -> Result<(), String> {
        while let Some(s) = self.init_queue.pop_front() {
            let Sym::Global(mi, gi) = s else { continue };
            let at = self.global_addr[&s];
            let mods = self.mods.clone();
            let g = &mods[mi].globals[gi];
            if let Some(init) = &g.init {
                let mut bytes = vec![];
                self.serialize(mi, &g.ty, init, &mut bytes).map_err(|e| format!("in initializer of @{}: {e}", g.name))?;
                let o = (at - self.data_base) as usize;
                self.data[o..o + bytes.len()].copy_from_slice(&bytes);
            }
        }
        Ok(())
    }

    /// Serialize a constant of type `ty` (exactly `size(ty)` bytes).
    pub fn serialize(&mut self, mi: usize, ty: &Type, c: &Const, out: &mut Vec<u8>) -> Result<(), String> {
        let lay = Layout { types: &self.mods.clone()[mi].types };
        let size = lay.size(ty) as usize;
        let start = out.len();
        let rty = lay.resolve(ty).clone();
        match c {
            Const::Zero | Const::Undef | Const::Poison | Const::Null | Const::None => {}
            Const::Bytes(b) => out.extend_from_slice(b),
            Const::Array(elems) | Const::Vector(elems) => {
                let st = match &rty {
                    Type::Array(_, e) | Type::Vector(_, e) => lay.stride(e) as usize,
                    _ => return Err(format!("array constant of type {ty:?}")),
                };
                for (i, e) in elems.iter().enumerate() {
                    out.resize(start + i * st, 0);
                    self.serialize_tv(mi, e, out)?;
                }
            }
            Const::Struct(fields) => {
                for (i, f) in fields.iter().enumerate() {
                    let off = lay.field_offset(&rty, i) as usize;
                    out.resize(start + off, 0);
                    self.serialize_tv(mi, f, out)?;
                }
            }
            _ => {
                let leaves = lay.leaves(ty);
                let vals = self.const_scalar(mi, ty, c)?;
                let leaf = leaves.first().map(|l| l.1).ok_or("scalar constant of empty type")?;
                write_leaf(out, leaf, &vals);
            }
        }
        if out.len() > start + size {
            return Err(format!("constant larger than its type {ty:?}"));
        }
        out.resize(start + size, 0);
        Ok(())
    }

    fn serialize_tv(&mut self, mi: usize, tv: &TV, out: &mut Vec<u8>) -> Result<(), String> {
        match &tv.v {
            Value::Const(c) => self.serialize(mi, &tv.ty, c, out),
            Value::Local(_) => Err("local value in a constant".into()),
        }
    }

    /// Evaluate a scalar constant to its leaf values (limbs for wide integers).
    pub fn const_scalar(&mut self, mi: usize, ty: &Type, c: &Const) -> Result<Vec<f64>, String> {
        let lay = Layout { types: &self.mods.clone()[mi].types };
        let leaf = lay.leaves(ty).first().map(|l| l.1).ok_or_else(|| format!("no scalar in {ty:?}"))?;
        let num = |x: f64| -> Vec<f64> { vec![x] };
        Ok(match c {
            Const::Int(n) => int_limbs(*n, leaf),
            Const::Float(x) => num(if leaf == Leaf::F32 { *x as f32 as f64 } else { *x }),
            Const::Null | Const::Zero | Const::Undef | Const::Poison | Const::None => vec![0.0; leaf.width()],
            Const::Global(name) => {
                let Some((s, off)) = self.resolve_sym(mi, name) else {
                    if crate::intrinsics::is_builtin(name) {
                        let fid = self.fn_id(FnKind::BuiltinThunk(name.clone()));
                        return Ok(addr_limbs(self.slot(fid) as f64, leaf));
                    }
                    // the thread-local image, as a linker would describe it to the C library
                    if let Some(v) = self.tls_symbol(name) {
                        return Ok(addr_limbs(v, leaf));
                    }
                    // a symbol a linker script defines (section boundaries and the like)
                    if let Some(v) = self.script_symbol(mi, name)? {
                        return Ok(addr_limbs(v, leaf));
                    }
                    // an undefined weak symbol is null, as a static linker leaves it
                    if self.is_extern_weak(mi, name) {
                        return Ok(addr_limbs(0.0, leaf));
                    }
                    self.undefined.push(name.clone());
                    return Ok(addr_limbs(0.0, leaf));
                };
                let a = self.sym_value(s) + off as f64;
                addr_limbs(a, leaf)
            }
            Const::Expr(e) => match &**e {
                ConstExpr::Gep { src, base, indices } => {
                    let b = self.const_tv_num(mi, base)?;
                    let off = const_gep_offset(&lay, src, indices).ok_or("non-constant getelementptr index")?;
                    addr_limbs(b + off as f64, leaf)
                }
                ConstExpr::Cast { val, .. } => {
                    let v = self.const_tv_num(mi, val)?;
                    match leaf {
                        Leaf::Int(bits) => vec![luau_lir::ir::IntKind { bits: bits as u8, signed: false }.wrap_const(v)],
                        _ => addr_limbs(v, leaf),
                    }
                }
                ConstExpr::Bin { op, a, b } => {
                    let x = self.const_tv_num(mi, a)?;
                    let y = self.const_tv_num(mi, b)?;
                    let r = match op {
                        cobalt_ll::BinOp::Add => x + y,
                        cobalt_ll::BinOp::Sub => x - y,
                        cobalt_ll::BinOp::Mul => x * y,
                        o => return Err(format!("unsupported constant expression {o:?}")),
                    };
                    match leaf {
                        Leaf::Int(bits) => vec![luau_lir::ir::IntKind { bits: bits as u8, signed: false }.wrap_const(r)],
                        _ => addr_limbs(r, leaf),
                    }
                }
            },
            // a label address (`&&label`): the block's number in its function (never 0)
            Const::BlockAddress(fname, bname) => {
                let Some((Sym::Func(fm, fi), 0)) = self.resolve_sym(mi, fname) else {
                    return Err(format!("blockaddress of unknown function @{fname}"));
                };
                let mods = self.mods.clone();
                let pos = mods[fm].functions[fi].blocks.iter().position(|b| b.name == *bname);
                let Some(pos) = pos else { return Err(format!("blockaddress of unknown block %{bname} in @{fname}")) };
                addr_limbs((pos + 1) as f64, leaf)
            }
            c => return Err(format!("unsupported scalar constant {c:?}")),
        })
    }

    /// A constant pointer/integer as a single number (addresses, small integers).
    fn const_tv_num(&mut self, mi: usize, tv: &TV) -> Result<f64, String> {
        let Value::Const(c) = &tv.v else { return Err("local in constant expression".into()) };
        let v = self.const_scalar(mi, &tv.ty, c)?;
        Ok(if v.len() > 1 { v[0] + v[1] * 4294967296.0 } else { v[0] })
    }
}

/// Symbols the code generator itself may refer to (program entry, exceptions, exit).
const IMPLICIT_REFS: &[&str] = &["__cobalt_start_main", "__cobalt_run_atexit", "__cobalt_eh_can_catch"];

fn const_refs(c: &Const, out: &mut Vec<String>) {
    match c {
        Const::Global(n) => out.push(n.clone()),
        Const::Array(v) | Const::Vector(v) | Const::Struct(v) => {
            for t in v {
                if let Value::Const(c) = &t.v {
                    const_refs(c, out);
                }
            }
        }
        Const::Expr(e) => {
            let tvs: Vec<&TV> = match &**e {
                ConstExpr::Gep { base, indices, .. } => std::iter::once(base).chain(indices.iter()).collect(),
                ConstExpr::Cast { val, .. } => vec![val],
                ConstExpr::Bin { a, b, .. } => vec![a, b],
            };
            for t in tvs {
                if let Value::Const(c) = &t.v {
                    const_refs(c, out);
                }
            }
        }
        Const::BlockAddress(f, _) => out.push(f.clone()),
        _ => {}
    }
}

/// Global names a module refers to.
fn module_refs(m: &Module) -> Vec<String> {
    use cobalt_ll::{Callee, Op};
    let mut out = vec![];
    let val = |v: &Value, out: &mut Vec<String>| {
        if let Value::Const(c) = v {
            const_refs(c, out);
        }
    };
    for g in &m.globals {
        if let Some(c) = &g.init {
            const_refs(c, &mut out);
        }
    }
    for a in &m.aliases {
        val(&a.target.v, &mut out);
    }
    for f in &m.functions {
        if let Some(p) = &f.personality {
            val(&p.v, &mut out);
        }
        for b in &f.blocks {
            for ins in &b.instrs {
                match &ins.op {
                    Op::Call { callee, args, .. } | Op::Invoke { callee, args, .. } => {
                        match callee {
                            Callee::Global(n) => out.push(n.clone()),
                            Callee::Value(v) => val(v, &mut out),
                            Callee::Asm(_) => {}
                        }
                        for a in args {
                            val(&a.tv.v, &mut out);
                        }
                    }
                    Op::Bin { a, b, .. } | Op::ICmp { a, b, .. } | Op::FCmp { a, b, .. } => {
                        val(a, &mut out);
                        val(b, &mut out);
                    }
                    Op::Select { cond, a, b } => {
                        for t in [cond, a, b] {
                            val(&t.v, &mut out);
                        }
                    }
                    Op::Phi { incoming, .. } => incoming.iter().for_each(|(v, _)| val(v, &mut out)),
                    Op::Load { ptr, .. } => val(ptr, &mut out),
                    Op::Store { val: v, ptr, .. } => {
                        val(&v.v, &mut out);
                        val(ptr, &mut out);
                    }
                    Op::Gep { base, indices, .. } => {
                        val(&base.v, &mut out);
                        indices.iter().for_each(|i| val(&i.v, &mut out));
                    }
                    Op::Cast { val: v, .. } | Op::Freeze { val: v } | Op::Resume { val: v } => val(&v.v, &mut out),
                    Op::Ret(Some(v)) => val(&v.v, &mut out),
                    Op::InsertValue { agg, val: v, .. } => {
                        val(&agg.v, &mut out);
                        val(&v.v, &mut out);
                    }
                    Op::ExtractValue { agg, .. } => val(&agg.v, &mut out),
                    Op::LandingPad { clauses, .. } => clauses.iter().for_each(|(_, t)| val(&t.v, &mut out)),
                    Op::AtomicRmw { ptr, val: v, .. } => {
                        val(ptr, &mut out);
                        val(&v.v, &mut out);
                    }
                    Op::CmpXchg { ptr, cmp, new } => {
                        val(ptr, &mut out);
                        val(&cmp.v, &mut out);
                        val(&new.v, &mut out);
                    }
                    Op::Switch { val: v, .. } => val(&v.v, &mut out),
                    Op::IndirectBr { addr, .. } => val(&addr.v, &mut out),
                    Op::CondBr { cond, .. } => val(cond, &mut out),
                    _ => {}
                }
            }
        }
    }
    out
}

/// Which modules take part in linking. User modules (before `library_from`) always do; a
/// library module joins, like an archive member, only while it defines a symbol that is
/// referenced and not yet defined. A weak definition already linked satisfies a reference,
/// so a library's weak placeholders don't drag in the modules with the real definitions
/// unless something else needs them.
fn pulled_modules(mods: &[Module], library_from: usize, group: &[u32], spec: &LinkSpec) -> Vec<bool> {
    let n = mods.len();
    // a definition counts for its own namespace, and for everyone when it is exported
    let hidden = |mi: usize, name: &str| spec.exports.get(&group[mi]).is_some_and(|e| !e.contains(name));
    let defs: Vec<Vec<(String, bool)>> = mods
        .iter()
        .enumerate()
        .map(|(mi, m)| {
            let mut d: Vec<String> = vec![];
            d.extend(m.functions.iter().filter(|f| !f.is_decl() && !f.linkage.is_local()).map(|f| f.name.clone()));
            d.extend(m.globals.iter().filter(|g| g.init.is_some() && !g.linkage.is_local()).map(|g| g.name.clone()));
            d.extend(m.aliases.iter().filter(|a| !a.linkage.is_local()).map(|a| a.name.clone()));
            d.into_iter().map(|name| {
                let h = hidden(mi, &name);
                (name, h)
            }).collect()
        })
        .collect();
    let mut pulled = vec![false; n];
    // (namespace, name); namespace 0 holds what everyone sees
    let mut defined: HashSet<(u32, String)> = HashSet::new();
    let mut referenced: Vec<(u32, String)> = IMPLICIT_REFS.iter().map(|s| (0, s.to_string())).collect();
    let add = |mi: usize, pulled: &mut Vec<bool>, defined: &mut HashSet<(u32, String)>, referenced: &mut Vec<(u32, String)>| {
        pulled[mi] = true;
        for (d, h) in &defs[mi] {
            defined.insert((if *h { group[mi] } else { 0 }, d.clone()));
        }
        referenced.extend(module_refs(&mods[mi]).into_iter().map(|r| (group[mi], r)));
    };
    for mi in 0..n.min(library_from) {
        add(mi, &mut pulled, &mut defined, &mut referenced);
    }
    // which library module defines each name (first wins, like archive order)
    let mut provider: HashMap<(u32, &str), usize> = HashMap::new();
    for mi in library_from.min(n)..n {
        for (d, h) in &defs[mi] {
            provider.entry((if *h { group[mi] } else { 0 }, d.as_str())).or_insert(mi);
        }
    }
    let mut k = 0;
    while k < referenced.len() {
        let (g, name) = referenced[k].clone();
        k += 1;
        if defined.contains(&(g, name.clone())) {
            continue;
        }
        // a namespace's own library members come before what everyone sees (a bundle with a
        // copy of a library the rest of the program also has keeps using its copy)
        if g != 0 {
            if let Some(&mi) = provider.get(&(g, name.as_str())) {
                if !pulled[mi] {
                    add(mi, &mut pulled, &mut defined, &mut referenced);
                }
                continue;
            }
        }
        if defined.contains(&(0, name.clone())) {
            continue;
        }
        let p = provider.get(&(g, name.as_str())).or_else(|| provider.get(&(0, name.as_str())));
        if let Some(&mi) = p {
            if !pulled[mi] {
                add(mi, &mut pulled, &mut defined, &mut referenced);
            }
        }
    }
    pulled
}

pub enum Resolved {
    Sym(Sym),
    Alias(usize, TV),
    Undefined,
}

/// Byte offset of a getelementptr with constant indices.
pub fn const_gep_offset(lay: &Layout, src: &Type, indices: &[TV]) -> Option<i64> {
    let mut off: i64 = 0;
    let mut t = src.clone();
    for (k, idx) in indices.iter().enumerate() {
        let Value::Const(c) = &idx.v else { return None };
        let i = match c {
            Const::Int(n) => *n as i64,
            Const::Zero | Const::Null => 0,
            _ => return None,
        };
        if k == 0 {
            off += i * lay.stride(&t) as i64;
        } else {
            let rt = lay.resolve(&t).clone();
            match &rt {
                Type::Struct(..) => {
                    off += lay.field_offset(&rt, i as usize) as i64;
                    t = lay.field_type(&rt, i as usize);
                }
                Type::Array(_, e) | Type::Vector(_, e) => {
                    off += i * lay.stride(e) as i64;
                    t = (**e).clone();
                }
                _ => return None,
            }
        }
    }
    Some(off)
}

/// An integer constant as leaf values: canonical unsigned form, or u32 limbs.
pub fn int_limbs(n: i128, leaf: Leaf) -> Vec<f64> {
    match leaf {
        Leaf::Bool => vec![(n & 1) as f64],
        Leaf::Int(bits) => vec![(n as u128 & ((1u128 << bits) - 1)) as f64],
        Leaf::I64(bits) => {
            let v = n as u128 & ((1u128 << bits) - 1);
            vec![(v & 0xffff_ffff) as f64, ((v >> 32) & 0xffff_ffff) as f64]
        }
        Leaf::I128(bits) => {
            let v = if bits >= 128 { n as u128 } else { n as u128 & ((1u128 << bits) - 1) };
            (0..4).map(|i| ((v >> (32 * i)) & 0xffff_ffff) as f64).collect()
        }
        Leaf::Ptr => vec![(n as u128 & 0xffff_ffff) as f64],
        Leaf::F32 | Leaf::F64 => vec![n as f64],
    }
}

fn addr_limbs(a: f64, leaf: Leaf) -> Vec<f64> {
    let a = a.rem_euclid(4294967296.0);
    match leaf {
        Leaf::I64(_) => vec![a, 0.0],
        Leaf::I128(_) => vec![a, 0.0, 0.0, 0.0],
        _ => vec![a],
    }
}

/// Little-endian bytes of one leaf value.
pub fn write_leaf(out: &mut Vec<u8>, leaf: Leaf, vals: &[f64]) {
    match leaf {
        Leaf::Bool => out.push(vals[0] as u8),
        Leaf::Int(bits) => {
            let v = vals[0] as u64;
            let n = (bits as usize).div_ceil(8).next_power_of_two();
            out.extend_from_slice(&v.to_le_bytes()[..n]);
        }
        Leaf::I64(_) | Leaf::I128(_) => {
            for v in vals {
                out.extend_from_slice(&(*v as u32).to_le_bytes());
            }
        }
        Leaf::Ptr => out.extend_from_slice(&(vals[0] as u32).to_le_bytes()),
        Leaf::F32 => out.extend_from_slice(&(vals[0] as f32).to_le_bytes()),
        Leaf::F64 => out.extend_from_slice(&vals[0].to_le_bytes()),
    }
}

impl Cx {
    /// The value of a symbol a linker script defined, seen from module `mi`.
    pub fn script_symbol(&mut self, mi: usize, name: &str) -> Result<Option<f64>, String> {
        let g = self.group[mi];
        let s = self.script_syms.get(&(g, name.to_string())).or_else(|| self.script_syms.get(&(0, name.to_string()))).cloned();
        Ok(match s {
            None => None,
            Some(ScriptSym::Addr(a)) => Some(a as f64),
            Some(ScriptSym::Expr(e, dot)) => Some(self.script_eval(&e, dot as i64, mi)?.ok_or_else(|| format!("linker script: cannot evaluate {name}"))? as f64),
        })
    }

    /// Evaluate a script expression; `None` when it refers to a symbol that is not a script
    /// symbol and no module `mi` is given to resolve it from.
    fn script_eval(&mut self, e: &crate::script::Expr, dot: i64, mi: usize) -> Result<Option<i64>, String> {
        use crate::script::Expr;
        Ok(Some(match e {
            Expr::Num(n) => *n,
            Expr::Dot => dot,
            Expr::Sym(n) => {
                let g = if mi == usize::MAX { return Ok(None) } else { self.group[mi] };
                if let Some(s) = self.script_syms.get(&(g, n.clone())).or_else(|| self.script_syms.get(&(0, n.clone()))).cloned() {
                    match s {
                        ScriptSym::Addr(a) => a as i64,
                        ScriptSym::Expr(e, d) => match self.script_eval(&e, d as i64, mi)? {
                            Some(v) => v,
                            None => return Ok(None),
                        },
                    }
                } else if let Some((s, off)) = self.resolve_sym(mi, n) {
                    self.sym_value(s) as i64 + off
                } else {
                    return Err(format!("linker script: undefined symbol {n}"));
                }
            }
            Expr::Neg(a) => match self.script_eval(a, dot, mi)? {
                Some(v) => -v,
                None => return Ok(None),
            },
            Expr::Not(a) => match self.script_eval(a, dot, mi)? {
                Some(v) => !v,
                None => return Ok(None),
            },
            Expr::Bin(op, a, b) => {
                let (Some(x), Some(y)) = (self.script_eval(a, dot, mi)?, self.script_eval(b, dot, mi)?) else { return Ok(None) };
                match op {
                    '+' => x + y,
                    '-' => x - y,
                    '*' => x * y,
                    '/' => if y == 0 { 0 } else { x / y },
                    '%' => if y == 0 { 0 } else { x % y },
                    '&' => x & y,
                    '|' => x | y,
                    '<' => x << y,
                    '>' => x >> y,
                    _ => return Err(format!("linker script: operator {op}")),
                }
            }
            Expr::Align(base, a) => {
                let x = match base {
                    Some(b) => match self.script_eval(b, dot, mi)? {
                        Some(v) => v,
                        None => return Ok(None),
                    },
                    None => dot,
                };
                let Some(a) = self.script_eval(a, dot, mi)? else { return Ok(None) };
                if a <= 1 { x } else { (x + a - 1) / a * a }
            }
        }))
    }

    /// Whether a module's global is the definition its name resolves to (not a weak copy
    /// that lost, nor an unlinked library module's).
    fn live_global(&self, mi: usize, gi: usize, pulled: &[bool]) -> bool {
        if !pulled[mi] {
            return false;
        }
        let g = &self.mods[mi].globals[gi];
        g.init.is_some() && !g.thread_local && matches!(self.resolve(mi, &g.name), Resolved::Sym(Sym::Global(a, b)) if a == mi && b == gi)
    }

    fn pad_to(&mut self, addr: u32) {
        let end = (addr.max(self.data_base) - self.data_base) as usize;
        if end > self.data.len() {
            self.data.resize(end, 0);
        }
    }

    /// Run the linker scripts, then gather sections named by `__start_`/`__stop_` symbols.
    fn layout_sections(&mut self, spec: &LinkSpec, pulled: &[bool]) -> Result<(), String> {
        use crate::script::{Item, Sort, Stmt, glob};
        let mods = self.mods.clone();
        // globals with an explicit section, per namespace, in link order
        let mut sectioned: Vec<(usize, usize)> = vec![];
        for (mi, m) in mods.iter().enumerate() {
            for (gi, g) in m.globals.iter().enumerate() {
                if g.section.is_some() && self.live_global(mi, gi, pulled) {
                    sectioned.push((mi, gi));
                }
            }
        }
        let mut discarded: HashSet<(usize, usize)> = HashSet::new();
        for (g, text) in &spec.scripts {
            let script = crate::script::parse(text)?;
            let rep = (0..mods.len()).find(|&mi| self.group[mi] == *g).unwrap_or(usize::MAX);
            let mut dot = self.data_base + self.data.len() as u32;
            let assign = |cx: &mut Cx, name: &str, expr: &crate::script::Expr, provide: bool, dot: &mut u32| -> Result<(), String> {
                if name == "." {
                    if let Some(v) = cx.script_eval(expr, *dot as i64, rep)? {
                        let v = v.max(0) as u32;
                        if v > *dot {
                            cx.pad_to(v);
                            *dot = v;
                        }
                    }
                    return Ok(());
                }
                if provide && rep != usize::MAX && cx.resolve_sym(rep, name).is_some() {
                    return Ok(());
                }
                // values that only depend on the script are fixed now; the rest (aliases of
                // program symbols) when they are used
                let v = match cx.script_eval(expr, *dot as i64, usize::MAX) {
                    Ok(Some(v)) => ScriptSym::Addr(v.max(0) as u32),
                    _ => ScriptSym::Expr(expr.clone(), *dot),
                };
                cx.script_syms.insert((*g, name.to_string()), v);
                Ok(())
            };
            for st in &script.stmts {
                let (sec, items): (Option<&str>, Vec<&Item>) = match st {
                    Stmt::Item(it) => (None, vec![it]),
                    Stmt::Output { name, items } => (Some(name.as_str()), items.iter().collect()),
                };
                let discard = sec == Some("/DISCARD/");
                // an output section is aligned to its most aligned input (so that a symbol at its
                // start is the address of its first entry)
                if sec.is_some() && !discard {
                    let mut align = 1u64;
                    for it in &items {
                        let Item::Input(pats) = it else { continue };
                        for &(mi, gi) in &sectioned {
                            let gl = &mods[mi].globals[gi];
                            if self.group[mi] == *g
                                && !self.global_addr.contains_key(&Sym::Global(mi, gi))
                                && pats.iter().any(|(p, _)| glob(p.as_bytes(), gl.section.as_deref().unwrap_or("").as_bytes()))
                            {
                                align = align.max(self.layout(mi).size_align(&gl.ty).1.max(gl.align as u64));
                            }
                        }
                    }
                    let a = align as u32;
                    dot = dot.div_ceil(a) * a;
                    self.pad_to(dot);
                }
                for it in items {
                    match it {
                        Item::Assign { name, expr, provide } => {
                            if !discard {
                                assign(self, name, expr, *provide, &mut dot)?;
                            }
                        }
                        Item::Input(pats) => {
                            let mut hits: Vec<(usize, usize)> = sectioned
                                .iter()
                                .copied()
                                .filter(|&(mi, gi)| {
                                    self.group[mi] == *g
                                        && !discarded.contains(&(mi, gi))
                                        && !self.global_addr.contains_key(&Sym::Global(mi, gi))
                                        && pats.iter().any(|(p, _)| glob(p.as_bytes(), mods[mi].globals[gi].section.as_deref().unwrap_or("").as_bytes()))
                                })
                                .collect();
                            if pats.iter().any(|(_, s)| *s == Sort::Name) {
                                hits.sort_by(|a, b| mods[a.0].globals[a.1].section.cmp(&mods[b.0].globals[b.1].section));
                            } else if pats.iter().any(|(_, s)| *s == Sort::Alignment) {
                                hits.sort_by_key(|&(mi, gi)| {
                                    let gl = &mods[mi].globals[gi];
                                    std::cmp::Reverse(self.layout(mi).size_align(&gl.ty).1.max(gl.align as u64))
                                });
                            }
                            for h in hits {
                                if discard {
                                    discarded.insert(h);
                                } else {
                                    self.pad_to(dot);
                                    self.place_global(Sym::Global(h.0, h.1));
                                    dot = self.data_base + self.data.len() as u32;
                                }
                            }
                        }
                    }
                }
            }
            self.pad_to(dot);
        }
        // orphan sections named by __start_/__stop_ (GNU ld defines these for sections whose
        // name is a C identifier)
        let mut wanted: Vec<String> = vec![];
        let mut seen = HashSet::new();
        for m in mods.iter() {
            for r in module_refs(m) {
                let sec = r.strip_prefix("__start_").or_else(|| r.strip_prefix("__stop_"));
                if let Some(sec) = sec {
                    if crate::script::is_c_identifier(sec) && seen.insert(sec.to_string()) {
                        wanted.push(sec.to_string());
                    }
                }
            }
        }
        for sec in wanted {
            let (start, stop) = (format!("__start_{sec}"), format!("__stop_{sec}"));
            if self.script_syms.contains_key(&(0, start.clone())) || self.global_syms.contains_key(&start) {
                continue;
            }
            let hits: Vec<(usize, usize)> = sectioned
                .iter()
                .copied()
                .filter(|&(mi, gi)| mods[mi].globals[gi].section.as_deref() == Some(sec.as_str()) && !self.global_addr.contains_key(&Sym::Global(mi, gi)))
                .collect();
            let mut first = None;
            for h in hits {
                let a = self.place_global(Sym::Global(h.0, h.1));
                first.get_or_insert(a);
            }
            let end = self.data_base + self.data.len() as u32;
            self.script_syms.insert((0, start), ScriptSym::Addr(first.unwrap_or(end)));
            self.script_syms.insert((0, stop), ScriptSym::Addr(end));
        }
        Ok(())
    }
}
