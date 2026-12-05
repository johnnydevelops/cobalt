//! Splitting large programs into several modules.
//!
//! Luau's native code generator compiles a module only if all of it fits its budget. A program
//! larger than that is emitted as a main module (`init`) plus chunks, each a module of its own
//! and so with its own budget: every chunk is `--!native`.
//!
//! - The buffer and the stack pointer are shared through a table: `S.MEM`, `S.SP`.
//! - All functions are registered in `S.FT`; calls within a chunk use locals, calls to other
//!   chunks go through `FT[i]`.
//! - The stateful runtime (heap, handles, stdio...) lives in the main module and is reached
//!   through `S.rt`. Pure helpers are copied into each chunk that uses them (so Luau can still
//!   inline them).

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
}

/// Prelude items: (names defined, text, is a function).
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

/// Rewrite references to the shared state (`MEM`, `SP`) as fields of `S`, outside strings and
/// comments and not as fields themselves.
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
            if !is_field && (word == "MEM" || word == "SP" || word == "SP_LIMIT") {
                out.push_str(&src[last..st]);
                out.push_str("S.");
                out.push_str(word);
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
    let e = emit::FnEmitter::new(f, names);
    Ok(format!("\n-- {}\n{}", f.name.replace('\n', " "), e.emit(&st, header)))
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
    let mut sizes = vec![0usize; n];
    for (i, f) in p.funcs.iter().enumerate() {
        sizes[i] = emit_function(f, &probe, &format!("function F{i}"))?.lines().count();
    }
    // consecutive functions (emission order follows the call graph) up to the budget
    let mut chunk_of = vec![0usize; n];
    let mut nchunks = 0;
    let mut used = usize::MAX;
    for i in 0..n {
        if used.saturating_add(sizes[i]) > budget {
            nchunks += 1;
            used = 0;
        }
        chunk_of[i] = nchunks - 1;
        used += sizes[i];
    }
    let counts = crate::call_counts(p);
    let items = prelude_items();
    // stateful prelude items: data other than the scratch buffer, and functions reaching it
    let mut stateful: HashSet<String> = ["MEM", "SP", "SP_LIMIT", "HEAP_BASE"].iter().map(|s| s.to_string()).collect();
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
    for c in 0..nchunks {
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
        let budget_locals = 120usize.min(185usize.saturating_sub(prelude_locals + 4));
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
                    needed_by_chunks.insert(d.clone());
                }
            } else {
                body.push_str(&shared_state(text));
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
            let header = if local[i] { format!("function F{i}") } else { format!("FT[{i}] = function") };
            body.push_str(&shared_state(&emit_function(&p.funcs[i], &names, &header)?));
        }
        for &i in &members {
            if local[i] {
                writeln!(body, "FT[{i}] = F{i}").unwrap();
            }
        }
        let mut src = String::new();
        src.push_str("--!native\n--!optimize 2\n--!nolint\n");
        src.push_str("-- Generated by Cobalt (https://github.com/johnnydevelops/cobalt). Do not edit.\n");
        src.push_str("return function(S)\nlocal FT, FN = S.FT, S.FN\n");
        src.push_str(&body);
        src.push_str("end\n");
        files.push((format!("chunk{}", c + 1), src));
    }

    // the main module: shared state, runtime, data, chunk loading, function table, exports
    let mut main = String::new();
    main.push_str("--!native\n--!optimize 2\n--!nolint\n");
    main.push_str("-- Generated by Cobalt (https://github.com/johnnydevelops/cobalt). Do not edit.\n");
    writeln!(
        main,
        "local S = {{ MEM = buffer.create({}), SP = {}, SP_LIMIT = {}, FT = table.create({}), FN = table.create({}), rt = {{}} }}",
        p.initial_mem,
        p.stack_top,
        p.stack_limit,
        n,
        p.table.len()
    )
    .unwrap();
    writeln!(main, "local HEAP_BASE: number = {}", p.heap_base).unwrap();
    let mut tail = String::new();
    if !p.data.is_empty() {
        writeln!(tail, "b64write({}, \"{}\")", p.data_base, emit::base64(&p.data)).unwrap();
        main_uses.insert("b64write".into());
    }
    let mut exports: Vec<&String> = needed_by_chunks.iter().collect();
    exports.sort();
    for d in &exports {
        writeln!(tail, "S.rt.{d} = {d}").unwrap();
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
        "local function load_progress(i: number)\n\tlocal f = _G and (_G :: any).COBALT_LOAD_PROGRESS\n\tif f then\n\t\tf(i, {nchunks})\n\tend\nend"
    )
    .unwrap();
    for c in 0..nchunks {
        writeln!(tail, "load_progress({})", c + 1).unwrap();
        writeln!(tail, "load_chunk(if script then require(script:WaitForChild(\"chunk{0}\")) else require(\"@self/chunk{0}\"))", c + 1).unwrap();
    }
    writeln!(tail, "load_progress({})", nchunks + 1).unwrap();
    for (slot, fid) in p.table.iter().enumerate() {
        if slot > 0 {
            writeln!(tail, "FN[{slot}] = FT[{fid}]").unwrap();
        }
    }
    if let Some(i) = p.init {
        writeln!(tail, "FT[{i}]()").unwrap();
    }
    tail.push_str("\nreturn {\n");
    for (name, fid) in &p.exports {
        writeln!(tail, "\t{name} = FT[{fid}],").unwrap();
    }
    tail.push_str("\tmemory = function(): buffer return S.MEM end,\n}\n");
    let mut used = crate::idents(&tail);
    used.extend(main_uses);
    used.extend(needed_by_chunks.iter().cloned());
    main.push_str(&shared_state(&crate::shaken_prelude(&used)));
    main.push_str(&tail);
    files.insert(0, ("init".to_string(), main));
    Ok(files)
}
