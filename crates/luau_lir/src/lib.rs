//! Luau mid-level IR, optimization passes, structuring and emission.

pub mod emit;
pub mod ir;
pub mod minify;
pub mod passes;
pub mod split;
pub mod structure;

use std::fmt::Write;

use ir::*;

pub const PRELUDE: &str = include_str!("prelude.luau");

/// Max functions kept as module-level locals (Luau allows 200 locals per function scope,
/// and the prelude uses some). The rest live in the `FT` table.
const MAX_LOCAL_FUNCS: usize = 120;

struct ProgNames {
    local: Vec<bool>,
    glue: std::collections::HashMap<String, usize>,
    may_grow: Vec<bool>,
}
impl emit::Names for ProgNames {
    fn func(&self, id: u32) -> String {
        if self.local[id as usize] { format!("F{id}") } else { format!("FT[{id}]") }
    }
    fn glue(&self, code: &str) -> String {
        format!("GL[{}]", self.glue[code])
    }
    fn call_may_grow(&self, c: &Callee) -> bool {
        match c {
            Callee::Func(i) => self.may_grow[*i as usize],
            Callee::Extern(n) => extern_may_grow(n),
            Callee::Indirect(_) => true,
        }
    }
}

/// Runtime helpers that never grow the heap (so never replace `MEM`) and never call back into
/// arbitrary code: every prelude function defined before `heap_grow` (which therefore can't
/// reach it), the 128-bit/float-bit helpers, `free`, and Luau library functions.
fn extern_may_grow(name: &str) -> bool {
    use std::sync::OnceLock;
    static PURE: OnceLock<std::collections::HashSet<&'static str>> = OnceLock::new();
    let pure = PURE.get_or_init(|| {
        let mut s: std::collections::HashSet<&'static str> = [
            "neg128", "mul128", "cmpu128", "cmp128", "shl128", "shr128x", "shr128", "sar128", "udivmod128", "udiv128",
            "urem128", "idiv128", "irem128", "addo128", "subo128", "mulo128", "i128tof", "ftoi128", "f32_bits",
            "bits_f32", "f64_bits", "bits_f64", "roundeven", "rt_free", "rt_sys_free", "rt_dealloc", "rt_uw_save",
            "rt_uw_site", "rt_uw_load", "rt_uw_add", "rt_uw_part", "rt_uw_pop", "rt_uw_unwind", "luau::rt_uw_unwind",
        ]
        .into_iter()
        .collect();
        for l in PRELUDE.lines() {
            if let Some(rest) = l.strip_prefix("local function ") {
                let name = rest.split('(').next().unwrap_or("").trim();
                if name == "heap_grow" {
                    break;
                }
                s.insert(name);
            }
        }
        s
    });
    let lib = ["math.", "bit32.", "string.", "buffer."].iter().any(|p| name.starts_with(p));
    !(lib || pure.contains(name))
}

/// Functions that may (transitively) call something that grows the heap.
fn funcs_may_grow(p: &Program) -> Vec<bool> {
    let mut g = vec![false; p.funcs.len()];
    loop {
        let mut changed = false;
        for (i, f) in p.funcs.iter().enumerate() {
            if g[i] {
                continue;
            }
            let grows = f.blocks.iter().flat_map(|b| b.stmts.iter()).any(|s| match s {
                Stmt::Call { callee: Callee::Func(j), .. } => g[*j as usize],
                Stmt::Call { callee: Callee::Extern(n), .. } => extern_may_grow(n),
                Stmt::Call { callee: Callee::Indirect(_), .. } => true,
                _ => false,
            });
            if grows {
                g[i] = true;
                changed = true;
            }
        }
        if !changed {
            return g;
        }
    }
}

/// Distinct `luau::` glue snippets called by the program, in first-use order.
fn glue_snippets(p: &Program) -> Vec<String> {
    let mut seen = std::collections::HashSet::new();
    let mut out = vec![];
    for f in &p.funcs {
        for b in &f.blocks {
            for s in &b.stmts {
                if let Stmt::Call { callee: Callee::Extern(n), .. } = s {
                    if let Some(code) = n.strip_prefix("luau::") {
                        if seen.insert(code.to_string()) {
                            out.push(code.to_string());
                        }
                    }
                }
            }
        }
    }
    out
}

fn call_counts(p: &Program) -> Vec<usize> {
    let mut c = vec![0usize; p.funcs.len()];
    for f in &p.funcs {
        for b in &f.blocks {
            for s in &b.stmts {
                if let Stmt::Call { callee: Callee::Func(i), .. } = s {
                    c[*i as usize] += 1;
                }
            }
        }
    }
    c
}

/// Emit a whole program as a single Luau ModuleScript.
pub fn emit_program(p: &Program) -> Result<String, String> {
    emit_single(p).map(|(s, _)| s)
}

/// Native code per line of emitted Luau, roughly (x64; measured on a large program: 67 to
/// 152 bytes for 80% of its functions).
pub const NATIVE_BYTES_PER_LINE: f64 = 95.0;

/// Which functions are native under the profile (`Program::native_profile`), given each one's
/// size in lines of Luau; `None` without a profile (all are). Within a budget, the functions
/// that did the most work per (estimated) byte of native code come first; a function that
/// doesn't fit is passed over for smaller ones.
pub(crate) fn native_selection(p: &Program, lines: &[usize]) -> Option<Vec<bool>> {
    let prof = p.native_profile.as_ref()?;
    let keys: Vec<String> = p.funcs.iter().map(|f| f.profile_key()).collect();
    // (a key that several functions share splits its work among them)
    let mut sharing: std::collections::HashMap<&str, usize> = std::collections::HashMap::new();
    for k in &keys {
        *sharing.entry(k.as_str()).or_default() += 1;
    }
    let mut cands: Vec<(usize, f64)> =
        (0..p.funcs.len()).filter_map(|i| prof.work.get(&keys[i]).map(|w| (i, *w / sharing[keys[i].as_str()] as f64))).collect();
    let mut native = vec![false; p.funcs.len()];
    let Some(budget) = prof.budget else {
        for (i, _) in cands {
            native[i] = true;
        }
        return Some(native);
    };
    let cost = |i: usize| lines[i].max(1) as f64 * NATIVE_BYTES_PER_LINE;
    cands.sort_by(|a, b| (b.1 / cost(b.0)).partial_cmp(&(a.1 / cost(a.0))).unwrap_or(std::cmp::Ordering::Equal).then(a.0.cmp(&b.0)));
    let mut used = 0.0;
    let (mut n, mut work, mut all_work) = (0, 0.0, 0.0);
    for &(i, w) in &cands {
        all_work += if w.is_finite() { w } else { 0.0 };
        if used + cost(i) <= budget || w.is_infinite() {
            native[i] = true;
            used += cost(i);
            n += 1;
            work += if w.is_finite() { w } else { 0.0 };
        }
    }
    {
        eprintln!(
            "cobalt: native profile: {n} of {} profiled functions native, {:.1} MB (estimated) of {:.1} MB, {:.2}% of the work",
            cands.len(),
            used / 1e6,
            budget / 1e6,
            if all_work > 0.0 { 100.0 * work / all_work } else { 100.0 }
        );
    }
    Some(native)
}

/// Profiling (`Program::instrument`): the functions' names and the work of a pass through
/// each (an estimate: its statements outside loops), for the dump; and the dump. `PF` holds the
/// counts (see `emit::FnEmitter::profiled`). A host saves `_G.COBALT_PROFILE_DUMP()` (also the
/// module's `profile_dump`) as the profile for `--native-profile`; `_G.COBALT_PROFILE_RESET()`
/// starts the counts over.
pub(crate) fn profile_runtime(p: &Program, entry_work: &[usize]) -> String {
    let mut names = String::new();
    for (f, w) in p.funcs.iter().zip(entry_work) {
        let key: String = f.profile_key().chars().map(|c| if c == '\n' || c == '\t' { ' ' } else { c }).collect();
        writeln!(names, "{w}\t{key}").unwrap();
    }
    let mut t = String::new();
    writeln!(t, "local PF_NAMES = {}", emit::lua_string(names.as_bytes())).unwrap();
    t.push_str(
        r##"local function profile_dump(): string
	local work, calls = {}, {}
	local i = 0
	for w, key in string.gmatch(PF_NAMES, "(%d+)\t([^\n]*)\n") do
		local c, l = PF[2 * i + 1], PF[2 * i + 2]
		if c > 0 or l > 0 then
			work[key] = (work[key] or 0) + c * (tonumber(w) :: number) + l
			calls[key] = (calls[key] or 0) + c
		end
		i += 1
	end
	local keys = {}
	for k in work do
		table.insert(keys, k)
	end
	table.sort(keys, function(a, b)
		if work[a] ~= work[b] then
			return work[a] > work[b]
		end
		return a < b
	end)
	local out = table.create(#keys + 1)
	table.insert(out, "# cobalt profile: work (statements run, estimated), calls, function\n")
	for _, k in keys do
		table.insert(out, string.format("%.0f %.0f %s\n", work[k], calls[k], k))
	end
	return table.concat(out)
end
local function profile_reset()
	for k = 1, PF_N do
		PF[k] = 0
	end
end
if _G then
	(_G :: any).COBALT_PROFILE = PF;
	(_G :: any).COBALT_PROFILE_DUMP = profile_dump;
	(_G :: any).COBALT_PROFILE_RESET = profile_reset
end
"##,
    );
    t
}

/// A single module, and whether it is too large to be all native code.
fn emit_single(p: &Program) -> Result<(String, bool), String> {
    let mut out = String::new();
    out.push_str("--!native\n--!optimize 2\n--!nolint\n");
    out.push_str("-- Generated by Cobalt (https://github.com/johnnydevelops/cobalt). Do not edit.\n");
    writeln!(out, "local MEM: buffer = buffer.create({})", p.initial_mem).unwrap();
    writeln!(out, "local SP: number = {}", p.stack_top).unwrap();
    writeln!(out, "local SP_LIMIT: number = {}", p.stack_limit).unwrap();
    // stack unwinding (passes::unwind): 0, 1 while unwinding, 2 while rewinding
    writeln!(out, "local UWS: number = 0").unwrap();
    writeln!(out, "local HEAP_BASE: number = {}", p.heap_base).unwrap();
    let prelude_at = out.len();
    if !p.data.is_empty() {
        let escaped = emit::lua_string(&p.data);
        let b64 = emit::base64(&p.data);
        if b64.len() + 2 < escaped.len() {
            writeln!(out, "b64write({}, \"{}\")", p.data_base, b64).unwrap();
        } else {
            writeln!(out, "buffer.writestring(MEM, {}, {})", p.data_base, escaped).unwrap();
        }
    }
    let glue = glue_snippets(p);
    // the functions are emitted calling each other through the FT table; the hottest become
    // locals afterwards, as many as the module's locals leave room for
    let names_cb = ProgNames {
        local: vec![false; p.funcs.len()],
        glue: glue.iter().enumerate().map(|(i, c)| (c.clone(), i + 1)).collect(),
        may_grow: funcs_may_grow(p),
    };
    // the functions' text, in parallel
    let ids: Vec<usize> = (0..p.funcs.len()).collect();
    let emitted: Vec<(String, String, bool, bool, usize, usize)> = par_map(&ids, |&i| -> Result<(String, String, bool, bool, usize, usize), String> {
        let f = &p.funcs[i];
        if let Ok(filt) = std::env::var("LUAU_DUMP_LIR") {
            if f.name.contains(&filt) {
                eprintln!("=== LIR {}", f.name);
                for (bi, b) in f.blocks.iter().enumerate() {
                    if b.stmts.is_empty() && b.term == Term::Unreachable {
                        continue;
                    }
                    eprintln!("b{bi}:");
                    for s in &b.stmts {
                        eprintln!("    {s:?}");
                    }
                    eprintln!("    -> {:?}", b.term);
                }
            }
        }
        if std::env::var("LUAU_DUMP_LIR").is_ok_and(|filt| f.name.contains(&filt)) {
            let r: Vec<String> = f.vars.iter().enumerate().filter_map(|(i, v)| v.range.map(|r| format!("{i}:{:?}", r))).collect();
            eprintln!("ranges: {}", r.join(" "));
        }
        let fixed;
        let f = if structure::is_reducible(f) {
            f
        } else {
            let mut g = f.clone();
            passes::make_reducible(&mut g);
            fixed = g;
            &fixed
        };
        let st = structure::structure(f).map_err(|_| format!("irreducible control flow in {}", f.name))?;
        let e = emit::FnEmitter::new(f, &names_cb).profiled(p.instrument.then_some(i as u32));
        let header = format!("FT[{i}] = function");
        let text = e.emit(&st, &header);
        let cfg = structure::Cfg::new(f);
        let has_loop = !passes::loops::natural_loops(f, &cfg).is_empty();
        Ok((format!("\n-- {}\n", f.name.replace('\n', " ")), text, has_loop, false, i, emit::straight_stmts(f, &st.body)))
    })
    .into_iter()
    .collect::<Result<_, _>>()?;
    let entry_work: Vec<usize> = emitted.iter().map(|b| b.5).collect();
    let bodies: Vec<(String, String, bool, bool, usize)> = emitted.into_iter().map(|(a, b, c, d, e, _)| (a, b, c, d, e)).collect();
    // hottest functions become locals, the rest go through the FT table. The module's scope
    // holds at most 200 locals: those of the prelude items the program uses, ours (MEM, SP,
    // HEAP_BASE, FN, FT, ...), and the minifier's aliases and string table.
    let mut used = std::collections::HashSet::new();
    for b in &bodies {
        used.extend(idents(&b.1));
    }
    for g in &glue {
        used.extend(idents(g));
    }
    // (the data's initializer)
    used.insert("b64write".to_string());
    let prelude_locals = shaken_prelude_items(&used).iter().map(|(defs, _)| defs.len()).sum::<usize>();
    let counts = call_counts(p);
    let mut order: Vec<usize> = (0..p.funcs.len()).filter(|i| counts[*i] > 0).collect();
    order.sort_by_key(|i| std::cmp::Reverse(counts[*i]));
    let mut local = vec![false; p.funcs.len()];
    let budget = MAX_LOCAL_FUNCS.min(190usize.saturating_sub(prelude_locals + 8 + minify::MAX_ALIASES + 2 + if p.instrument { 6 } else { 0 }));
    for i in order.into_iter().take(budget) {
        local[i] = true;
    }
    let names_cb = ProgNames { local: local.clone(), ..names_cb };
    let bodies: Vec<(String, String, bool, bool, usize)> = if local.iter().any(|l| *l) {
        par_map(&bodies, |(c, t, h, _, i)| {
            let t = if local[*i] { t.replacen(&format!("FT[{i}] = function"), &format!("function F{i}"), 1) } else { t.clone() };
            (c.clone(), localize_calls(&t, &local), *h, local[*i], *i)
        })
    } else {
        bodies
    };
    let names: Vec<String> = (0..p.funcs.len()).filter(|i| local[*i]).map(|i| format!("F{i}")).collect();
    for chunk in names.chunks(32) {
        writeln!(out, "local {}", chunk.join(", ")).unwrap();
    }
    if local.iter().any(|l| !l) {
        writeln!(out, "local FT = table.create({})", p.funcs.len()).unwrap();
    }
    writeln!(out, "local FN = table.create({})", p.table.len()).unwrap();
    if p.instrument {
        writeln!(out, "local PF_N = {}\nlocal PF = table.create(PF_N, 0)", 2 * p.funcs.len()).unwrap();
    }
    // glue: Luau snippets that the program imports (`luau::` symbols)
    if !glue.is_empty() {
        writeln!(out, "local GL = table.create({})", glue.len()).unwrap();
        for (i, code) in glue.iter().enumerate() {
            writeln!(out, "GL[{}] = {code}", i + 1).unwrap();
        }
    }
    // Luau compiles a module to native code only if all of it fits its code-generation budget;
    // otherwise nothing is native. Small modules use `--!native`; large ones mark a selection
    // of functions `@native` that fits: functions with loops (largest first: interpreter
    // loops), then the smallest remaining ones (helpers).
    let lines = |t: &str| t.lines().count();
    let total: usize = bodies.iter().map(|b| lines(&b.1)).sum();
    let budget = native_budget();
    let mut marked = vec![true; bodies.len()];
    let over_budget = total > budget;
    let by_profile = {
        let mut ls = vec![0; p.funcs.len()];
        for b in &bodies {
            ls[b.4] = lines(&b.1);
        }
        native_selection(p, &ls)
    };
    let selective = over_budget || by_profile.is_some();
    if let Some(native) = &by_profile {
        // (the profile chooses)
        marked = bodies.iter().map(|b| native[b.4]).collect();
    } else if selective {
        marked = vec![false; bodies.len()];
        let mut used = 0;
        let mut order: Vec<usize> = (0..bodies.len()).filter(|k| bodies[*k].2).collect();
        order.sort_by_key(|k| std::cmp::Reverse(lines(&bodies[*k].1)));
        for k in order {
            let n = lines(&bodies[k].1);
            if used + n <= budget * 3 / 5 {
                marked[k] = true;
                used += n;
            }
        }
        let mut rest: Vec<usize> = (0..bodies.len()).filter(|k| !marked[*k]).collect();
        rest.sort_by_key(|k| lines(&bodies[*k].1));
        for k in rest {
            let n = lines(&bodies[k].1);
            if used + n > budget {
                break;
            }
            marked[k] = true;
            used += n;
        }
    }
    for (k, (comment, text, _, is_local, i)) in bodies.iter().enumerate() {
        out.push_str(comment);
        if selective && marked[k] {
            let plain = if *is_local { format!("function F{i}") } else { format!("FT[{i}] = function") };
            let native = if *is_local { format!("@native function F{i}") } else { format!("FT[{i}] = @native function") };
            out.push_str(&text.replacen(&plain, &native, 1));
        } else {
            out.push_str(text);
        }
    }
    for (slot, fid) in p.table.iter().enumerate() {
        if slot > 0 {
            writeln!(out, "FN[{slot}] = {}", emit::Names::func(&names_cb, *fid)).unwrap();
        }
    }
    if let Some(i) = p.init {
        writeln!(out, "{}()", emit::Names::func(&names_cb, i)).unwrap();
    }
    // (in one module, every load group is loaded: their constructors too)
    for (_, i) in &p.group_inits {
        writeln!(out, "{}()", emit::Names::func(&names_cb, *i)).unwrap();
    }
    if p.instrument {
        out.push_str(&profile_runtime(p, &entry_work));
    }
    out.push_str("\nreturn {\n");
    for (name, fid) in &p.exports {
        writeln!(out, "\t{name} = {},", emit::Names::func(&names_cb, *fid)).unwrap();
    }
    if p.instrument {
        out.push_str("\tprofile_dump = profile_dump,\n");
    }
    out.push_str("\tmemory = function(): buffer return MEM end,\n");
    out.push_str("}\n");
    let used = idents(&out);
    out.insert_str(prelude_at, &shaken_prelude(&used));
    if selective {
        // (after the prelude insertion, which uses a byte offset into `out`)
        out = out.replacen("--!native\n", "", 1);
    }
    Ok((out, over_budget))
}

/// Emit a program as one module, or, when it is too large for Luau's native code generator
/// and `split` allows it, as a main module plus chunks (see `split`). Returns (name, source)
/// pairs: a single `("", source)`, or `("init", ...)`, `("chunk1", ...)`, ...
pub fn emit_program_files(p: &Program, split: bool) -> Result<Vec<(String, String)>, String> {
    // far over the budget (by a cheap measure of size, a line per statement and block): split
    // without emitting it whole first
    let size: usize = p.funcs.iter().map(|f| f.blocks.iter().map(|b| b.stmts.len() + 1).sum::<usize>()).sum();
    if split && size > 4 * native_budget() {
        return split::emit_split(p, native_budget());
    }
    let (single, over_budget) = emit_single(p)?;
    if !split || !over_budget {
        return Ok(vec![(String::new(), single)]);
    }
    split::emit_split(p, native_budget())
}

/// Lines of emitted functions Luau's native code generator accepts in one module. Lune's
/// compiles ~42k such lines; Roblox Studio stops earlier ("Memory allocation limit reached for
/// native code generation" on chunks of 36k), so chunks are kept well below.
/// `LUAU_NATIVE_BUDGET` overrides it.
fn native_budget() -> usize {
    std::env::var("LUAU_NATIVE_BUDGET").ok().and_then(|v| v.parse().ok()).unwrap_or(12_000)
}

fn idents(s: &str) -> std::collections::HashSet<String> {
    let mut out = std::collections::HashSet::new();
    let b = s.as_bytes();
    let mut i = 0;
    while i < b.len() {
        if b[i].is_ascii_alphabetic() || b[i] == b'_' {
            let st = i;
            while i < b.len() && (b[i].is_ascii_alphanumeric() || b[i] == b'_') {
                i += 1;
            }
            out.insert(s[st..i].to_string());
        } else {
            i += 1;
        }
    }
    out
}

/// The prelude reduced to the items (top-level `local` definitions: the names they define, and
/// their text) that the generated code references, directly or through other items.
fn shaken_prelude_items(used: &std::collections::HashSet<String>) -> Vec<(Vec<String>, String)> {
    // split into items: each starts at a top-level `local`
    let mut items: Vec<(Vec<String>, String)> = vec![];
    for line in PRELUDE.lines() {
        if line.starts_with("local ") {
            let decl = line.trim_start_matches("local function ").trim_start_matches("local ");
            let names = decl.split(['=', '(']).next().unwrap_or("");
            let defs: Vec<String> = names
                .split(',')
                .map(|n| n.split(':').next().unwrap_or("").trim().to_string())
                .filter(|n| !n.is_empty())
                .collect();
            items.push((defs, String::new()));
        } else if line.starts_with("--") || items.is_empty() {
            continue;
        }
        let it = items.last_mut().unwrap();
        it.1.push_str(line);
        it.1.push('\n');
    }
    let mut need: std::collections::HashSet<String> = used.clone();
    let mut keep = vec![false; items.len()];
    loop {
        let mut changed = false;
        for (k, (defs, text)) in items.iter().enumerate() {
            if !keep[k] && defs.iter().any(|d| need.contains(d)) {
                keep[k] = true;
                changed = true;
                need.extend(idents(text));
            }
        }
        if !changed {
            break;
        }
    }
    items.into_iter().zip(keep).filter(|(_, k)| *k).map(|(it, _)| it).collect()
}

/// The text of `shaken_prelude_items`.
pub(crate) fn shaken_prelude(used: &std::collections::HashSet<String>) -> String {
    shaken_prelude_items(used).into_iter().map(|(_, text)| text).collect()
}

/// `FT[i]` written as `Fi` for the functions that are locals.
fn localize_calls(t: &str, local: &[bool]) -> String {
    let mut out = String::with_capacity(t.len());
    let mut rest = t;
    while let Some(k) = rest.find("FT[") {
        let (head, tail) = rest.split_at(k);
        out.push_str(head);
        let digits: String = tail[3..].chars().take_while(|c| c.is_ascii_digit()).collect();
        let after = &tail[3 + digits.len()..];
        let prev_ident = head.chars().last().is_some_and(|c| c.is_alphanumeric() || c == '_');
        match digits.parse::<usize>() {
            Ok(i) if !prev_ident && after.starts_with(']') && local.get(i).copied().unwrap_or(false) => {
                out.push('F');
                out.push_str(&digits);
                rest = &after[1..];
            }
            _ => {
                out.push_str("FT[");
                rest = &tail[3..];
            }
        }
    }
    out.push_str(rest);
    out
}

/// Threads for a link's parallel work: `COBALT_THREADS`, else the machine's.
pub fn threads() -> usize {
    std::env::var("COBALT_THREADS")
        .ok()
        .and_then(|v| v.parse().ok())
        .unwrap_or_else(|| std::thread::available_parallelism().map(|n| n.get()).unwrap_or(4))
        .max(1)
}

/// `f` on every item, on all threads: items are taken a few at a time (sizes vary a lot, so
/// threads that finish early take more).
pub fn par_each<T: Send>(items: &mut [T], f: impl Fn(&mut T) + Sync) {
    let n = threads();
    if n == 1 || items.len() < 32 {
        items.iter_mut().for_each(f);
        return;
    }
    let work = std::sync::Mutex::new(items.chunks_mut(4));
    std::thread::scope(|sc| {
        for _ in 0..n {
            sc.spawn(|| loop {
                let Some(chunk) = work.lock().unwrap().next() else { break };
                chunk.iter_mut().for_each(&f);
            });
        }
    });
}

/// `f` on every item, on all threads, with the results in order.
pub fn par_map<T: Sync, R: Send>(items: &[T], f: impl Fn(&T) -> R + Sync) -> Vec<R> {
    let mut out: Vec<(usize, Option<R>)> = (0..items.len()).map(|i| (i, None)).collect();
    par_each(&mut out, |(i, r)| *r = Some(f(&items[*i])));
    out.into_iter().map(|(_, r)| r.unwrap()).collect()
}
