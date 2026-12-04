//! Tokenizer for one logical line of LLVM IR.

#[derive(Clone, Debug, PartialEq)]
pub enum Tok {
    /// `%name`
    Local(String),
    /// `@name` (a leading `\01` "no mangling" marker is removed)
    Global(String),
    /// keywords, types, opcodes, bare label names
    Ident(String),
    Int(i128),
    Float(f64),
    /// hexadecimal float literal, without the `0x` prefix (`K`, `L`, `M`, `H`, `R` kept)
    HexFloat(String),
    Str(Vec<u8>),
    /// `c"..."`
    CStr(Vec<u8>),
    /// `!name` or `!0` (`!{` lexes as `Meta("")` then `{`)
    Meta(String),
    /// `#N`
    AttrRef(u32),
    /// `$name` (comdat)
    Comdat(String),
    Punct(char),
    Ellipsis,
}

fn is_ident_char(c: u8) -> bool {
    c.is_ascii_alphanumeric() || matches!(c, b'-' | b'$' | b'.' | b'_')
}

fn unescape(s: &[u8]) -> Vec<u8> {
    let mut out = Vec::with_capacity(s.len());
    let mut i = 0;
    while i < s.len() {
        if s[i] == b'\\' && i + 2 < s.len() + 1 {
            if i + 1 < s.len() && s[i + 1] == b'\\' {
                out.push(b'\\');
                i += 2;
                continue;
            }
            if i + 2 < s.len() {
                let h = std::str::from_utf8(&s[i + 1..i + 3]).ok().and_then(|h| u8::from_str_radix(h, 16).ok());
                if let Some(b) = h {
                    out.push(b);
                    i += 3;
                    continue;
                }
            }
        }
        out.push(s[i]);
        i += 1;
    }
    out
}

fn name_from(bytes: Vec<u8>) -> String {
    let b = if bytes.first() == Some(&1) { &bytes[1..] } else { &bytes[..] };
    String::from_utf8_lossy(b).into_owned()
}

pub fn lex(line: &str) -> Result<Vec<Tok>, String> {
    let s = line.as_bytes();
    let mut out = vec![];
    let mut i = 0;
    // reads a quoted string starting at s[i] == '"'; returns raw bytes and new index
    let quoted = |i: usize| -> Result<(Vec<u8>, usize), String> {
        let mut j = i + 1;
        while j < s.len() && s[j] != b'"' {
            j += 1;
        }
        if j >= s.len() {
            return Err(format!("unterminated string in: {line}"));
        }
        Ok((unescape(&s[i + 1..j]), j + 1))
    };
    while i < s.len() {
        let c = s[i];
        match c {
            b' ' | b'\t' | b'\r' | b'\n' => i += 1,
            b';' => break,
            b'"' => {
                let (b, j) = quoted(i)?;
                out.push(Tok::Str(b));
                i = j;
            }
            b'%' | b'@' | b'$' | b'!' | b'#' => {
                let start = i + 1;
                if start < s.len() && s[start] == b'"' {
                    let (b, j) = quoted(start)?;
                    out.push(match c {
                        b'%' => Tok::Local(name_from(b)),
                        b'@' => Tok::Global(name_from(b)),
                        b'$' => Tok::Comdat(name_from(b)),
                        _ => Tok::Meta(name_from(b)),
                    });
                    i = j;
                    continue;
                }
                let mut j = start;
                while j < s.len() && (is_ident_char(s[j]) || (c == b'!' && s[j] == b'\\')) {
                    j += 1;
                }
                let name = String::from_utf8_lossy(&s[start..j]).into_owned();
                out.push(match c {
                    b'%' => Tok::Local(name),
                    b'@' => Tok::Global(name),
                    b'$' => Tok::Comdat(name),
                    // `#dbg_value(...)` debug records lex as identifiers
                    b'#' => match name.parse() {
                        Ok(n) => Tok::AttrRef(n),
                        Err(_) => Tok::Ident(format!("#{name}")),
                    },
                    _ => Tok::Meta(name),
                });
                i = j;
            }
            b'.' if s[i..].starts_with(b"...") => {
                out.push(Tok::Ellipsis);
                i += 3;
            }
            b'0' if i + 1 < s.len() && s[i + 1] == b'x' => {
                let mut j = i + 2;
                while j < s.len() && s[j].is_ascii_alphanumeric() {
                    j += 1;
                }
                out.push(Tok::HexFloat(String::from_utf8_lossy(&s[i + 2..j]).into_owned()));
                i = j;
            }
            b'-' | b'+' | b'0'..=b'9' if c.is_ascii_digit() || (i + 1 < s.len() && s[i + 1].is_ascii_digit()) => {
                let mut j = i + 1;
                let mut float = false;
                while j < s.len() {
                    let d = s[j];
                    if d.is_ascii_digit() {
                        j += 1;
                    } else if d == b'.' || d == b'e' || d == b'E' {
                        float = true;
                        j += 1;
                        if j < s.len() && (s[j] == b'+' || s[j] == b'-') {
                            j += 1;
                        }
                    } else {
                        break;
                    }
                }
                let text = std::str::from_utf8(&s[i..j]).unwrap();
                // a label definition like `12:` stays an Int followed by ':'
                if float {
                    out.push(Tok::Float(text.parse().map_err(|_| format!("bad float {text}"))?));
                } else {
                    out.push(Tok::Int(text.parse().map_err(|_| format!("integer out of range: {text}"))?));
                }
                i = j;
            }
            b'c' if i + 1 < s.len() && s[i + 1] == b'"' => {
                let (b, j) = quoted(i + 1)?;
                out.push(Tok::CStr(b));
                i = j;
            }
            _ if is_ident_char(c) => {
                let mut j = i;
                while j < s.len() && is_ident_char(s[j]) {
                    j += 1;
                }
                out.push(Tok::Ident(String::from_utf8_lossy(&s[i..j]).into_owned()));
                i = j;
            }
            b'=' | b',' | b'(' | b')' | b'[' | b']' | b'{' | b'}' | b'<' | b'>' | b'*' | b':' | b'|' => {
                out.push(Tok::Punct(c as char));
                i += 1;
            }
            _ => return Err(format!("unexpected character {:?} in: {line}", c as char)),
        }
    }
    Ok(out)
}

/// Split IR text into logical lines: one per entity, except that lines are joined while
/// brackets are open (`switch` cases, multi-line constants).
pub fn logical_lines(text: &str) -> Vec<String> {
    let mut out: Vec<String> = vec![];
    let mut cur = String::new();
    let mut depth: i32 = 0;
    for line in text.lines() {
        // depth counts brackets outside strings and comments
        let mut in_str = false;
        let mut end = line.len();
        for (i, c) in line.char_indices() {
            match c {
                '"' => in_str = !in_str,
                ';' if !in_str => {
                    end = i;
                    break;
                }
                '[' | '(' if !in_str => depth += 1,
                ']' | ')' if !in_str => depth -= 1,
                _ => {}
            }
        }
        // continuation lines: `invoke` destinations and `landingpad` clauses
        let piece = &line[..end];
        let t = piece.trim_start();
        let cont = t.starts_with("to label") || t.starts_with("catch ") || t.starts_with("filter ") || t == "cleanup";
        if cur.is_empty() && cont {
            if let Some(prev) = out.last_mut() {
                prev.push(' ');
                prev.push_str(piece);
                continue;
            }
        }
        if !cur.is_empty() {
            cur.push(' ');
        }
        cur.push_str(piece);
        if depth <= 0 {
            depth = 0;
            if !cur.trim().is_empty() {
                out.push(std::mem::take(&mut cur));
            } else {
                cur.clear();
            }
        }
    }
    if !cur.trim().is_empty() {
        out.push(cur);
    }
    out
}
