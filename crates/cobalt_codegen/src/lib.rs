//! Links LLVM IR modules into one program and lowers it to LIR.

pub mod cx;
pub mod infer;
pub mod intrinsics;
pub mod layout;
pub mod lower;
pub mod script;
pub mod vector;

use cobalt_ll::{Const, Module, Type, Value};
use luau_lir::ir::{self as l, Operand, Program, Stmt, Term};

use cx::{Cx, FnKind, NULL_GUARD, Sym};
use lower::{ArgV, Lower};

pub struct Options {
    /// Shadow stack size in bytes.
    pub stack_size: u32,
    /// Export `main` (as `main()`, with no arguments) when the program defines it.
    pub export_main: bool,
    /// Modules from this index on are libraries: like archive members, their static
    /// constructors only run if the program uses something they define.
    pub library_from: usize,
    /// Namespaces and linker scripts.
    pub link: cx::LinkSpec,
    /// Load group of each module (0: loaded with the program; empty: all 0), and the groups'
    /// names: see `luau_lir::Function::group`.
    pub lazy: Vec<u32>,
    pub lazy_names: Vec<String>,
    /// Per module: takes part in stack unwinding (empty: all do).
    pub unwind: Vec<bool>,
}

impl Default for Options {
    fn default() -> Self {
        Options { stack_size: 1 << 20, export_main: true, library_from: usize::MAX, link: cx::LinkSpec::default(), lazy: vec![], lazy_names: vec![], unwind: vec![] }
    }
}

/// The program's `main` (clang names `main(argc, argv)` `__main_argc_argv` on wasm32).
pub fn is_main(name: &str) -> bool {
    name == "main" || name == "__main_argc_argv"
}

/// Symbol definitions in top-level asm: `.set name, target` (also `.equ`, `.equiv`) makes
/// `name` an alias of `target`, weak after `.weak name` (the Linux kernel points system calls
/// that are configured out at `sys_ni_syscall` this way).
fn asm_aliases(m: &mut Module) {
    use cobalt_ll::{Alias, Linkage, TV};
    let mut weak = std::collections::HashSet::new();
    let mut sets = vec![];
    for line in m.asm.iter().flat_map(|a| a.split(['\n', ';'])) {
        let t = line.trim();
        if let Some(n) = t.strip_prefix(".weak") {
            for n in n.split(',') {
                weak.insert(n.trim().to_string());
            }
        } else if let Some(rest) = t.strip_prefix(".set").or_else(|| t.strip_prefix(".equiv")).or_else(|| t.strip_prefix(".equ")) {
            if !rest.starts_with(char::is_whitespace) {
                continue;
            }
            let mut parts = rest.splitn(2, ',');
            let (Some(name), Some(target)) = (parts.next(), parts.next()) else { continue };
            let (name, target) = (name.trim(), target.trim());
            let ident = |s: &str| !s.is_empty() && s.chars().all(|c| c.is_ascii_alphanumeric() || "_.$".contains(c));
            if ident(name) && ident(target) && !target.starts_with(|c: char| c.is_ascii_digit()) {
                sets.push((name.to_string(), target.to_string()));
            }
        }
    }
    for (name, target) in sets {
        if m.functions.iter().any(|f| f.name == name && !f.is_decl()) || m.aliases.iter().any(|a| a.name == name) {
            continue;
        }
        let linkage = if weak.contains(&name) { Linkage::Weak } else { Linkage::External };
        m.aliases.push(Alias { name, linkage, ty: Type::Ptr, target: TV { ty: Type::Ptr, v: Value::Const(Const::Global(target)) } });
    }
}

/// Inferred ABI of a function body (cached).
pub fn sig(cx: &mut Cx, mi: usize, fi: usize) -> infer::Sig {
    if let Some(s) = cx.sigs.get(&(mi, fi)) {
        return s.clone();
    }
    let mods = cx.mods.clone();
    let f = &mods[mi].functions[fi];
    let lay = cx.layout(mi);
    let info = infer::analyze(&lay, f);
    let s = infer::sig_of(f, &info);
    cx.sigs.insert((mi, fi), s.clone());
    s
}

/// Link modules and lower everything reachable from the exports into a LIR program.
pub fn compile(mut mods: Vec<Module>, opts: &Options) -> Result<Program, String> {
    // (16-aligned, as every frame keeps it)
    let stack_top = (NULL_GUARD + opts.stack_size) & !15;
    for m in &mut mods {
        vector::scalarize(m)?;
        asm_aliases(m);
    }
    let mut cx = Cx::new(mods, stack_top, opts.library_from, &opts.link)?;
    let mods = cx.mods.clone();

    // exports: `export_name` attributes (and `main`), as resolved across modules
    let mut exports: Vec<(String, u32)> = vec![];
    for (mi, m) in mods.iter().enumerate() {
        for (fi, f) in m.functions.iter().enumerate() {
            // internal functions can carry a copied export attribute (LLVM's hot/cold
            // splitting outlines `f.cold.1` with f's attributes): only external ones export
            if f.is_decl() || f.linkage.is_local() {
                continue;
            }
            let name = match f.export_name() {
                Some(n) => n.to_string(),
                // `int main(int, char **)` is `__main_argc_argv` on this target (as in WASI)
                None if opts.export_main && is_main(&f.name) && !f.linkage.is_local() => "main".to_string(),
                None => continue,
            };
            if !f.linkage.is_local() && cx.resolve_sym(mi, &f.name) != Some((Sym::Func(mi, fi), 0)) {
                continue;
            }
            if exports.iter().any(|e| e.0 == name) {
                return Err(format!("two functions are exported as `{name}`"));
            }
            let id = cx.fn_id(FnKind::Export(mi, fi));
            exports.push((name, id));
        }
    }

    // POSIX mode without main (a program used through its exports): the module sets up the C
    // library and runs the constructors when it loads (start.c), as musl's startup would
    let posix = cx.resolve_sym(0, "__cobalt_start_main").is_some();
    let start_exports = match cx.resolve_sym(0, "__cobalt_start_exports") {
        Some((Sym::Func(m, f), _)) if posix && !exports.iter().any(|e| e.0 == "main") => Some(cx.fn_id(FnKind::Body(m, f))),
        _ => None,
    };

    // static constructors, by priority (per module, to gate library modules on use)
    let mut ctors: Vec<(i128, usize, usize, usize, u32)> = vec![];
    for (mi, m) in mods.iter().enumerate() {
        for g in &m.globals {
            if g.name != "llvm.global_ctors" {
                continue;
            }
            let Some(Const::Array(entries)) = &g.init else { continue };
            for e in entries {
                let Value::Const(Const::Struct(fields)) = &e.v else { continue };
                let prio = match &fields[0].v {
                    Value::Const(Const::Int(p)) => *p,
                    _ => 65535,
                };
                if let Value::Const(Const::Global(n)) = &fields[1].v {
                    if let Some((Sym::Func(cm, cf), _)) = cx.resolve_sym(mi, n) {
                        // (the load group the constructor is in: it runs when the group loads)
                        ctors.push((prio, mi, cm, cf, opts.lazy.get(cm).copied().unwrap_or(0)));
                    }
                }
            }
        }
    }
    ctors.sort_by_key(|c| c.0);
    // a module is used once anything it defines has been reached
    let module_used = |cx: &Cx, mi: usize| -> bool {
        mi < opts.library_from
            || cx.fn_kinds.iter().any(|k| matches!(k, FnKind::Body(m, _) | FnKind::Thunk(m, _) if *m == mi))
            || cx.global_addr.keys().any(|s| matches!(s, Sym::Global(m, _) if *m == mi))
    };
    let mut active: Vec<(i128, usize, usize, usize, u32)> = vec![];
    let mut init: Option<u32> = None;
    let mut group_inits: Vec<(u32, u32)> = vec![];

    let mut funcs: Vec<Option<l::Function>> = vec![];
    loop {
        if let Some(id) = cx.queue.pop_front() {
            let kind = cx.fn_kinds[id as usize].clone();
            let f = build(&mut cx, &kind, &active)?;
            if funcs.len() <= id as usize {
                funcs.resize_with(id as usize + 1, || None);
            }
            funcs[id as usize] = Some(f);
            continue;
        }
        if !cx.init_queue.is_empty() {
            cx.flush_initializers()?;
            continue;
        }
        // constructors of modules that are in use now; rebuilding the init function may
        // reach more modules
        let now: Vec<(i128, usize, usize, usize, u32)> = ctors.iter().copied().filter(|c| module_used(&cx, c.1)).collect();
        if now.len() != active.len() {
            active = now;
            let id = *init.get_or_insert_with(|| cx.fn_id(FnKind::Init));
            if !cx.queue.contains(&id) {
                cx.queue.push_back(id);
            }
            // a load group's constructors: a function of their own, run when it loads
            let mut gs: Vec<u32> = active.iter().map(|c| c.4).filter(|g| *g > 0).collect();
            gs.sort();
            gs.dedup();
            for g in gs {
                let gid = cx.fn_id(FnKind::GroupInit(g));
                if !cx.queue.contains(&gid) {
                    cx.queue.push_back(gid);
                }
                if !group_inits.iter().any(|(gg, _)| *gg == g) {
                    group_inits.push((g, gid));
                }
            }
            continue;
        }
        break;
    }
    if !cx.undefined.is_empty() {
        let mut u = cx.undefined.clone();
        u.sort();
        u.dedup();
        return Err(format!("undefined symbols: {}", u.join(", ")));
    }
    // with the POSIX kernel, musl's startup runs the constructors (_init -> __cobalt_ctors)
    // after initializing the C library, instead of the module doing so when it loads
    if posix {
        init = start_exports;
    }
    let data_end = cx.data_base + cx.data.len() as u32;
    let heap_base = data_end.div_ceil(16) * 16;
    let mut funcs: Vec<l::Function> = funcs.into_iter().map(|f| f.expect("function never built")).collect();
    for (id, f) in funcs.iter_mut().enumerate() {
        if let FnKind::Body(mi, _) | FnKind::Thunk(mi, _) | FnKind::Export(mi, _) = cx.fn_kinds[id] {
            f.group = opts.lazy.get(mi).copied().unwrap_or(0);
            f.unwind = opts.unwind.is_empty() || opts.unwind.get(mi).copied().unwrap_or(false);
            // (for profiles: the source file, within its load group)
            let src = source_tail(&mods[mi].source);
            f.origin = match f.group {
                0 => src.clone(),
                g => format!("{}:{src}", opts.lazy_names.get(g as usize - 1).map(String::as_str).unwrap_or("")),
            };
        }
    }
    Ok(Program {
        funcs,
        group_names: opts.lazy_names.clone(),
        group_inits,
        table: cx.table.clone(),
        data: cx.data.clone(),
        data_base: cx.data_base,
        stack_top,
        stack_limit: NULL_GUARD,
        heap_base,
        initial_mem: heap_base + 64 * 1024,
        exports,
        init,
        preempt: false,
        native_profile: None,
        instrument: false,
    })
}

/// A source file's name for profiles: its last three path components (after resolving `.` and
/// `..`), which tell most files apart but not where the tree was built.
fn source_tail(src: &str) -> String {
    let mut parts: Vec<&str> = vec![];
    for c in src.split(['/', '\\']) {
        match c {
            "" | "." => {}
            ".." => {
                parts.pop();
            }
            c => parts.push(c),
        }
    }
    parts[parts.len().saturating_sub(3)..].join("/")
}

fn build(cx: &mut Cx, kind: &FnKind, ctors: &[(i128, usize, usize, usize, u32)]) -> Result<l::Function, String> {
    let mods = cx.mods.clone();
    match kind {
        FnKind::Body(mi, fi) => {
            let f = &mods[*mi].functions[*fi];
            Lower::new(cx, *mi, f.name.clone()).lower_body(*fi)
        }
        FnKind::Thunk(mi, fi) => {
            let name = format!("{} (pointer)", mods[*mi].functions[*fi].name);
            Lower::new(cx, *mi, name).lower_wrapper(*mi, *fi, false)
        }
        FnKind::Export(mi, fi) => {
            let name = format!("{} (export)", mods[*mi].functions[*fi].name);
            Lower::new(cx, *mi, name).lower_wrapper(*mi, *fi, true)
        }
        FnKind::Init | FnKind::GroupInit(_) => {
            // (Init: the program's own constructors; GroupInit(g): those of load group g)
            let group = if let FnKind::GroupInit(g) = kind { *g } else { 0 };
            let name = if group == 0 { "static constructors".to_string() } else { format!("static constructors of group {group}") };
            let mut lw = Lower::new(cx, 0, name);
            let body = lw.new_block();
            lw.term(Term::Goto(body));
            lw.cur = body;
            for (_, _, mi, fi, _) in ctors.iter().filter(|c| c.4 == group) {
                let fid = lw.cx.fn_id(FnKind::Body(*mi, *fi));
                let s = sig(lw.cx, *mi, *fi);
                let rets = lw.ret_vars(&s.ret.0);
                let mut args = vec![];
                for (pty, _) in &s.params {
                    args.extend(lw.const_ops(pty, &Const::Zero)?);
                }
                lw.push(Stmt::Call { dests: rets, callee: l::Callee::Func(fid), args });
            }
            lw.term(Term::Return(vec![]));
            Ok(lw.out)
        }
        FnKind::BuiltinThunk(name) => {
            // find a declaration for the parameter types
            let decl = mods
                .iter()
                .enumerate()
                .find_map(|(mi, m)| m.functions.iter().find(|f| &f.name == name).map(|f| (mi, f)))
                .ok_or_else(|| format!("no declaration for {name}"))?;
            let (mi, f) = decl;
            let mut lw = Lower::new(cx, mi, format!("{name} (pointer)"));
            let body = lw.new_block();
            lw.term(Term::Goto(body));
            lw.cur = body;
            let mut av = vec![];
            for p in &f.params {
                let lay = lw.lay();
                let leaves = lay.leaves(&p.ty);
                let mut ops = vec![];
                for (_, leaf) in leaves {
                    for _ in 0..leaf.width() {
                        let v = lw.var(leaf.lty());
                        lw.out.params.push(v);
                        ops.push(Operand::Var(v));
                    }
                }
                av.push(ArgV { ty: p.ty.clone(), ops, signed: true });
            }
            let r = intrinsics::builtin(&mut lw, name, &av, &f.ret, false)?;
            let mut out = vec![];
            if let Some((ops, signed)) = r {
                out = ops;
                if let Type::Int(bits) = lw.lay().resolve(&f.ret).clone() {
                    if (2..=32).contains(&bits) {
                        out[0] = lw.conv(out[0], bits, signed, true);
                    }
                }
                for o in &out {
                    let t = lw.ty_of(*o);
                    lw.out.rets.push(t);
                }
            }
            lw.term(Term::Return(out));
            Ok(lw.out)
        }
    }
}
