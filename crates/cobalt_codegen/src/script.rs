//! Linker scripts (the subset of GNU ld's language that programs like the Linux kernel use to
//! gather tables) and section layout.
//!
//! Functions have no addresses in memory here, so only data sections are laid out: globals
//! whose `section` matches an input section pattern of an output section are placed together,
//! in script order and then input order, and the symbols the script assigns get the address
//! of the location counter at that point. Without a script, a section whose name is a C
//! identifier is gathered the same way when the program refers to `__start_<name>` or
//! `__stop_<name>`, as GNU ld does for orphan sections.

#[derive(Clone, Debug)]
pub enum Expr {
    Num(i64),
    Dot,
    Sym(String),
    Neg(Box<Expr>),
    Not(Box<Expr>),
    Bin(char, Box<Expr>, Box<Expr>),
    /// `ALIGN(a)` (from the location counter) or `ALIGN(e, a)`.
    Align(Option<Box<Expr>>, Box<Expr>),
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Sort {
    None,
    Name,
    Alignment,
}

#[derive(Clone, Debug)]
pub enum Item {
    /// `name = expr;` (`.` moves the location counter); `PROVIDE` only defines a symbol
    /// nothing else defines.
    Assign { name: String, expr: Expr, provide: bool },
    /// `*(pattern ...)`, possibly under `KEEP` and `SORT`.
    Input(Vec<(String, Sort)>),
}

#[derive(Clone, Debug)]
pub enum Stmt {
    Item(Item),
    /// An output section and its contents (`/DISCARD/` drops what it matches).
    Output { name: String, items: Vec<Item> },
}

#[derive(Clone, Debug, Default)]
pub struct Script {
    pub stmts: Vec<Stmt>,
}

struct P<'a> {
    s: &'a [u8],
    i: usize,
}

impl P<'_> {
    fn ws(&mut self) {
        loop {
            while self.i < self.s.len() && self.s[self.i].is_ascii_whitespace() {
                self.i += 1;
            }
            if self.s[self.i..].starts_with(b"/*") {
                match find(&self.s[self.i + 2..], b"*/") {
                    Some(k) => self.i += k + 4,
                    None => self.i = self.s.len(),
                }
                continue;
            }
            // preprocessor leftovers (`# 1 "file"`)
            if self.i < self.s.len() && self.s[self.i] == b'#' {
                while self.i < self.s.len() && self.s[self.i] != b'\n' {
                    self.i += 1;
                }
                continue;
            }
            break;
        }
    }
    fn peek(&mut self) -> u8 {
        self.ws();
        self.s.get(self.i).copied().unwrap_or(0)
    }
    fn eat(&mut self, c: u8) -> bool {
        if self.peek() == c {
            self.i += 1;
            true
        } else {
            false
        }
    }
    fn expect(&mut self, c: u8) -> Result<(), String> {
        if self.eat(c) { Ok(()) } else { Err(self.err(&format!("expected `{}`", c as char))) }
    }
    fn err(&self, msg: &str) -> String {
        let line = self.s[..self.i.min(self.s.len())].iter().filter(|&&c| c == b'\n').count() + 1;
        format!("linker script, line {line}: {msg}")
    }
    /// A word in section-pattern position: anything up to whitespace, parentheses or `;`.
    fn pattern_word(&mut self) -> String {
        self.ws();
        let st = self.i;
        while self.i < self.s.len() && !self.s[self.i].is_ascii_whitespace() && !b"();{}".contains(&self.s[self.i]) {
            self.i += 1;
        }
        String::from_utf8_lossy(&self.s[st..self.i]).into_owned()
    }
    /// A symbol or keyword name.
    fn name(&mut self) -> String {
        self.ws();
        let st = self.i;
        while self.i < self.s.len() && (self.s[self.i].is_ascii_alphanumeric() || b"_.$/-".contains(&self.s[self.i])) {
            // `-` only inside names like /DISCARD/ or section names, never as an operator here
            if self.s[self.i] == b'-' && !self.s[st..self.i].starts_with(b"/") {
                break;
            }
            self.i += 1;
        }
        String::from_utf8_lossy(&self.s[st..self.i]).into_owned()
    }
    /// Skip a balanced parenthesized group (for clauses Cobalt ignores, like `AT(...)`).
    fn skip_parens(&mut self) -> Result<(), String> {
        self.expect(b'(')?;
        let mut depth = 1;
        while depth > 0 {
            match self.s.get(self.i) {
                Some(b'(') => depth += 1,
                Some(b')') => depth -= 1,
                Some(_) => {}
                None => return Err(self.err("unbalanced parentheses")),
            }
            self.i += 1;
        }
        Ok(())
    }

    fn expr(&mut self) -> Result<Expr, String> {
        self.binary(0)
    }
    fn binary(&mut self, min: u8) -> Result<Expr, String> {
        let mut a = self.unary()?;
        loop {
            self.ws();
            let rest = &self.s[self.i..];
            let (op, len, prec) = if rest.starts_with(b"<<") {
                ('<', 2, 5)
            } else if rest.starts_with(b">>") {
                ('>', 2, 5)
            } else {
                match rest.first() {
                    Some(b'|') => ('|', 1, 1),
                    Some(b'&') => ('&', 1, 2),
                    Some(b'+') => ('+', 1, 6),
                    Some(b'-') => ('-', 1, 6),
                    Some(b'*') => ('*', 1, 7),
                    Some(b'/') => ('/', 1, 7),
                    Some(b'%') => ('%', 1, 7),
                    _ => break,
                }
            };
            if prec < min {
                break;
            }
            self.i += len;
            let b = self.binary(prec + 1)?;
            a = Expr::Bin(op, Box::new(a), Box::new(b));
        }
        Ok(a)
    }
    fn unary(&mut self) -> Result<Expr, String> {
        match self.peek() {
            b'(' => {
                self.i += 1;
                let e = self.expr()?;
                self.expect(b')')?;
                Ok(e)
            }
            b'-' => {
                self.i += 1;
                Ok(Expr::Neg(Box::new(self.unary()?)))
            }
            b'~' => {
                self.i += 1;
                Ok(Expr::Not(Box::new(self.unary()?)))
            }
            c if c.is_ascii_digit() => {
                let st = self.i;
                while self.i < self.s.len() && self.s[self.i].is_ascii_alphanumeric() {
                    self.i += 1;
                }
                let t = String::from_utf8_lossy(&self.s[st..self.i]).to_lowercase();
                let (t, mul) = match t.strip_suffix('k') {
                    Some(t) => (t.to_string(), 1024),
                    None => match t.strip_suffix('m') {
                        Some(t) => (t.to_string(), 1 << 20),
                        None => (t, 1),
                    },
                };
                let v = if let Some(h) = t.strip_prefix("0x") {
                    i64::from_str_radix(h, 16)
                } else if t.len() > 1 && t.starts_with('0') {
                    i64::from_str_radix(&t[1..], 8)
                } else {
                    t.parse()
                };
                Ok(Expr::Num(v.map_err(|_| self.err(&format!("bad number {t}")))? * mul))
            }
            _ => {
                let n = self.name();
                if n.is_empty() {
                    return Err(self.err("expected an expression"));
                }
                if n == "." {
                    return Ok(Expr::Dot);
                }
                if self.peek() == b'(' {
                    self.i += 1;
                    let mut args = vec![];
                    if !self.eat(b')') {
                        loop {
                            args.push(self.expr()?);
                            if self.eat(b')') {
                                break;
                            }
                            self.expect(b',')?;
                        }
                    }
                    return match (n.as_str(), args.len()) {
                        ("ALIGN", 1) => Ok(Expr::Align(None, Box::new(args.remove(0)))),
                        ("ALIGN", 2) => {
                            let a = args.remove(1);
                            Ok(Expr::Align(Some(Box::new(args.remove(0))), Box::new(a)))
                        }
                        // these do not change the value Cobalt computes
                        ("ABSOLUTE" | "DEFINED" | "LOADADDR" | "ADDR", 1) => {
                            if n == "DEFINED" {
                                Ok(Expr::Num(1))
                            } else {
                                Ok(args.remove(0))
                            }
                        }
                        ("MAX", 2) => Ok(args.remove(0)),
                        _ => Err(self.err(&format!("unsupported function {n}()"))),
                    };
                }
                Ok(Expr::Sym(n))
            }
        }
    }

    /// `name = expr;`, `name += expr;` or `PROVIDE(name = expr);` (the name already read).
    fn assignment(&mut self, name: String) -> Result<Item, String> {
        if name == "PROVIDE" || name == "PROVIDE_HIDDEN" || name == "HIDDEN" {
            self.expect(b'(')?;
            let inner = self.name();
            let Item::Assign { name, expr, .. } = self.assign_tail(inner)? else { unreachable!() };
            self.expect(b')')?;
            self.eat(b';');
            return Ok(Item::Assign { name, expr, provide: true });
        }
        let it = self.assign_tail(name)?;
        self.eat(b';');
        Ok(it)
    }
    fn assign_tail(&mut self, name: String) -> Result<Item, String> {
        self.ws();
        let rest = &self.s[self.i..];
        let op = if rest.starts_with(b"+=") {
            Some('+')
        } else if rest.starts_with(b"-=") {
            Some('-')
        } else {
            None
        };
        if op.is_some() {
            self.i += 2;
        } else {
            self.expect(b'=')?;
        }
        let mut expr = self.expr()?;
        if let Some(op) = op {
            let lhs = if name == "." { Expr::Dot } else { Expr::Sym(name.clone()) };
            expr = Expr::Bin(op, Box::new(lhs), Box::new(expr));
        }
        Ok(Item::Assign { name, expr, provide: false })
    }

    /// The contents of an output section, up to its `}`.
    fn section_items(&mut self) -> Result<Vec<Item>, String> {
        let mut items = vec![];
        loop {
            match self.peek() {
                b'}' => {
                    self.i += 1;
                    return Ok(items);
                }
                0 => return Err(self.err("unterminated output section")),
                b';' => {
                    self.i += 1;
                }
                _ => {
                    let save = self.i;
                    let w = self.pattern_word();
                    match w.as_str() {
                        "KEEP" => {
                            self.expect(b'(')?;
                            let f = self.pattern_word();
                            items.push(self.input_spec(&f)?);
                            self.expect(b')')?;
                        }
                        "CONSTRUCTORS" | "CREATE_OBJECT_SYMBOLS" => {}
                        "PROVIDE" | "PROVIDE_HIDDEN" | "HIDDEN" => items.push(self.assignment(w)?),
                        "FILL" | "BYTE" | "SHORT" | "LONG" | "QUAD" | "SQUAD" | "ASSERT" => {
                            self.skip_parens()?;
                            self.eat(b';');
                        }
                        _ => {
                            // `name = ...` or a file pattern followed by `(`
                            if self.peek() == b'(' {
                                items.push(self.input_spec(&w)?);
                            } else {
                                self.i = save;
                                let n = self.name();
                                if n.is_empty() {
                                    return Err(self.err("unexpected character in output section"));
                                }
                                items.push(self.assignment(n)?);
                            }
                        }
                    }
                }
            }
        }
    }

    /// `file(pattern ...)`: the file pattern is ignored (Cobalt has no file names here).
    fn input_spec(&mut self, _file: &str) -> Result<Item, String> {
        self.expect(b'(')?;
        let mut pats = vec![];
        loop {
            match self.peek() {
                b')' => {
                    self.i += 1;
                    break;
                }
                0 => return Err(self.err("unterminated input section")),
                _ => {
                    let w = self.pattern_word();
                    let sort = match w.as_str() {
                        "SORT" | "SORT_BY_NAME" | "SORT_BY_INIT_PRIORITY" => Some(Sort::Name),
                        "SORT_BY_ALIGNMENT" => Some(Sort::Alignment),
                        "SORT_NONE" => Some(Sort::None),
                        "EXCLUDE_FILE" => {
                            self.skip_parens()?;
                            continue;
                        }
                        _ => None,
                    };
                    match sort {
                        Some(s) => {
                            self.expect(b'(')?;
                            while !self.eat(b')') {
                                let p = self.pattern_word();
                                if p.is_empty() {
                                    return Err(self.err("bad section pattern"));
                                }
                                pats.push((p, s));
                            }
                        }
                        None if w.is_empty() => return Err(self.err("bad section pattern")),
                        None => pats.push((w, Sort::None)),
                    }
                }
            }
        }
        Ok(Item::Input(pats))
    }
}

fn find(h: &[u8], n: &[u8]) -> Option<usize> {
    h.windows(n.len()).position(|w| w == n)
}

pub fn parse(text: &str) -> Result<Script, String> {
    let mut p = P { s: text.as_bytes(), i: 0 };
    let mut stmts = vec![];
    loop {
        let c = p.peek();
        if c == 0 {
            break;
        }
        if c == b';' {
            p.i += 1;
            continue;
        }
        let n = p.name();
        if n.is_empty() {
            return Err(p.err("unexpected character"));
        }
        match n.as_str() {
            "SECTIONS" => {
                p.expect(b'{')?;
                loop {
                    match p.peek() {
                        b'}' => {
                            p.i += 1;
                            break;
                        }
                        b';' => p.i += 1,
                        0 => return Err(p.err("unterminated SECTIONS")),
                        _ => {
                            let save = p.i;
                            let name = p.pattern_word();
                            if matches!(name.as_str(), "PROVIDE" | "PROVIDE_HIDDEN" | "HIDDEN") {
                                stmts.push(Stmt::Item(p.assignment(name)?));
                                continue;
                            }
                            if name == "ASSERT" {
                                p.skip_parens()?;
                                p.eat(b';');
                                continue;
                            }
                            // an assignment, or an output section `name [addr] [(type)] : ...`
                            p.ws();
                            let rest = &p.s[p.i..];
                            let is_assign = rest.starts_with(b"=") && !rest.starts_with(b"==")
                                || rest.starts_with(b"+=")
                                || rest.starts_with(b"-=");
                            if is_assign {
                                p.i = save;
                                let n = p.name();
                                stmts.push(Stmt::Item(p.assignment(n)?));
                                continue;
                            }
                            // skip the address and type up to `:`
                            while p.i < p.s.len() && p.s[p.i] != b':' {
                                if p.s[p.i] == b'(' {
                                    p.skip_parens()?;
                                } else {
                                    p.i += 1;
                                }
                            }
                            p.expect(b':')?;
                            // AT(...), ALIGN(...), SUBALIGN(...), ONLY_IF_RO/RW before `{`
                            loop {
                                match p.peek() {
                                    b'{' => break,
                                    0 => return Err(p.err("expected `{`")),
                                    _ => {
                                        let w = p.name();
                                        if p.peek() == b'(' {
                                            p.skip_parens()?;
                                        } else if w.is_empty() {
                                            return Err(p.err("unexpected character before `{`"));
                                        }
                                    }
                                }
                            }
                            p.expect(b'{')?;
                            let items = p.section_items()?;
                            // `> region`, `AT> region`, `:phdr`, `= fill`
                            loop {
                                let c = p.peek();
                                if c == b'>' || c == b':' || c == b'=' {
                                    p.i += 1;
                                    p.pattern_word();
                                } else if p.s[p.i..].starts_with(b"AT>") {
                                    p.i += 3;
                                    p.pattern_word();
                                } else {
                                    break;
                                }
                            }
                            stmts.push(Stmt::Output { name, items });
                        }
                    }
                }
            }
            "OUTPUT_FORMAT" | "OUTPUT_ARCH" | "ENTRY" | "TARGET" | "SEARCH_DIR" | "INPUT" | "GROUP" | "OUTPUT"
            | "ASSERT" | "EXTERN" | "FORCE_COMMON_ALLOCATION" | "INHIBIT_COMMON_ALLOCATION" | "NOCROSSREFS"
            | "MEMORY" | "PHDRS" | "VERSION" | "INCLUDE" | "STARTUP" => {
                if p.peek() == b'(' {
                    p.skip_parens()?;
                } else if p.peek() == b'{' {
                    // MEMORY/PHDRS/VERSION blocks
                    let mut depth = 0;
                    while p.i < p.s.len() {
                        match p.s[p.i] {
                            b'{' => depth += 1,
                            b'}' => {
                                depth -= 1;
                                if depth == 0 {
                                    p.i += 1;
                                    break;
                                }
                            }
                            _ => {}
                        }
                        p.i += 1;
                    }
                }
                p.eat(b';');
            }
            _ => stmts.push(Stmt::Item(p.assignment(n)?)),
        }
    }
    Ok(Script { stmts })
}

/// Shell-style pattern matching as GNU ld does for section names (`*`, `?`, `[...]`).
pub fn glob(p: &[u8], s: &[u8]) -> bool {
    match p.first() {
        None => s.is_empty(),
        Some(b'*') => (0..=s.len()).any(|k| glob(&p[1..], &s[k..])),
        Some(b'?') => !s.is_empty() && glob(&p[1..], &s[1..]),
        Some(b'[') => {
            let Some(end) = p.iter().skip(1).position(|&c| c == b']').map(|k| k + 1) else {
                return !s.is_empty() && s[0] == b'[' && glob(&p[1..], &s[1..]);
            };
            if s.is_empty() {
                return false;
            }
            let mut set = &p[1..end];
            let neg = matches!(set.first(), Some(b'!' | b'^'));
            if neg {
                set = &set[1..];
            }
            let mut hit = false;
            let mut k = 0;
            while k < set.len() {
                if k + 2 < set.len() && set[k + 1] == b'-' {
                    hit |= set[k] <= s[0] && s[0] <= set[k + 2];
                    k += 3;
                } else {
                    hit |= set[k] == s[0];
                    k += 1;
                }
            }
            hit != neg && glob(&p[end + 1..], &s[1..])
        }
        Some(&c) => !s.is_empty() && s[0] == c && glob(&p[1..], &s[1..]),
    }
}

/// Whether a section name can be named by `__start_`/`__stop_` symbols.
pub fn is_c_identifier(s: &str) -> bool {
    !s.is_empty() && !s.as_bytes()[0].is_ascii_digit() && s.bytes().all(|c| c.is_ascii_alphanumeric() || c == b'_')
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn globbing() {
        assert!(glob(b"___ksymtab+*", b"___ksymtab+printk"));
        assert!(glob(b".text.split.[0-9a-zA-Z_]*", b".text.split.foo"));
        assert!(!glob(b".initcall6.init", b".initcall6s.init"));
        assert!(glob(b".init.data.*", b".init.data.x"));
    }

    #[test]
    fn kernel_like_script() {
        let s = parse(
            "OUTPUT_FORMAT(\"elf32-x\")\njiffies = jiffies_64;\nSECTIONS {\n .text : { _stext = .; *(.text .text.*) _etext = .; }\n \
             __init_begin = .;\n .init.data : AT(ADDR(.init.data) - 0) { KEEP(*(SORT(___kentry+*))) . = ALIGN(16); \
             __setup_start = .; KEEP(*(.init.setup)) __setup_end = .; }\n .data : { init_stack = .; . = init_stack + (4096); \
             *(.data) CONSTRUCTORS }\n .stab 0 : { *(.stab) }\n /DISCARD/ : { *(.exit.text) }\n}\n",
        )
        .unwrap();
        assert_eq!(s.stmts.len(), 7);
        let Stmt::Output { name, items } = &s.stmts[3] else { panic!() };
        assert_eq!(name, ".init.data");
        assert_eq!(items.len(), 5);
    }
}
