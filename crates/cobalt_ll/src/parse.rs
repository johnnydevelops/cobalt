//! Parser for textual LLVM IR (the subset clang emits, tolerant of unknown attributes).

use std::collections::HashMap;

use crate::ast::*;
use crate::lex::{Tok, lex, logical_lines};

pub fn parse_module(text: &str) -> Result<Module, String> {
    let lines = logical_lines(text);
    let mut m = Module::default();
    let mut i = 0;
    while i < lines.len() {
        let line = lines[i].trim();
        i += 1;
        if line.is_empty() || line.starts_with('!') || line.starts_with("uselistorder") {
            continue;
        }
        let toks = lex(line)?;
        if toks.is_empty() {
            continue;
        }
        let ctx = |e: String| format!("{e}\n  in: {}", truncate(line));
        match &toks[0] {
            Tok::Ident(k) if k == "source_filename" => {
                if let Some(Tok::Str(s)) = toks.get(2) {
                    m.source = String::from_utf8_lossy(s).into_owned();
                }
            }
            Tok::Ident(k) if k == "target" => match (toks.get(1), toks.get(3)) {
                (Some(Tok::Ident(w)), Some(Tok::Str(s))) if w == "triple" => m.triple = String::from_utf8_lossy(s).into_owned(),
                (Some(Tok::Ident(w)), Some(Tok::Str(s))) if w == "datalayout" => {
                    m.datalayout = String::from_utf8_lossy(s).into_owned()
                }
                _ => {}
            },
            Tok::Ident(k) if k == "module" => {
                if let Some(Tok::Str(s)) = toks.get(2) {
                    m.asm.push(String::from_utf8_lossy(s).into_owned());
                }
            }
            Tok::Ident(k) if k == "attributes" => {
                let Some(Tok::AttrRef(n)) = toks.get(1) else { return Err(ctx("bad attributes line".into())) };
                let mut p = P::new(&toks[3..]);
                p.expect('{').map_err(ctx)?;
                let attrs = p.attr_list().map_err(ctx)?;
                m.attr_groups.insert(*n, attrs);
            }
            Tok::Comdat(_) => {}
            Tok::Local(name) => {
                // %T = type ...
                let mut p = P::new(&toks[2..]);
                p.ident("type").map_err(ctx)?;
                let t = if p.eat_ident("opaque") { Type::Opaque } else { p.ty().map_err(ctx)? };
                m.types.insert(name.clone(), t);
            }
            Tok::Global(name) => {
                let mut p = P::new(&toks[2..]);
                p.global(name, &mut m).map_err(ctx)?;
            }
            Tok::Ident(k) if k == "declare" || k == "define" => {
                let mut p = P::new(&toks[1..]);
                let mut f = p.fn_header().map_err(ctx)?;
                if k == "define" {
                    // body lines up to the closing brace
                    let start = i;
                    while i < lines.len() && lines[i].trim() != "}" {
                        i += 1;
                    }
                    let body = &lines[start..i];
                    i += 1;
                    parse_body(&mut f, body).map_err(|e| format!("{e}\n  in function @{}", f.name))?;
                }
                m.functions.push(f);
            }
            _ => return Err(ctx("unrecognized top-level entity".into())),
        }
    }
    // sections from `#pragma clang section`: attributes of the global's group, by its kind
    // (zero-initialized data is bss, as LLVM decides)
    for (gi, n) in std::mem::take(&mut m.global_attr_refs) {
        let Some(attrs) = m.attr_groups.get(&n) else { continue };
        let g = &mut m.globals[gi];
        if g.section.is_some() || g.init.is_none() {
            continue;
        }
        let zero = matches!(g.init, Some(Const::Zero | Const::Null | Const::Int(0)))
            || matches!(&g.init, Some(Const::Float(x)) if *x == 0.0);
        let key = if g.constant { "rodata-section" } else if zero { "bss-section" } else { "data-section" };
        if let Some((_, Some(v))) = attrs.iter().find(|(k, _)| k == key) {
            g.section = Some(v.clone());
        }
    }
    // a C++ guard variable (`_ZGV` + the guarded name less `_Z`) where its variable is: clang
    // doesn't place guards by the pragma, and a guard outside its variable's section survives
    // where the variable is reset (a program's section image in a host that runs it again)
    let by_name: std::collections::HashMap<String, usize> = m.globals.iter().enumerate().map(|(i, g)| (g.name.clone(), i)).collect();
    for gi in 0..m.globals.len() {
        let g = &m.globals[gi];
        if g.section.is_some() || !g.name.starts_with("_ZGV") {
            continue;
        }
        let guarded = format!("_Z{}", &g.name[4..]);
        if let Some(sec) = by_name.get(&guarded).and_then(|&i| m.globals[i].section.clone()) {
            m.globals[gi].section = Some(sec);
        }
    }
    // resolve attribute groups
    for f in &mut m.functions {
        for g in std::mem::take(&mut f.attr_groups) {
            if let Some(a) = m.attr_groups.get(&g) {
                f.attrs.extend(a.iter().cloned());
            }
        }
    }
    Ok(m)
}

fn truncate(s: &str) -> String {
    if s.len() > 200 { format!("{}...", &s[..s.char_indices().nth(200).map(|c| c.0).unwrap_or(s.len())]) } else { s.to_string() }
}

/// Parses a function body: blocks and instructions.
fn parse_body(f: &mut Function, lines: &[String]) -> Result<(), String> {
    // labels in order; an unlabeled entry block takes the next unnamed number
    let mut labels: HashMap<String, u32> = HashMap::new();
    let mut tok_lines = vec![];
    let unnamed_params = f.local_names.iter().filter(|n| n.parse::<u32>().is_ok()).count();
    let mut nblocks = 0u32;
    for (li, line) in lines.iter().enumerate() {
        let toks = lex(line)?;
        if toks.is_empty() || matches!(&toks[0], Tok::Ident(s) if s.starts_with("#dbg_")) {
            continue;
        }
        let label = match (&toks[0], toks.get(1)) {
            (Tok::Ident(n), Some(Tok::Punct(':'))) if toks.len() == 2 => Some(n.clone()),
            (Tok::Int(n), Some(Tok::Punct(':'))) if toks.len() == 2 => Some(n.to_string()),
            (Tok::Str(n), Some(Tok::Punct(':'))) if toks.len() == 2 => Some(String::from_utf8_lossy(n).into_owned()),
            _ => None,
        };
        if let Some(l) = label {
            labels.insert(l.clone(), nblocks);
            nblocks += 1;
            f.blocks.push(Block { name: l, instrs: vec![] });
        } else {
            if f.blocks.is_empty() {
                let name = unnamed_params.to_string();
                labels.insert(name.clone(), 0);
                nblocks += 1;
                f.blocks.push(Block { name, instrs: vec![] });
            }
            tok_lines.push((li, f.blocks.len() - 1, toks));
        }
    }
    let mut locals: HashMap<String, u32> = f.local_names.iter().enumerate().map(|(i, n)| (n.clone(), i as u32)).collect();
    for (li, bi, toks) in tok_lines {
        let mut p = P::new(&toks);
        p.locals = Some(std::mem::take(&mut locals));
        p.local_names = std::mem::take(&mut f.local_names);
        p.labels = Some(&labels);
        let r = p.instr();
        locals = p.locals.take().unwrap();
        f.local_names = std::mem::take(&mut p.local_names);
        match r {
            Ok(Some(ins)) => f.blocks[bi].instrs.push(ins),
            Ok(None) => {}
            Err(e) => return Err(format!("{e}\n  in: {}", truncate(lines[li].trim()))),
        }
    }
    Ok(())
}

struct P<'a> {
    t: &'a [Tok],
    i: usize,
    locals: Option<HashMap<String, u32>>,
    local_names: Vec<String>,
    labels: Option<&'a HashMap<String, u32>>,
}

const CONST_KEYWORDS: &[&str] = &[
    "true", "false", "null", "none", "undef", "poison", "zeroinitializer", "getelementptr", "ptrtoint", "inttoptr",
    "bitcast", "addrspacecast", "trunc", "zext", "sext", "fptrunc", "fpext", "fptoui", "fptosi", "uitofp", "sitofp",
    "add", "sub", "mul", "shl", "xor", "and", "or", "lshr", "ashr", "icmp", "fcmp", "select", "extractelement",
    "insertelement", "shufflevector", "blockaddress", "dso_local_equivalent", "no_cfi", "splat", "asm", "ptrauth",
];

fn is_type_keyword(s: &str) -> bool {
    matches!(
        s,
        "void" | "half" | "bfloat" | "float" | "double" | "fp128" | "x86_fp80" | "ppc_fp128" | "ptr" | "label" | "metadata" | "token"
            | "x86_amx"
    ) || (s.len() > 1 && s.starts_with('i') && s[1..].bytes().all(|c| c.is_ascii_digit()))
}

fn linkage(s: &str) -> Option<Linkage> {
    Some(match s {
        "private" => Linkage::Private,
        "internal" => Linkage::Internal,
        "available_externally" => Linkage::AvailableExternally,
        "linkonce" | "linkonce_odr" => Linkage::LinkOnce,
        "weak" | "weak_odr" => Linkage::Weak,
        "common" => Linkage::Common,
        "appending" => Linkage::Appending,
        "extern_weak" => Linkage::ExternWeak,
        "external" => Linkage::External,
        _ => return None,
    })
}

/// Decode an LLVM hexadecimal float literal (without `0x`) into a double.
pub fn hex_float(h: &str) -> Result<f64, String> {
    let err = || format!("bad hex float 0x{h}");
    let parse = |s: &str| u128::from_str_radix(s, 16).map_err(|_| err());
    Ok(match h.as_bytes().first() {
        Some(b'K') => {
            // x86_fp80: 16-bit sign+exponent, 64-bit mantissa with explicit integer bit
            let v = parse(&h[1..])?;
            let se = (v >> 64) as u16;
            let mant = v as u64;
            let sign = if se & 0x8000 != 0 { -1.0 } else { 1.0 };
            let exp = (se & 0x7fff) as i32;
            if exp == 0x7fff {
                if mant << 1 == 0 { sign * f64::INFINITY } else { f64::NAN }
            } else {
                sign * (mant as f64) * 2f64.powi(exp - 16383 - 63)
            }
        }
        Some(b'L') => {
            // fp128: low 64 bits first, then high 64 bits
            let lo = u64::from_str_radix(&h[1..17], 16).map_err(|_| err())?;
            let hi = u64::from_str_radix(&h[17..33], 16).map_err(|_| err())?;
            let sign = if hi >> 63 != 0 { -1.0 } else { 1.0 };
            let exp = ((hi >> 48) & 0x7fff) as i32;
            let mant_hi = hi & 0xffff_ffff_ffff;
            if exp == 0x7fff {
                if mant_hi == 0 && lo == 0 { sign * f64::INFINITY } else { f64::NAN }
            } else {
                let frac = (mant_hi as f64) * 2f64.powi(-48) + (lo as f64) * 2f64.powi(-112);
                let lead = if exp == 0 { 0.0 } else { 1.0 };
                let e = if exp == 0 { -16382 } else { exp - 16383 };
                sign * (lead + frac) * 2f64.powi(e)
            }
        }
        Some(b'M') => {
            // ppc_fp128: two doubles (high first); their sum
            let hi = u64::from_str_radix(&h[1..17], 16).map_err(|_| err())?;
            let lo = u64::from_str_radix(&h[17..33], 16).map_err(|_| err())?;
            f64::from_bits(hi) + f64::from_bits(lo)
        }
        Some(b'H') => half_to_f64(u16::from_str_radix(&h[1..], 16).map_err(|_| err())?),
        Some(b'R') => f32::from_bits((u16::from_str_radix(&h[1..], 16).map_err(|_| err())? as u32) << 16) as f64,
        _ => f64::from_bits(u64::from_str_radix(h, 16).map_err(|_| err())?),
    })
}

fn half_to_f64(b: u16) -> f64 {
    let sign = if b & 0x8000 != 0 { -1.0 } else { 1.0 };
    let exp = ((b >> 10) & 0x1f) as i32;
    let mant = (b & 0x3ff) as f64;
    match exp {
        0 => sign * mant * 2f64.powi(-24),
        31 => {
            if mant == 0.0 { sign * f64::INFINITY } else { f64::NAN }
        }
        _ => sign * (1.0 + mant / 1024.0) * 2f64.powi(exp - 15),
    }
}

impl<'a> P<'a> {
    fn new(t: &'a [Tok]) -> Self {
        P { t, i: 0, locals: None, local_names: vec![], labels: None }
    }
    fn peek(&self) -> Option<&'a Tok> {
        self.t.get(self.i)
    }
    fn peek_at(&self, k: usize) -> Option<&'a Tok> {
        self.t.get(self.i + k)
    }
    fn next(&mut self) -> Result<&'a Tok, String> {
        let t = self.t.get(self.i).ok_or_else(|| "unexpected end of line".to_string())?;
        self.i += 1;
        Ok(t)
    }
    fn is_punct(&self, c: char) -> bool {
        self.peek() == Some(&Tok::Punct(c))
    }
    fn eat(&mut self, c: char) -> bool {
        if self.is_punct(c) {
            self.i += 1;
            true
        } else {
            false
        }
    }
    fn expect(&mut self, c: char) -> Result<(), String> {
        if self.eat(c) { Ok(()) } else { Err(format!("expected '{c}', found {:?}", self.peek())) }
    }
    fn is_ident(&self, s: &str) -> bool {
        matches!(self.peek(), Some(Tok::Ident(x)) if x == s)
    }
    fn eat_ident(&mut self, s: &str) -> bool {
        if self.is_ident(s) {
            self.i += 1;
            true
        } else {
            false
        }
    }
    fn ident(&mut self, s: &str) -> Result<(), String> {
        if self.eat_ident(s) { Ok(()) } else { Err(format!("expected '{s}', found {:?}", self.peek())) }
    }
    fn any_ident(&mut self) -> Result<String, String> {
        match self.next()? {
            Tok::Ident(s) => Ok(s.clone()),
            t => Err(format!("expected keyword, found {t:?}")),
        }
    }
    fn int(&mut self) -> Result<i128, String> {
        match self.next()? {
            Tok::Int(n) => Ok(*n),
            t => Err(format!("expected integer, found {t:?}")),
        }
    }
    /// Skip a balanced parenthesized group if one follows.
    fn skip_parens(&mut self) {
        if !self.is_punct('(') {
            return;
        }
        let mut depth = 0;
        while let Some(t) = self.peek() {
            self.i += 1;
            match t {
                Tok::Punct('(') => depth += 1,
                Tok::Punct(')') => {
                    depth -= 1;
                    if depth == 0 {
                        return;
                    }
                }
                _ => {}
            }
        }
    }
    fn skip_to_end(&mut self) {
        self.i = self.t.len();
    }
    /// Value of `align N` anywhere in the rest of the line, then skip it all.
    fn trailing_align(&mut self) -> u32 {
        let mut a = 0;
        while self.i < self.t.len() {
            if self.is_ident("align") {
                if let Some(Tok::Int(n)) = self.peek_at(1) {
                    a = *n as u32;
                }
            }
            self.i += 1;
        }
        a
    }

    fn local(&mut self, name: &str) -> u32 {
        let locals = self.locals.as_mut().expect("local outside function");
        if let Some(i) = locals.get(name) {
            return *i;
        }
        let i = self.local_names.len() as u32;
        self.local_names.push(name.to_string());
        locals.insert(name.to_string(), i);
        i
    }
    fn label(&mut self) -> Result<u32, String> {
        self.ident("label")?;
        match self.next()? {
            Tok::Local(n) => self.labels.and_then(|l| l.get(n).copied()).ok_or_else(|| format!("unknown label %{n}")),
            t => Err(format!("expected label, found {t:?}")),
        }
    }

    // ------------------------------------------------------------------ types

    fn ty(&mut self) -> Result<Type, String> {
        let mut t = self.base_ty()?;
        loop {
            if self.is_punct('(') {
                // function type
                self.i += 1;
                let mut params = vec![];
                let mut va = false;
                while !self.eat(')') {
                    if self.peek() == Some(&Tok::Ellipsis) {
                        self.i += 1;
                        va = true;
                    } else {
                        params.push(self.ty()?);
                        self.skip_param_attrs(&mut None, &mut None)?;
                    }
                    self.eat(',');
                }
                t = Type::Func(Box::new(t), params, va);
            } else if self.eat('*') {
                t = Type::Ptr;
            } else {
                return Ok(t);
            }
        }
    }

    fn base_ty(&mut self) -> Result<Type, String> {
        match self.next()? {
            Tok::Ident(s) => Ok(match s.as_str() {
                "void" => Type::Void,
                "half" => Type::Half,
                "bfloat" => Type::BFloat,
                "float" => Type::Float,
                "double" => Type::Double,
                "fp128" => Type::LongDouble(128),
                "x86_fp80" => Type::LongDouble(80),
                "ppc_fp128" => Type::LongDouble(129),
                "label" => Type::Label,
                "metadata" => Type::Metadata,
                "token" => Type::Token,
                "ptr" => {
                    if self.eat_ident("addrspace") {
                        self.skip_parens();
                    }
                    Type::Ptr
                }
                s if s.starts_with('i') => Type::Int(s[1..].parse().map_err(|_| format!("bad type {s}"))?),
                s => return Err(format!("unknown type {s}")),
            }),
            Tok::Local(n) => Ok(Type::Named(n.clone())),
            Tok::Punct('[') => {
                let n = self.int()? as u64;
                self.ident("x")?;
                let e = self.ty()?;
                self.expect(']')?;
                Ok(Type::Array(n, Box::new(e)))
            }
            Tok::Punct('<') => {
                if self.eat('{') {
                    let f = self.struct_fields()?;
                    self.expect('>')?;
                    return Ok(Type::Struct(f, true));
                }
                self.eat_ident("vscale");
                if self.is_ident("x") {
                    self.i += 1;
                }
                let n = self.int()? as u32;
                self.ident("x")?;
                let e = self.ty()?;
                self.expect('>')?;
                Ok(Type::Vector(n, Box::new(e)))
            }
            Tok::Punct('{') => Ok(Type::Struct(self.struct_fields()?, false)),
            t => Err(format!("expected type, found {t:?}")),
        }
    }

    fn struct_fields(&mut self) -> Result<Vec<Type>, String> {
        let mut f = vec![];
        while !self.eat('}') {
            f.push(self.ty()?);
            self.eat(',');
        }
        Ok(f)
    }

    /// Skip parameter/return attributes, capturing `byval(T)` and `sret(T)`.
    fn skip_param_attrs(&mut self, byval: &mut Option<Type>, sret: &mut Option<Type>) -> Result<(), String> {
        loop {
            match self.peek() {
                Some(Tok::Ident(s)) if !CONST_KEYWORDS.contains(&s.as_str()) && !is_type_keyword(s) => {
                    let s = s.clone();
                    self.i += 1;
                    if (s == "byval" || s == "sret") && self.is_punct('(') {
                        self.i += 1;
                        let t = self.ty()?;
                        self.expect(')')?;
                        if s == "byval" {
                            *byval = Some(t);
                        } else {
                            *sret = Some(t);
                        }
                    } else if self.is_punct('(') {
                        self.skip_parens();
                    } else if matches!(s.as_str(), "align" | "cc" | "addrspace") && matches!(self.peek(), Some(Tok::Int(_))) {
                        self.i += 1;
                    }
                }
                Some(Tok::Str(_)) => {
                    // "key"="value" string attribute
                    self.i += 1;
                    if self.eat('=') {
                        self.i += 1;
                    }
                }
                _ => return Ok(()),
            }
        }
    }

    // ------------------------------------------------------------------ values

    fn tv(&mut self) -> Result<TV, String> {
        let ty = self.ty()?;
        self.skip_param_attrs(&mut None, &mut None)?;
        let v = self.value(&ty)?;
        Ok(TV { ty, v })
    }

    fn value(&mut self, ty: &Type) -> Result<Value, String> {
        if let Some(Tok::Local(n)) = self.peek() {
            self.i += 1;
            return Ok(Value::Local(self.local(n)));
        }
        Ok(Value::Const(self.constant(ty)?))
    }

    fn constant(&mut self, ty: &Type) -> Result<Const, String> {
        let t = self.next()?;
        Ok(match t {
            Tok::Global(n) => Const::Global(n.clone()),
            Tok::Int(n) => {
                if ty.is_float() {
                    Const::Float(*n as f64)
                } else {
                    Const::Int(*n)
                }
            }
            Tok::Float(x) => Const::Float(*x),
            Tok::HexFloat(h) => {
                if ty.is_float() {
                    let v = hex_float(h)?;
                    // `float` constants are printed as the double with the same value
                    Const::Float(v)
                } else {
                    Const::Int(i128::from_str_radix(h, 16).map_err(|_| format!("bad hex 0x{h}"))?)
                }
            }
            Tok::CStr(b) => Const::Bytes(b.clone()),
            Tok::Punct('[') => {
                let mut v = vec![];
                while !self.eat(']') {
                    v.push(self.tv()?);
                    self.eat(',');
                }
                Const::Array(v)
            }
            Tok::Punct('{') => {
                let mut v = vec![];
                while !self.eat('}') {
                    v.push(self.tv()?);
                    self.eat(',');
                }
                Const::Struct(v)
            }
            Tok::Punct('<') => {
                if self.eat('{') {
                    let mut v = vec![];
                    while !self.eat('}') {
                        v.push(self.tv()?);
                        self.eat(',');
                    }
                    self.expect('>')?;
                    Const::Struct(v)
                } else {
                    let mut v = vec![];
                    while !self.eat('>') {
                        v.push(self.tv()?);
                        self.eat(',');
                    }
                    Const::Vector(v)
                }
            }
            Tok::Ident(k) => match k.as_str() {
                "true" => Const::Int(1),
                "false" => Const::Int(0),
                "null" => Const::Null,
                "none" => Const::None,
                "undef" => Const::Undef,
                "poison" => Const::Poison,
                "zeroinitializer" => Const::Zero,
                "splat" => {
                    self.expect('(')?;
                    let e = self.tv()?;
                    self.expect(')')?;
                    let n = match ty {
                        Type::Vector(n, _) => *n,
                        _ => 1,
                    };
                    Const::Vector(vec![e; n as usize])
                }
                "dso_local_equivalent" | "no_cfi" => match self.next()? {
                    Tok::Global(n) => Const::Global(n.clone()),
                    t => return Err(format!("expected global after {k}, found {t:?}")),
                },
                "blockaddress" => {
                    self.expect('(')?;
                    let f = match self.next()? {
                        Tok::Global(n) => n.clone(),
                        t => return Err(format!("bad blockaddress {t:?}")),
                    };
                    self.expect(',')?;
                    let b = match self.next()? {
                        Tok::Local(n) => n.clone(),
                        t => return Err(format!("bad blockaddress {t:?}")),
                    };
                    self.expect(')')?;
                    Const::BlockAddress(f, b)
                }
                "getelementptr" => {
                    while matches!(self.peek(), Some(Tok::Ident(s)) if matches!(s.as_str(), "inbounds" | "nuw" | "nusw")) {
                        self.i += 1;
                    }
                    if self.eat_ident("inrange") {
                        self.skip_parens();
                    }
                    self.expect('(')?;
                    let src = self.ty()?;
                    self.expect(',')?;
                    let base = self.tv()?;
                    let mut indices = vec![];
                    while self.eat(',') {
                        if self.eat_ident("inrange") {
                            self.skip_parens();
                        }
                        indices.push(self.tv()?);
                    }
                    self.expect(')')?;
                    Const::Expr(Box::new(ConstExpr::Gep { src, base, indices }))
                }
                k if cast_op(k).is_some() => {
                    let op = cast_op(k).unwrap();
                    self.expect('(')?;
                    let val = self.tv()?;
                    self.ident("to")?;
                    let to = self.ty()?;
                    self.expect(')')?;
                    Const::Expr(Box::new(ConstExpr::Cast { op, val, to }))
                }
                k if bin_op(k).is_some() => {
                    let op = bin_op(k).unwrap();
                    while matches!(self.peek(), Some(Tok::Ident(s)) if matches!(s.as_str(), "nuw" | "nsw" | "exact")) {
                        self.i += 1;
                    }
                    self.expect('(')?;
                    let a = self.tv()?;
                    self.expect(',')?;
                    let b = self.tv()?;
                    self.expect(')')?;
                    Const::Expr(Box::new(ConstExpr::Bin { op, a, b }))
                }
                k => return Err(format!("unsupported constant '{k}'")),
            },
            t => return Err(format!("expected value, found {t:?}")),
        })
    }

    // ------------------------------------------------------------------ top level

    fn attr_list(&mut self) -> Result<Vec<(String, Option<String>)>, String> {
        let mut out = vec![];
        while let Some(t) = self.peek() {
            self.i += 1;
            match t {
                Tok::Punct('}') => break,
                Tok::Ident(s) => {
                    let s = s.clone();
                    if self.is_punct('(') {
                        let st = self.i;
                        self.skip_parens();
                        let _ = st;
                    } else if s == "align" || s == "alignstack" {
                        if matches!(self.peek(), Some(Tok::Int(_)) | Some(Tok::Punct('='))) {
                            self.eat('=');
                            self.i += 1;
                        }
                    }
                    out.push((s, None));
                }
                Tok::Str(k) => {
                    let k = String::from_utf8_lossy(k).into_owned();
                    let mut v = None;
                    if self.eat('=') {
                        if let Ok(Tok::Str(s)) = self.next() {
                            v = Some(String::from_utf8_lossy(s).into_owned());
                        }
                    }
                    out.push((k, v));
                }
                _ => {}
            }
        }
        Ok(out)
    }

    /// `[linkage] [visibility] ...` keywords before `global`/`constant`/`alias`/a type.
    fn prefix_keywords(&mut self) -> (Linkage, bool, bool) {
        let mut l = Linkage::External;
        let mut tls = false;
        let mut explicit_external = false;
        loop {
            match self.peek() {
                Some(Tok::Ident(s)) => {
                    if let Some(k) = linkage(s) {
                        if k == Linkage::External {
                            explicit_external = true;
                        }
                        l = k;
                        self.i += 1;
                    } else if s == "thread_local" {
                        tls = true;
                        self.i += 1;
                        self.skip_parens();
                    } else if matches!(
                        s.as_str(),
                        "dso_local" | "dso_preemptable" | "hidden" | "protected" | "default" | "dllimport" | "dllexport"
                            | "unnamed_addr" | "local_unnamed_addr" | "externally_initialized"
                    ) {
                        self.i += 1;
                    } else if s == "addrspace" {
                        self.i += 1;
                        self.skip_parens();
                    } else {
                        break;
                    }
                }
                _ => break,
            }
        }
        (l, tls, explicit_external || l == Linkage::ExternWeak)
    }

    fn global(&mut self, name: &str, m: &mut Module) -> Result<(), String> {
        let (link, tls, declared_external) = self.prefix_keywords();
        if self.eat_ident("alias") {
            let ty = self.ty()?;
            self.expect(',')?;
            let target = self.tv()?;
            m.aliases.push(Alias { name: name.to_string(), linkage: link, ty, target });
            return Ok(());
        }
        if self.eat_ident("ifunc") {
            return Err(format!("ifunc @{name} is not supported"));
        }
        let constant = if self.eat_ident("constant") {
            true
        } else {
            self.ident("global")?;
            false
        };
        let ty = self.ty()?;
        let init = if declared_external || self.peek().is_none() || self.is_punct(',') {
            None
        } else {
            Some(self.constant(&ty)?)
        };
        let mut align = 0;
        let mut section = None;
        while self.eat(',') {
            match self.peek() {
                Some(Tok::Ident(s)) if s == "align" => {
                    self.i += 1;
                    align = self.int()? as u32;
                }
                Some(Tok::Ident(s)) if s == "section" => {
                    self.i += 1;
                    if let Tok::Str(s) = self.next()? {
                        section = Some(String::from_utf8_lossy(s).into_owned());
                    }
                }
                Some(Tok::Ident(s)) if s == "comdat" => {
                    self.i += 1;
                    self.skip_parens();
                }
                _ => {
                    // attribute groups (`#N`) may follow the last comma-separated item
                    while let Some(t) = self.peek() {
                        if let Tok::AttrRef(n) = t {
                            m.global_attr_refs.push((m.globals.len(), *n));
                        }
                        self.i += 1;
                    }
                }
            }
        }
        while let Some(t) = self.peek() {
            if let Tok::AttrRef(n) = t {
                m.global_attr_refs.push((m.globals.len(), *n));
            }
            self.i += 1;
        }
        m.globals.push(Global { name: name.to_string(), linkage: link, constant, ty, init, align, section, thread_local: tls });
        Ok(())
    }

    fn fn_header(&mut self) -> Result<Function, String> {
        // `declare !dbg !N extern_weak ...`: debug metadata may come before the linkage
        while matches!(self.peek(), Some(Tok::Meta(_))) {
            self.i += 1;
        }
        let (link, _, _) = self.prefix_keywords();
        // calling convention, return attributes, `!dbg !N`
        loop {
            match self.peek() {
                Some(Tok::Meta(_)) => self.i += 1,
                Some(Tok::Ident(s)) if !is_type_keyword(s) => {
                    let s = s.clone();
                    self.i += 1;
                    if self.is_punct('(') {
                        self.skip_parens();
                    } else if matches!(s.as_str(), "align" | "cc") && matches!(self.peek(), Some(Tok::Int(_))) {
                        self.i += 1;
                    }
                }
                _ => break,
            }
        }
        let ret = self.base_ty_then_postfix()?;
        let name = match self.next()? {
            Tok::Global(n) => n.clone(),
            t => return Err(format!("expected function name, found {t:?}")),
        };
        self.expect('(')?;
        let mut params = vec![];
        let mut varargs = false;
        let mut local_names = vec![];
        let mut unnamed = 0u32;
        while !self.eat(')') {
            if self.peek() == Some(&Tok::Ellipsis) {
                self.i += 1;
                varargs = true;
                self.eat(',');
                continue;
            }
            let ty = self.ty()?;
            let (mut byval, mut sret) = (None, None);
            self.skip_param_attrs(&mut byval, &mut sret)?;
            let pname = if let Some(Tok::Local(n)) = self.peek() {
                self.i += 1;
                if n.parse::<u32>().is_ok() {
                    unnamed += 1;
                }
                n.clone()
            } else {
                let n = unnamed.to_string();
                unnamed += 1;
                n
            };
            local_names.push(pname);
            params.push(Param { ty, byval, sret, local: (local_names.len() - 1) as u32 });
            self.eat(',');
        }
        let mut attrs = vec![];
        let mut attr_groups = vec![];
        let mut personality = None;
        let mut locals: HashMap<String, u32> = local_names.iter().enumerate().map(|(i, n)| (n.clone(), i as u32)).collect();
        while let Some(t) = self.peek() {
            match t {
                Tok::Punct('{') => break,
                Tok::AttrRef(n) => {
                    attr_groups.push(*n);
                    self.i += 1;
                }
                Tok::Ident(s) if s == "personality" => {
                    self.i += 1;
                    self.locals = Some(std::mem::take(&mut locals));
                    personality = Some(self.tv()?);
                    locals = self.locals.take().unwrap();
                }
                Tok::Ident(s) if s == "section" || s == "gc" || s == "partition" => {
                    self.i += 2;
                }
                Tok::Ident(s) if s == "prefix" || s == "prologue" => {
                    self.i += 1;
                    self.locals = Some(std::mem::take(&mut locals));
                    self.tv()?;
                    locals = self.locals.take().unwrap();
                }
                Tok::Ident(s) => {
                    attrs.push((s.clone(), None));
                    self.i += 1;
                    if self.is_punct('(') {
                        self.skip_parens();
                    } else if matches!(self.peek(), Some(Tok::Int(_))) {
                        self.i += 1;
                    }
                }
                Tok::Str(k) => {
                    let k = String::from_utf8_lossy(k).into_owned();
                    self.i += 1;
                    let mut v = None;
                    if self.eat('=') {
                        if let Ok(Tok::Str(s)) = self.next() {
                            v = Some(String::from_utf8_lossy(s).into_owned());
                        }
                    }
                    attrs.push((k, v));
                }
                Tok::Meta(_) => {
                    // !dbg !N
                    self.i += 1;
                    if matches!(self.peek(), Some(Tok::Meta(_))) {
                        self.i += 1;
                    }
                }
                _ => self.i += 1,
            }
        }
        Ok(Function {
            name,
            linkage: link,
            ret,
            params,
            varargs,
            attrs,
            attr_groups,
            personality,
            blocks: vec![],
            local_names,
        })
    }

    /// A return type: unlike `ty`, a following `(` starts the parameter list, not a function type.
    fn base_ty_then_postfix(&mut self) -> Result<Type, String> {
        let mut t = self.base_ty()?;
        while self.eat('*') {
            t = Type::Ptr;
        }
        Ok(t)
    }

    // ------------------------------------------------------------------ instructions

    fn instr(&mut self) -> Result<Option<Instr>, String> {
        let res = if let (Some(Tok::Local(n)), Some(Tok::Punct('='))) = (self.peek(), self.peek_at(1)) {
            self.i += 2;
            Some(self.local(n))
        } else {
            None
        };
        let mut opname = self.any_ident()?;
        if matches!(opname.as_str(), "tail" | "musttail" | "notail") {
            opname = self.any_ident()?;
        }
        let op = match opname.as_str() {
            k if bin_op(k).is_some() => {
                let op = bin_op(k).unwrap();
                let mut flags = Flags::default();
                loop {
                    match self.peek() {
                        Some(Tok::Ident(s)) => match s.as_str() {
                            "nuw" => flags.nuw = true,
                            "nsw" => flags.nsw = true,
                            "exact" => flags.exact = true,
                            "disjoint" => flags.disjoint = true,
                            "reassoc" | "fast" => flags.reassoc = true,
                            s if is_fmf(s) => {}
                            _ => break,
                        },
                        _ => break,
                    }
                    self.i += 1;
                }
                let ty = self.ty()?;
                let a = self.value(&ty)?;
                self.expect(',')?;
                let b = self.value(&ty)?;
                Op::Bin { op, flags, ty, a, b }
            }
            "fneg" => {
                self.skip_fmf();
                let ty = self.ty()?;
                let a = self.value(&ty)?;
                Op::FNeg { ty, a }
            }
            "icmp" => {
                self.eat_ident("samesign");
                let pred = match self.any_ident()?.as_str() {
                    "eq" => ICmp::Eq,
                    "ne" => ICmp::Ne,
                    "ugt" => ICmp::Ugt,
                    "uge" => ICmp::Uge,
                    "ult" => ICmp::Ult,
                    "ule" => ICmp::Ule,
                    "sgt" => ICmp::Sgt,
                    "sge" => ICmp::Sge,
                    "slt" => ICmp::Slt,
                    "sle" => ICmp::Sle,
                    p => return Err(format!("bad icmp predicate {p}")),
                };
                let ty = self.ty()?;
                let a = self.value(&ty)?;
                self.expect(',')?;
                let b = self.value(&ty)?;
                Op::ICmp { pred, ty, a, b }
            }
            "fcmp" => {
                self.skip_fmf();
                let pred = match self.any_ident()?.as_str() {
                    "false" => FCmp::False,
                    "oeq" => FCmp::Oeq,
                    "ogt" => FCmp::Ogt,
                    "oge" => FCmp::Oge,
                    "olt" => FCmp::Olt,
                    "ole" => FCmp::Ole,
                    "one" => FCmp::One,
                    "ord" => FCmp::Ord,
                    "ueq" => FCmp::Ueq,
                    "ugt" => FCmp::Ugt,
                    "uge" => FCmp::Uge,
                    "ult" => FCmp::Ult,
                    "ule" => FCmp::Ule,
                    "une" => FCmp::Une,
                    "uno" => FCmp::Uno,
                    "true" => FCmp::True,
                    p => return Err(format!("bad fcmp predicate {p}")),
                };
                let ty = self.ty()?;
                let a = self.value(&ty)?;
                self.expect(',')?;
                let b = self.value(&ty)?;
                Op::FCmp { pred, ty, a, b }
            }
            "select" => {
                self.skip_fmf();
                let cond = self.tv()?;
                self.expect(',')?;
                let a = self.tv()?;
                self.expect(',')?;
                let b = self.tv()?;
                Op::Select { cond, a, b }
            }
            "phi" => {
                self.skip_fmf();
                let ty = self.ty()?;
                let mut incoming = vec![];
                while self.eat('[') {
                    let v = self.value(&ty)?;
                    self.expect(',')?;
                    let b = match self.next()? {
                        Tok::Local(n) => self.labels.and_then(|l| l.get(n).copied()).ok_or_else(|| format!("unknown label %{n}"))?,
                        t => return Err(format!("bad phi block {t:?}")),
                    };
                    self.expect(']')?;
                    incoming.push((v, b));
                    if !self.eat(',') {
                        break;
                    }
                }
                Op::Phi { ty, incoming }
            }
            "alloca" => {
                self.eat_ident("inalloca");
                let ty = self.ty()?;
                let mut count = TV { ty: Type::Int(32), v: Value::Const(Const::Int(1)) };
                let count_follows = self.is_punct(',')
                    && !matches!(self.peek_at(1), Some(Tok::Ident(s)) if s == "align" || s == "addrspace")
                    && !matches!(self.peek_at(1), Some(Tok::Meta(_)));
                if count_follows {
                    self.i += 1;
                    count = self.tv()?;
                }
                let align = self.trailing_align();
                Op::Alloca { ty, count, align }
            }
            "load" => {
                self.eat_ident("atomic");
                let volatile = self.eat_ident("volatile");
                let ty = self.ty()?;
                self.expect(',')?;
                let p = self.tv()?;
                let align = self.trailing_align();
                Op::Load { ty, ptr: p.v, align, volatile }
            }
            "store" => {
                self.eat_ident("atomic");
                let volatile = self.eat_ident("volatile");
                let val = self.tv()?;
                self.expect(',')?;
                let p = self.tv()?;
                let align = self.trailing_align();
                Op::Store { val, ptr: p.v, align, volatile }
            }
            "getelementptr" => {
                let mut inbounds = false;
                let mut nuw = false;
                while let Some(Tok::Ident(s)) = self.peek() {
                    match s.as_str() {
                        "inbounds" => inbounds = true,
                        "nuw" => nuw = true,
                        "nusw" => {}
                        _ => break,
                    }
                    self.i += 1;
                }
                let src = self.ty()?;
                self.expect(',')?;
                let base = self.tv()?;
                let mut indices = vec![];
                while self.eat(',') {
                    if matches!(self.peek(), Some(Tok::Meta(_))) {
                        break;
                    }
                    self.eat_ident("inrange");
                    indices.push(self.tv()?);
                }
                self.skip_to_end();
                Op::Gep { src, base, indices, inbounds, nuw }
            }
            k if cast_op(k).is_some() => {
                let op = cast_op(k).unwrap();
                let mut flags = Flags::default();
                loop {
                    match self.peek() {
                        Some(Tok::Ident(s)) if s == "nneg" => flags.disjoint = true,
                        Some(Tok::Ident(s)) if s == "nuw" => flags.nuw = true,
                        Some(Tok::Ident(s)) if s == "nsw" => flags.nsw = true,
                        Some(Tok::Ident(s)) if is_fmf(s) => {}
                        _ => break,
                    }
                    self.i += 1;
                }
                let val = self.tv()?;
                self.ident("to")?;
                let to = self.ty()?;
                Op::Cast { op, flags, val, to }
            }
            "call" | "invoke" => {
                let (ret, fnty, callee, args) = self.call_body()?;
                if let Callee::Global(n) = &callee {
                    if n.starts_with("llvm.dbg.") || n == "llvm.lifetime.start.p0" || n == "llvm.lifetime.end.p0" {
                        self.skip_to_end();
                        if opname == "call" {
                            return Ok(None);
                        }
                    }
                }
                if opname == "invoke" {
                    while !self.is_ident("to") && self.peek().is_some() {
                        self.i += 1;
                    }
                    self.ident("to")?;
                    let normal = self.label()?;
                    self.ident("unwind")?;
                    let unwind = self.label()?;
                    Op::Invoke { ret, fnty, callee, args, normal, unwind }
                } else {
                    self.skip_to_end();
                    Op::Call { ret, fnty, callee, args }
                }
            }
            "landingpad" => {
                let ty = self.ty()?;
                let cleanup = self.eat_ident("cleanup");
                let mut clauses = vec![];
                loop {
                    if self.eat_ident("catch") {
                        clauses.push((true, self.tv()?));
                    } else if self.eat_ident("filter") {
                        clauses.push((false, self.tv()?));
                    } else {
                        break;
                    }
                }
                Op::LandingPad { ty, cleanup, clauses }
            }
            "resume" => Op::Resume { val: self.tv()? },
            "extractvalue" => {
                let agg = self.tv()?;
                let mut idx = vec![];
                while self.eat(',') {
                    match self.peek() {
                        Some(Tok::Int(n)) => {
                            idx.push(*n as u32);
                            self.i += 1;
                        }
                        _ => break,
                    }
                }
                self.skip_to_end();
                Op::ExtractValue { agg, idx }
            }
            "insertvalue" => {
                let agg = self.tv()?;
                self.expect(',')?;
                let val = self.tv()?;
                let mut idx = vec![];
                while self.eat(',') {
                    match self.peek() {
                        Some(Tok::Int(n)) => {
                            idx.push(*n as u32);
                            self.i += 1;
                        }
                        _ => break,
                    }
                }
                self.skip_to_end();
                Op::InsertValue { agg, val, idx }
            }
            "extractelement" => {
                let vec = self.tv()?;
                self.expect(',')?;
                Op::ExtractElement { vec, idx: self.tv()? }
            }
            "insertelement" => {
                let vec = self.tv()?;
                self.expect(',')?;
                let val = self.tv()?;
                self.expect(',')?;
                Op::InsertElement { vec, val, idx: self.tv()? }
            }
            "shufflevector" => {
                let a = self.tv()?;
                self.expect(',')?;
                let b = self.tv()?;
                self.expect(',')?;
                Op::ShuffleVector { a, b, mask: self.tv()? }
            }
            "freeze" => Op::Freeze { val: self.tv()? },
            "va_arg" => {
                let list = self.tv()?;
                self.expect(',')?;
                Op::VaArg { list, ty: self.ty()? }
            }
            "atomicrmw" => {
                self.eat_ident("volatile");
                let op = match self.any_ident()?.as_str() {
                    "xchg" => RmwOp::Xchg,
                    "add" => RmwOp::Add,
                    "sub" => RmwOp::Sub,
                    "and" => RmwOp::And,
                    "nand" => RmwOp::Nand,
                    "or" => RmwOp::Or,
                    "xor" => RmwOp::Xor,
                    "max" => RmwOp::Max,
                    "min" => RmwOp::Min,
                    "umax" => RmwOp::UMax,
                    "umin" => RmwOp::UMin,
                    "fadd" => RmwOp::FAdd,
                    "fsub" => RmwOp::FSub,
                    "fmax" => RmwOp::FMax,
                    "fmin" => RmwOp::FMin,
                    o => return Err(format!("unsupported atomicrmw {o}")),
                };
                let p = self.tv()?;
                self.expect(',')?;
                let val = self.tv()?;
                self.skip_to_end();
                Op::AtomicRmw { op, ptr: p.v, val }
            }
            "cmpxchg" => {
                self.eat_ident("weak");
                self.eat_ident("volatile");
                let p = self.tv()?;
                self.expect(',')?;
                let cmp = self.tv()?;
                self.expect(',')?;
                let new = self.tv()?;
                self.skip_to_end();
                Op::CmpXchg { ptr: p.v, cmp, new }
            }
            "fence" => {
                self.skip_to_end();
                Op::Fence
            }
            "ret" => {
                if self.eat_ident("void") {
                    Op::Ret(None)
                } else {
                    Op::Ret(Some(self.tv()?))
                }
            }
            "br" => {
                if self.is_ident("label") {
                    Op::Br(self.label()?)
                } else {
                    let c = self.tv()?;
                    self.expect(',')?;
                    let t = self.label()?;
                    self.expect(',')?;
                    let f = self.label()?;
                    Op::CondBr { cond: c.v, t, f }
                }
            }
            "switch" => {
                let val = self.tv()?;
                self.expect(',')?;
                let default = self.label()?;
                self.expect('[')?;
                let mut cases = vec![];
                while !self.eat(']') {
                    let c = self.tv()?;
                    let Value::Const(Const::Int(n)) = c.v else { return Err("non-integer switch case".into()) };
                    self.expect(',')?;
                    cases.push((n, self.label()?));
                }
                Op::Switch { val, default, cases }
            }
            "indirectbr" => {
                let addr = self.tv()?;
                self.expect(',')?;
                self.expect('[')?;
                let mut dests = vec![];
                while !self.eat(']') {
                    dests.push(self.label()?);
                    self.eat(',');
                }
                Op::IndirectBr { addr, dests }
            }
            "unreachable" => Op::Unreachable,
            o => return Err(format!("unsupported instruction '{o}'")),
        };
        Ok(Some(Instr { res, op }))
    }

    fn skip_fmf(&mut self) {
        while matches!(self.peek(), Some(Tok::Ident(s)) if is_fmf(s)) {
            self.i += 1;
        }
    }

    fn call_body(&mut self) -> Result<(Type, Option<Type>, Callee, Vec<Arg>), String> {
        // fast-math flags, calling convention, return attributes
        loop {
            match self.peek() {
                Some(Tok::Ident(s)) if !is_type_keyword(s) => {
                    let s = s.clone();
                    self.i += 1;
                    if self.is_punct('(') {
                        self.skip_parens();
                    } else if matches!(s.as_str(), "align" | "cc") && matches!(self.peek(), Some(Tok::Int(_))) {
                        self.i += 1;
                    }
                }
                _ => break,
            }
        }
        let ret = self.base_ty_then_postfix()?;
        // explicit function type: `i32 (ptr, ...)`
        let mut fnty = None;
        if self.is_punct('(') {
            self.i += 1;
            let mut params = vec![];
            let mut va = false;
            while !self.eat(')') {
                if self.peek() == Some(&Tok::Ellipsis) {
                    self.i += 1;
                    va = true;
                } else {
                    params.push(self.ty()?);
                    self.skip_param_attrs(&mut None, &mut None)?;
                }
                self.eat(',');
            }
            fnty = Some(Type::Func(Box::new(ret.clone()), params, va));
        }
        let callee = match self.peek() {
            Some(Tok::Global(n)) => {
                self.i += 1;
                Callee::Global(n.clone())
            }
            Some(Tok::Local(n)) => {
                self.i += 1;
                Callee::Value(Value::Local(self.local(n)))
            }
            Some(Tok::Ident(s)) if s == "asm" => {
                self.i += 1;
                while matches!(self.peek(), Some(Tok::Ident(_))) {
                    self.i += 1;
                }
                let code = match self.next()? {
                    Tok::Str(s) => String::from_utf8_lossy(s).into_owned(),
                    t => return Err(format!("bad inline asm {t:?}")),
                };
                self.expect(',')?;
                self.next()?; // constraints
                Callee::Asm(code)
            }
            _ => Callee::Value(Value::Const(self.constant(&Type::Ptr)?)),
        };
        self.expect('(')?;
        let mut args = vec![];
        while !self.eat(')') {
            let ty = self.ty()?;
            let (mut byval, mut sret) = (None, None);
            self.skip_param_attrs(&mut byval, &mut sret)?;
            let v = if ty == Type::Metadata {
                // metadata operands (only on intrinsics we drop)
                let mut depth = 0;
                while let Some(t) = self.peek() {
                    match t {
                        Tok::Punct('(') | Tok::Punct('{') => depth += 1,
                        Tok::Punct(')') | Tok::Punct('}') if depth > 0 => depth -= 1,
                        Tok::Punct(',') | Tok::Punct(')') if depth == 0 => break,
                        _ => {}
                    }
                    self.i += 1;
                }
                Value::Const(Const::None)
            } else {
                self.value(&ty)?
            };
            args.push(Arg { tv: TV { ty, v }, byval });
            self.eat(',');
        }
        Ok((ret, fnty, callee, args))
    }
}

fn is_fmf(s: &str) -> bool {
    matches!(s, "fast" | "nnan" | "ninf" | "nsz" | "arcp" | "contract" | "afn" | "reassoc")
}

fn bin_op(s: &str) -> Option<BinOp> {
    Some(match s {
        "add" => BinOp::Add,
        "sub" => BinOp::Sub,
        "mul" => BinOp::Mul,
        "udiv" => BinOp::UDiv,
        "sdiv" => BinOp::SDiv,
        "urem" => BinOp::URem,
        "srem" => BinOp::SRem,
        "shl" => BinOp::Shl,
        "lshr" => BinOp::LShr,
        "ashr" => BinOp::AShr,
        "and" => BinOp::And,
        "or" => BinOp::Or,
        "xor" => BinOp::Xor,
        "fadd" => BinOp::FAdd,
        "fsub" => BinOp::FSub,
        "fmul" => BinOp::FMul,
        "fdiv" => BinOp::FDiv,
        "frem" => BinOp::FRem,
        _ => return None,
    })
}

fn cast_op(s: &str) -> Option<CastOp> {
    Some(match s {
        "trunc" => CastOp::Trunc,
        "zext" => CastOp::ZExt,
        "sext" => CastOp::SExt,
        "fptrunc" => CastOp::FPTrunc,
        "fpext" => CastOp::FPExt,
        "fptoui" => CastOp::FPToUI,
        "fptosi" => CastOp::FPToSI,
        "uitofp" => CastOp::UIToFP,
        "sitofp" => CastOp::SIToFP,
        "ptrtoint" => CastOp::PtrToInt,
        "inttoptr" => CastOp::IntToPtr,
        "bitcast" => CastOp::BitCast,
        "addrspacecast" => CastOp::AddrSpaceCast,
        _ => return None,
    })
}
