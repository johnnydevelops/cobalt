//! Splitting large programs into several modules.
//!
//! Luau's native code generator compiles a module only if all of it fits its budget. A program
//! larger than that is emitted as a main module (`init`) plus chunks, each a module of its own
//! and so with its own budget: every chunk is `--!native`.
//!
//! - The stack pointer is shared through a table: `S.SS[1]`. The buffer is a local of every
//!   module (an upvalue is far cheaper than a table field, natively), kept current through
//!   `S.mem_hooks` when the heap grows into a new buffer; `S.MEM` holds it for the host.
//! - All functions are registered in `S.FT`; calls within a chunk use locals, calls to other
//!   chunks go through `FT[i]`.
//! - The stateful runtime (heap, handles, stdio...) lives in the main module and is reached
//!   through `S.rt`. Pure helpers are copied into each chunk that uses them (so Luau can still
//!   inline them).
//! - Functions in a load group (`Function::group > 0`: a program's optional parts) get chunks
//!   of their own, which are not loaded with the program: until the group is loaded, its
//!   `FT` entries are stubs that load it (all its chunks) and then make the call. The base
//!   chunks come first, so they are the ones compiled to native code if the host's budget for
//!   native code runs out.

use std::collections::{HashMap, HashSet};
use std::fmt::Write;

use crate::ir::*;
use crate::{emit, structure, PRELUDE};

struct ChunkNames {
    chunk_of: Vec<usize>,
    this: usize,
    local: Vec<bool>,
    glue: HashMap<String, usize>,
    may_grow: Vec<bool>,
}

impl emit::Names for ChunkNames {
    fn func(&self, id: u32) -> String {
        if self.chunk_of[id as usize] == self.this && self.local[id as usize] { format!("F{id}") } else { format!("FT[{id}]") }
    }
    fn glue(&self, code: &str) -> String {
        format!("GL[{}]", self.glue[code])
    }
    fn call_may_grow(&self, c: &Callee) -> bool {
        match c {
            Callee::Func(i) => self.may_grow[*i as usize],
            Callee::Extern(n) => crate::extern_may_grow(n),
            Callee::Indirect(_) => true,
        }
    }
    fn sp_in_mem(&self) -> bool {
        true
    }
}

/// Prelude items: (names defined, text, is a function).
/// The most initial memory (bytes) the main module holds itself: past it, the memory goes in
/// modules of its own (each about 8 MB of base64).
const DATA_PART: usize = 6 * 1024 * 1024;

fn prelude_items() -> Vec<(Vec<String>, String, bool)> {
    let mut items: Vec<(Vec<String>, String, bool)> = vec![];
    for line in PRELUDE.lines() {
        if line.starts_with("local ") {
            let is_fn = line.starts_with("local function ");
            let decl = line.trim_start_matches("local function ").trim_start_matches("local ");
            let names = decl.split(['=', '(']).next().unwrap_or("");
            let defs: Vec<String> = names
                .split(',')
                .map(|n| n.split(':').next().unwrap_or("").trim().to_string())
                .filter(|n| !n.is_empty())
                .collect();
            items.push((defs, String::new(), is_fn));
        } else if line.starts_with("--") || items.is_empty() {
            continue;
        }
        let it = items.last_mut().unwrap();
        it.1.push_str(line);
        it.1.push('\n');
    }
    items
}

/// The end of the Luau expression starting at `i` (Cobalt's own code: operands joined by
/// operators, calls and indexing; it ends at a second operand, a keyword, a comma, a closing
/// bracket of an outer level, or a newline after a complete operand).
fn expr_end(b: &[u8], mut i: usize) -> usize {
    let mut expect = true;
    let mut depth = 0usize;
    while i < b.len() {
        let c = b[i];
        if depth > 0 {
            match c {
                b'"' | b'\'' => {
                    let q = c;
                    i += 1;
                    while i < b.len() && b[i] != q {
                        if b[i] == b'\\' {
                            i += 1;
                        }
                        i += 1;
                    }
                }
                b'(' | b'[' | b'{' => depth += 1,
                b')' | b']' | b'}' => {
                    depth -= 1;
                    if depth == 0 {
                        expect = false;
                    }
                }
                _ => {}
            }
            i += 1;
            continue;
        }
        match c {
            b' ' | b'\t' => i += 1,
            b'\n' | b';' | b',' | b')' | b']' | b'}' if !expect || matches!(c, b')' | b']' | b'}' | b',' | b';') => return i,
            b'\n' => i += 1,
            b'(' | b'[' | b'{' => {
                depth += 1;
                i += 1;
            }
            b'"' | b'\'' => {
                if !expect {
                    return i;
                }
                let q = c;
                i += 1;
                while i < b.len() && b[i] != q {
                    if b[i] == b'\\' {
                        i += 1;
                    }
                    i += 1;
                }
                i += 1;
                expect = false;
            }
            b'.' if i + 1 < b.len() && b[i + 1] == b'.' => {
                expect = true;
                i += 2;
            }
            b'.' | b':' => i += 1,
            b'=' if !(i + 1 < b.len() && b[i + 1] == b'=') => return i,
            b'+' | b'-' | b'*' | b'/' | b'%' | b'^' | b'#' | b'<' | b'>' | b'=' | b'~' => {
                expect = true;
                i += 1;
                while i < b.len() && matches!(b[i], b'=' | b'/') {
                    i += 1;
                }
            }
            c if c.is_ascii_alphanumeric() || c == b'_' => {
                let st = i;
                while i < b.len() && (b[i].is_ascii_alphanumeric() || b[i] == b'_' || (b[i] == b'.' && b[st].is_ascii_digit())) {
                    i += 1;
                }
                let w = &b[st..i];
                let after_dot = st > 0 && matches!(b[st - 1], b'.' | b':') && !(st > 1 && b[st - 2] == b'.');
                match w {
                    b"and" | b"or" => expect = true,
                    b"not" => {}
                    b"then" | b"do" | b"end" | b"else" | b"elseif" | b"local" | b"if" | b"return" | b"while" | b"for" | b"repeat" | b"until" | b"function" => return st,
                    _ if after_dot => {}
                    _ => {
                        if !expect {
                            return st;
                        }
                        expect = false;
                    }
                }
            }
            _ => i += 1,
        }
    }
    i
}

/// Rewrite references to the shared state (`SP`, `SP_LIMIT`, `UWS`) as accesses to `MEM`,
/// where split programs keep it (emit::SP_ADDR...: a table slot was 800 bytes of native code per
/// write), outside strings and comments and not as fields themselves: reads as
/// `buffer.readu32`, assignments as `buffer.writeu32`. (`MEM` stays a local of each module.)
pub fn shared_state(src: &str) -> String {
    let b = src.as_bytes();
    let mut out = String::with_capacity(src.len() + src.len() / 8);
    let mut i = 0;
    let mut last = 0;
    while i < b.len() {
        let c = b[i];
        if c == b'"' || c == b'\'' {
            let q = c;
            i += 1;
            while i < b.len() && b[i] != q {
                if b[i] == b'\\' {
                    i += 1;
                }
                i += 1;
            }
            i += 1;
        } else if c == b'[' && i + 1 < b.len() && (b[i + 1] == b'[' || b[i + 1] == b'=') {
            // long string
            let mut j = i + 1;
            let mut eq = 0;
            while j < b.len() && b[j] == b'=' {
                eq += 1;
                j += 1;
            }
            if j < b.len() && b[j] == b'[' {
                let close = format!("]{}]", "=".repeat(eq));
                i = src[j..].find(&close).map(|k| j + k + close.len()).unwrap_or(b.len());
            } else {
                i += 1;
            }
        } else if c == b'-' && i + 1 < b.len() && b[i + 1] == b'-' {
            while i < b.len() && b[i] != b'\n' {
                i += 1;
            }
        } else if c.is_ascii_alphabetic() || c == b'_' {
            let st = i;
            while i < b.len() && (b[i].is_ascii_alphanumeric() || b[i] == b'_') {
                i += 1;
            }
            let word = &src[st..i];
            let is_field = st > 0 && (b[st - 1] == b'.' || b[st - 1] == b':');
            let addr = match word {
                "SP" => emit::SP_ADDR,
                "SP_LIMIT" => emit::SP_LIMIT_ADDR,
                "UWS" => emit::UWS_ADDR,
                _ => 0,
            };
            if !is_field && addr != 0 {
                out.push_str(&src[last..st]);
                let mut j = i;
                while j < b.len() && (b[j] == b' ' || b[j] == b'\t') {
                    j += 1;
                }
                // (a target of a multiple assignment, `SP, X = ...`, isn't supported: runtime code
                // assigns it alone. A list of values, `= SP, SP_LIMIT`, is fine.)
                if j < b.len() && b[j] == b',' {
                    let mut k = j;
                    while k < b.len() && b[k] == b',' {
                        k += 1;
                        while k < b.len() && (b[k] == b' ' || b[k] == b'\t') {
                            k += 1;
                        }
                        while k < b.len() && (b[k].is_ascii_alphanumeric() || b[k] == b'_') {
                            k += 1;
                        }
                        while k < b.len() && (b[k] == b' ' || b[k] == b'\t') {
                            k += 1;
                        }
                    }
                    assert!(
                        !(k < b.len() && b[k] == b'=' && !(k + 1 < b.len() && b[k + 1] == b'=')),
                        "cobalt: a multiple assignment to {word} (runtime code must assign it alone)"
                    );
                }
                if j < b.len() && b[j] == b'=' && !(j + 1 < b.len() && b[j + 1] == b'=') {
                    // an assignment: the value written
                    let e = expr_end(b, j + 1);
                    out.push_str(&format!("buffer.writeu32(MEM, {addr}, {})", shared_state(src[j + 1..e].trim())));
                    i = e;
                } else {
                    out.push_str(&format!("buffer.readu32(MEM, {addr})"));
                }
                last = i;
            }
        } else {
            i += 1;
        }
    }
    out.push_str(&src[last..]);
    out
}

fn emit_function(f: &Function, names: &dyn emit::Names, header: &str) -> Result<String, String> {
    emit_function_counted(f, names, header, None).map(|(t, _)| t)
}

/// `emit_function`, counting its calls and loops' iterations when `prof` (its index) is given;
/// with the work of a pass through it (see `crate::profile_runtime`).
fn emit_function_counted(f: &Function, names: &dyn emit::Names, header: &str, prof: Option<u32>) -> Result<(String, usize), String> {
    let fixed;
    let f = if structure::is_reducible(f) {
        f
    } else {
        let mut g = f.clone();
        crate::passes::make_reducible(&mut g);
        fixed = g;
        &fixed
    };
    let st = structure::structure(f).map_err(|_| format!("irreducible control flow in {}", f.name))?;
    let work = emit::straight_stmts(f, &st.body);
    let e = emit::FnEmitter::new(f, names).profiled(prof);
    Ok((format!("\n-- {}\n{}", f.name.replace('\n', " "), e.emit(&st, header)), work))
}

/// Emit `p` as a main module plus chunks of at most `budget` lines each.
/// Returns `[("init", main), ("chunk1", ...), ...]`.
pub fn emit_split(p: &Program, budget: usize) -> Result<Vec<(String, String)>, String> {
    let n = p.funcs.len();
    let may_grow = crate::funcs_may_grow(p);
    let all_glue = crate::glue_snippets(p);
    // sizes: emit once with throwaway names
    let probe = ChunkNames {
        chunk_of: vec![0; n],
        this: 0,
        local: vec![true; n],
        glue: all_glue.iter().enumerate().map(|(i, c)| (c.clone(), i + 1)).collect(),
        may_grow: may_grow.clone(),
    };
    let probed: Vec<(usize, usize)> = crate::par_map(&p.funcs.iter().enumerate().collect::<Vec<_>>(), |(i, f)| {
        emit_function_counted(f, &probe, &format!("function F{i}"), None).map(|(t, w)| (t.lines().count(), w))
    })
    .into_iter()
    .collect::<Result<_, _>>()?;
    let sizes: Vec<usize> = probed.iter().map(|x| x.0).collect();
    let entry_work: Vec<usize> = probed.iter().map(|x| x.1).collect();
    // (with a profile, only some functions are native)
    let native = crate::native_selection(p, &sizes).unwrap_or_else(|| vec![true; n]);
    // consecutive functions (emission order follows the call graph) up to the budget, group
    // by group (the base group, 0, first)
    let mut chunk_of = vec![0usize; n];
    let mut chunk_group: Vec<u32> = vec![];
    let mut nchunks = 0;
    let mut used = usize::MAX;
    let mut order_all: Vec<usize> = (0..n).collect();
    order_all.sort_by_key(|i| p.funcs[*i].group);
    for &i in &order_all {
        let g = p.funcs[i].group;
        if used.saturating_add(sizes[i]) > budget || chunk_group.last() != Some(&g) {
            nchunks += 1;
            chunk_group.push(g);
            used = 0;
        }
        chunk_of[i] = nchunks - 1;
        used += sizes[i];
    }
    let eager = chunk_group.iter().filter(|g| **g == 0).count();
    let counts = crate::call_counts(p);
    let items = prelude_items();
    // stateful prelude items: data other than the scratch buffer, and functions reaching it
    let mut stateful: HashSet<String> = ["MEM", "SP", "SP_LIMIT", "UWS", "HEAP_BASE"].iter().map(|s| s.to_string()).collect();
    for (defs, _, is_fn) in &items {
        if !is_fn && !defs.iter().any(|d| d == "SCR") {
            stateful.extend(defs.iter().cloned());
        }
    }
    loop {
        let mut changed = false;
        for (defs, text, is_fn) in &items {
            if *is_fn && !defs.iter().all(|d| stateful.contains(d)) {
                let ids = crate::idents(text);
                if ids.iter().any(|w| stateful.contains(w) && !defs.contains(w)) {
                    stateful.extend(defs.iter().cloned());
                    changed = true;
                }
            }
        }
        if !changed {
            break;
        }
    }
    let item_of: HashMap<String, usize> =
        items.iter().enumerate().flat_map(|(k, (defs, _, _))| defs.iter().map(move |d| (d.clone(), k))).collect();

    let mut files = vec![];
    let mut needed_by_chunks: HashSet<String> = HashSet::new();
    let mut main_uses: HashSet<String> = HashSet::new();
    // the chunks, in parallel: each gives its source and the runtime names it takes from the
    // main module
    let chunk_ids: Vec<usize> = (0..nchunks).collect();
    let built = crate::par_map(&chunk_ids, |&c| -> Result<(String, Vec<String>), String> {
        let mut needed_by_chunks: Vec<String> = vec![];
        let members: Vec<usize> = (0..n).filter(|i| chunk_of[*i] == c).collect();
        // glue used by this chunk
        let mut glue: Vec<String> = vec![];
        for &i in &members {
            for b in &p.funcs[i].blocks {
                for s in &b.stmts {
                    if let Stmt::Call { callee: Callee::Extern(name), .. } = s {
                        if let Some(code) = name.strip_prefix("luau::") {
                            if !glue.iter().any(|g| g == code) {
                                glue.push(code.to_string());
                            }
                        }
                    }
                }
            }
        }
        // first pass over the text to learn which prelude names it needs
        let mut local = vec![false; n];
        let mut order = members.clone();
        order.sort_by_key(|i| std::cmp::Reverse(counts[*i]));
        // runtime names this chunk uses (from a probe emission and its glue)
        let mut text_probe = String::new();
        for &i in &members {
            text_probe.push_str(&emit_function(&p.funcs[i], &probe, &format!("function F{i}"))?);
        }
        for g in &glue {
            text_probe.push_str(g);
            text_probe.push('\n');
        }
        let mut need: Vec<usize> = vec![];
        let mut seen = HashSet::new();
        let mut stack: Vec<String> = crate::idents(&text_probe).into_iter().collect();
        while let Some(w) = stack.pop() {
            if let Some(&k) = item_of.get(&w) {
                if seen.insert(k) {
                    need.push(k);
                    if !stateful.contains(&w) {
                        // a copied item brings what it uses
                        stack.extend(crate::idents(&items[k].1));
                    }
                }
            }
        }
        need.sort();
        let prelude_locals: usize = need.iter().map(|k| items[*k].0.len()).sum();
        let budget_locals = 120usize.min(185usize.saturating_sub(prelude_locals + 6));
        for &i in order.iter().take(budget_locals) {
            local[i] = true;
        }
        let names = ChunkNames {
            chunk_of: chunk_of.clone(),
            this: c,
            local: local.clone(),
            glue: glue.iter().enumerate().map(|(i, g)| (g.clone(), i + 1)).collect(),
            may_grow: may_grow.clone(),
        };
        let mut body = String::new();
        // stateful runtime names come from the main module; pure helpers are copied
        for &k in &need {
            let (defs, text, _) = &items[k];
            if defs.iter().any(|d| stateful.contains(d)) {
                for d in defs {
                    writeln!(body, "local {d} = S.rt.{d}").unwrap();
                    needed_by_chunks.push(d.clone());
                }
            } else {
                // (its functions native, as the chunk's own: see below. With a profile too:
                // they are small, and called from all over, interpreted code included; the
                // profile doesn't see them, and leaving them interpreted made the Linux
                // desktop's start take 75% longer)
                let text: String = text
                    .lines()
                    .map(|l| if l.starts_with("local function ") { format!("@native {l}\n") } else { format!("{l}\n") })
                    .collect();
                body.push_str(&shared_state(&text));
            }
        }
        let fnames: Vec<String> = members.iter().filter(|i| local[**i]).map(|i| format!("F{i}")).collect();
        for ch in fnames.chunks(32) {
            writeln!(body, "local {}", ch.join(", ")).unwrap();
        }
        if !glue.is_empty() {
            writeln!(body, "local GL = table.create({})", glue.len()).unwrap();
            for (k, g) in glue.iter().enumerate() {
                writeln!(body, "GL[{}] = {}", k + 1, shared_state(g)).unwrap();
            }
        }
        for &i in &members {
            let attr = if native[i] { "@native " } else { "" };
            let header = if local[i] { format!("{attr}function F{i}") } else { format!("FT[{i}] = {attr}function") };
            let prof = p.instrument.then_some(i as u32);
            body.push_str(&shared_state(&emit_function_counted(&p.funcs[i], &names, &header, prof)?.0));
        }
        for &i in &members {
            if local[i] {
                writeln!(body, "FT[{i}] = F{i}").unwrap();
            }
        }
        let mut src = String::new();
        // not `--!native`: the function that loads the chunk runs once, and would take a share
        // of the native code budget as large as a big C function's. Every function the chunk
        // defines for the program is `@native` instead.
        src.push_str("--!optimize 2\n--!nolint\n");
        src.push_str("-- Generated by Cobalt (https://github.com/johnnydevelops/cobalt). Do not edit.\n");
        src.push_str("return function(S)\nlocal FT, FN = S.FT, S.FN\n");
        // the buffer, as a local (replaced by the heap's growth)
        src.push_str("local MEM: buffer = S.MEM\ntable.insert(S.mem_hooks, function(m: buffer) MEM = m end)\n");
        if p.instrument {
            src.push_str("local PF: { number } = S.PF\n");
        }
        src.push_str(&body);
        src.push_str("end\n");
        Ok((src, needed_by_chunks))
    });
    for (c, r) in built.into_iter().enumerate() {
        let (src, needed) = r?;
        needed_by_chunks.extend(needed);
        files.push((format!("chunk{}", c + 1), src));
    }

    // the main module: shared state, runtime, data, chunk loading, function table, exports
    let mut main = String::new();
    // (not `--!native`, as the chunks: the main module's top level runs once, and native it
    // was its largest function, MBs of setup code; its runtime functions are `@native`)
    main.push_str("--!optimize 2\n--!nolint\n");
    main.push_str("-- Generated by Cobalt (https://github.com/johnnydevelops/cobalt). Do not edit.\n");
    writeln!(
        main,
        "local MEM: buffer = buffer.create({})\nbuffer.writeu32(MEM, {}, {})\nbuffer.writeu32(MEM, {}, {})\nlocal S = {{ MEM = MEM, mem_hooks = {{}}, FT = table.create({}), FN = table.create({}), rt = {{}} }}",
        p.initial_mem,
        emit::SP_ADDR,
        p.stack_top,
        emit::SP_LIMIT_ADDR,
        p.stack_limit,
        n,
        p.table.len()
    )
    .unwrap();
    // (the stack limit must leave room for them below: emit::SP_ADDR...)
    assert!(p.stack_limit >= 16, "the stack limit is below the shared state's slots");
    writeln!(main, "local HEAP_BASE: number = {}", p.heap_base).unwrap();
    if p.instrument {
        writeln!(main, "local PF_N = {}\nlocal PF = table.create(PF_N, 0)\nS.PF = PF", 2 * n).unwrap();
    }
    let mut tail = String::new();
    // the initial memory: in the main module, or, when it is big, in modules of its own
    // (data1, data2...: a host may limit one script's size, as Roblox does at 64 MiB), which
    // the main module runs before anything else
    let mut data_parts = 0;
    if !p.data.is_empty() {
        main_uses.insert("b64write".into());
        if p.data.len() <= DATA_PART {
            writeln!(tail, "b64write({}, \"{}\")", p.data_base, emit::base64(&p.data)).unwrap();
        } else {
            for (k, part) in p.data.chunks(DATA_PART).enumerate() {
                let at = p.data_base as usize + k * DATA_PART;
                let src = format!(
                    "--!nolint\n-- Generated by Cobalt: part {} of the initial memory\nreturn function(S: any)\n\tS.rt.b64write({at}, \"{}\")\nend\n",
                    k + 1,
                    emit::base64(part)
                );
                files.push((format!("data{}", k + 1), src));
                data_parts += 1;
            }
        }
    }
    let b64write = "b64write".to_string();
    let mut exports: Vec<&String> = needed_by_chunks.iter().collect();
    if data_parts > 0 && !exports.iter().any(|d| d.as_str() == "b64write") {
        exports.push(&b64write);
    }
    exports.sort();
    for d in &exports {
        writeln!(tail, "S.rt.{d} = {d}").unwrap();
    }
    for k in 1..=data_parts {
        // (a statement of its own: one starting with a parenthesis would continue the last)
        writeln!(tail, "local data{k} = if script then require(script:WaitForChild(\"data{k}\")) else require(\"@self/data{k}\")\ndata{k}(S)").unwrap();
    }
    writeln!(tail, "local FT, FN = S.FT, S.FN").unwrap();
    // loading every chunk takes a while (and their native compilation): with a host scheduler,
    // the loader yields now and then, so a host's script timeout (Roblox's) is not reached
    tail.push_str(
        "local load_host = task or (_G and (_G :: any).task)\nlocal load_turn = os.clock()\nlocal function load_chunk(m: any)\n\tm(S)\n\tif load_host and os.clock() - load_turn > 0.2 then\n\t\tload_host.wait()\n\t\tload_turn = os.clock()\n\tend\nend\n",
    );
    // a host can show progress: _G.COBALT_LOAD_PROGRESS(i, n) before chunk i is required (and
    // compiled to native code), and with i = n + 1 when all are
    writeln!(
        tail,
        "local function load_progress(i: number)\n\tlocal f = _G and (_G :: any).COBALT_LOAD_PROGRESS\n\tif f then\n\t\tf(i, {eager})\n\tend\nend"
    )
    .unwrap();
    for c in 0..eager {
        writeln!(tail, "load_progress({})", c + 1).unwrap();
        writeln!(tail, "load_chunk(if script then require(script:WaitForChild(\"chunk{0}\")) else require(\"@self/chunk{0}\"))", c + 1).unwrap();
    }
    writeln!(tail, "load_progress({})", eager + 1).unwrap();
    if eager < nchunks {
        tail.push_str(&lazy_groups(p, &chunk_of, &chunk_group));
        main_uses.insert("CO_THREADS".into());
    }
    for (slot, fid) in p.table.iter().enumerate() {
        if slot > 0 {
            writeln!(tail, "FN[{slot}] = FT[{fid}]").unwrap();
        }
    }
    if let Some(i) = p.init {
        writeln!(tail, "FT[{i}]()").unwrap();
    }
    if p.instrument {
        tail.push_str(&crate::profile_runtime(p, &entry_work));
    }
    tail.push_str("\nreturn {\n");
    for (name, fid) in &p.exports {
        writeln!(tail, "\t{name} = FT[{fid}],").unwrap();
    }
    if p.instrument {
        tail.push_str("\tprofile_dump = profile_dump,\n");
    }
    tail.push_str("\tmemory = function(): buffer return S.MEM end,\n}\n");
    let mut used = crate::idents(&tail);
    used.extend(main_uses);
    used.extend(needed_by_chunks.iter().cloned());
    // growing the heap replaces the buffer: every module's local `MEM` follows
    let prelude = crate::shaken_prelude(&used);
    const GROW: &str = "\tMEM = nb\n";
    let prelude = if prelude.contains(GROW) {
        prelude.replacen(GROW, "\tMEM = nb\n\tS.MEM = nb\n\tfor _, h in S.mem_hooks do h(nb) end\n", 1)
    } else {
        prelude
    };
    let prelude: String = prelude
        .lines()
        .map(|l| if l.starts_with("local function ") { format!("@native {l}\n") } else { format!("{l}\n") })
        .collect();
    main.push_str(&shared_state(&prelude));
    main.push_str(&tail);
    files.insert(0, ("init".to_string(), main));
    // the load groups' chunks, for a host that ships them apart (not a module: "@" names are
    // written beside the program's folder, see the driver)
    let ngroups = chunk_group.iter().copied().max().unwrap_or(0) as usize;
    if ngroups > 0 {
        let mut m = String::new();
        for g in 1..=ngroups {
            let name = p.group_names.get(g - 1).cloned().unwrap_or_else(|| format!("group{g}"));
            let cs: Vec<String> = (0..chunk_group.len()).filter(|c| chunk_group[*c] as usize == g).map(|c| (c + 1).to_string()).collect();
            writeln!(m, "{name} {}", cs.join(" ")).unwrap();
        }
        files.push(("@groups".to_string(), m));
    }
    Ok(files)
}

/// The loader of the load groups, and the stubs standing in for their functions until then.
/// Loading yields now and then (it compiles chunks to native code): to the program's scheduler
/// inside one of its threads, else to the host. A host can show it: `_G.COBALT_LOAD_GROUP(name,
/// i, n)` before chunk i of n, and with i = n + 1 when the group is loaded.
fn lazy_groups(p: &Program, chunk_of: &[usize], chunk_group: &[u32]) -> String {
    let mut t = String::new();
    let ngroups = chunk_group.iter().copied().max().unwrap_or(0) as usize;
    t.push_str("local LZ_STATE = table.create(");
    writeln!(t, "{ngroups}, 0)").unwrap();
    t.push_str("local LZ_NAMES = {");
    for g in 1..=ngroups {
        let name = p.group_names.get(g - 1).cloned().unwrap_or_else(|| format!("group{g}"));
        write!(t, "{:?}, ", name).unwrap();
    }
    t.push_str("}\nlocal LZ_CHUNKS = {");
    for g in 1..=ngroups {
        let cs: Vec<String> = (0..chunk_group.len()).filter(|c| chunk_group[*c] as usize == g).map(|c| (c + 1).to_string()).collect();
        write!(t, "{{{}}}, ", cs.join(", ")).unwrap();
    }
    t.push_str("}\nlocal LZ_FN = {");
    for g in 1..=ngroups {
        let pairs: Vec<String> = p
            .table
            .iter()
            .enumerate()
            .filter(|(slot, fid)| *slot > 0 && p.funcs[**fid as usize].group as usize == g)
            .map(|(slot, fid)| format!("{slot}, {fid}"))
            .collect();
        write!(t, "{{{}}}, ", pairs.join(", ")).unwrap();
    }
    t.push_str("}\n");
    // each group's static constructors (a function in the program's own chunks), run once it
    // is loaded
    t.push_str("local LZ_INIT = {");
    for (g, fid) in &p.group_inits {
        write!(t, "[{g}] = {fid}, ").unwrap();
    }
    t.push_str("}\n");
    t.push_str(
        "local function load_yield()
\tlocal y = CO_THREADS[coroutine.running()]
\tif y then
\t\ty()
\telseif load_host and coroutine.isyieldable() then
\t\tload_host.wait()
\telse
\t\treturn false
\tend
\tload_turn = os.clock()
\treturn true
end
-- loading requires modules, which may yield to the host (Lune's require does): a program
-- thread hands it to a host task and waits for it
local LZ_ERR = {}
local function load_now(g: number)
\tlocal hook = _G and (_G :: any).COBALT_LOAD_GROUP
\tlocal cs = LZ_CHUNKS[g]
\tload_turn = os.clock()
\tlocal ok, err = pcall(function()
\t\tfor k, c in cs do
\t\t\tif hook then hook(LZ_NAMES[g], k, #cs) end
\t\t\tlocal m: any = if script then require(script:WaitForChild(`chunk{c}`)) else require(`@self/chunk{c}`)
\t\t\tm(S)
\t\t\tif os.clock() - load_turn > 0.1 then load_yield() end
\t\tend
\tend)
\tif not ok then
\t\tLZ_ERR[g] = err
\telse
\t\tlocal f = LZ_FN[g]
\t\tfor k = 1, #f, 2 do
\t\t\tFN[f[k]] = FT[f[k + 1]]
\t\tend
\t\t-- its constructors; a host that runs programs as processes (whose globals it swaps)
\t\t-- may run them itself: S.group_ctors(name, function)
\t\tif LZ_INIT[g] then
\t\t\tlocal h = S.group_ctors
\t\t\tlocal ok2, err2 = pcall(function()
\t\t\t\tif h then h(LZ_NAMES[g], LZ_INIT[g]) else FT[LZ_INIT[g]]() end
\t\t\tend)
\t\t\tif not ok2 then LZ_ERR[g] = err2 end
\t\tend
\t\tif hook then hook(LZ_NAMES[g], #cs + 1, #cs) end
\tend
\tLZ_STATE[g] = 2
end
local function load_group(g: number)
\tif LZ_STATE[g] == 0 then
\t\tLZ_STATE[g] = 1
\t\tif CO_THREADS[coroutine.running()] and load_host then
\t\t\tload_host.spawn(load_now, g)
\t\telse
\t\t\tload_now(g)
\t\tend
\tend
\twhile LZ_STATE[g] ~= 2 do
\t\tif not load_yield() then error(`cobalt: {LZ_NAMES[g]} is still loading`) end
\tend
\tif LZ_ERR[g] then error(`cobalt: loading {LZ_NAMES[g]}: {LZ_ERR[g]}`, 0) end
end
-- for a host: load a group by its name (true if there is one)
S.load_group_named = function(name: string): boolean
\tfor g, n in LZ_NAMES do
\t\tif n == name then
\t\t\tload_group(g)
\t\t\treturn true
\t\tend
\tend
\treturn false
end
-- for a host whose threads can sleep: start loading a group by its name in a host task, and
-- say where it is (0: not started (no host tasks here: load_group_named loads it), 1: loading,
-- 2: loaded, -1: no such group), so that its threads wait for it asleep instead of yielding
-- to each other all the while
S.load_group_begin = function(name: string): number
\tfor g, n in LZ_NAMES do
\t\tif n == name then
\t\t\tif LZ_STATE[g] == 0 and load_host then
\t\t\t\tLZ_STATE[g] = 1
\t\t\t\tload_host.spawn(load_now, g)
\t\t\tend
\t\t\treturn LZ_STATE[g]
\t\tend
\tend
\treturn -1
end
",
    );
    // the stubs
    for g in 1..=ngroups {
        let ids: Vec<String> = (0..p.funcs.len()).filter(|i| chunk_group[chunk_of[*i]] as usize == g).map(|i| i.to_string()).collect();
        for part in ids.chunks(2000) {
            writeln!(t, "for _, i in {{{}}} do\n\tFT[i] = function(...)\n\t\tload_group({g})\n\t\treturn FT[i](...)\n\tend\nend", part.join(", ")).unwrap();
        }
    }
    t
}
