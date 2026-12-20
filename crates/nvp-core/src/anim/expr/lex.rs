//! Tokens of the expression language.

use super::{ExprError, MAX_TOKENS};

#[derive(Clone, Debug, PartialEq)]
pub enum Tok {
    Num(f64),
    Str(String),
    Ident(String),
    Sym(&'static str),
    End,
}

#[derive(Clone, Debug)]
pub struct Token {
    pub tok: Tok,
    pub line: u32,
    pub col: u32,
    /// Whether a line break comes between this token and the one before it.
    pub nl_before: bool,
}

/// Symbols, longest first (so `**` wins over `*`).
const SYMS: [&str; 27] = [
    "**", "==", "!=", "<=", ">=", "&&", "||", "(", ")", "[", "]", "{", "}", ",", ";", ".", "?",
    ":", "+", "-", "*", "/", "%", "<", ">", "!", "=",
];

/// Longest string literal (names of layers and properties).
const MAX_STR: usize = 256;

pub fn lex(src: &str) -> Result<Vec<Token>, ExprError> {
    let b = src.as_bytes();
    let mut out = Vec::new();
    let (mut i, mut line, mut col) = (0usize, 1u32, 1u32);
    let mut nl = false;
    let err = |line, col, msg: String| ExprError { line, col, msg };
    while i < b.len() {
        let c = b[i];
        if c == b'\n' {
            i += 1;
            line += 1;
            col = 1;
            nl = true;
            continue;
        }
        if c.is_ascii_whitespace() {
            i += 1;
            col += 1;
            continue;
        }
        // Comments.
        if c == b'/' && b.get(i + 1) == Some(&b'/') {
            while i < b.len() && b[i] != b'\n' {
                i += 1;
            }
            continue;
        }
        if c == b'/' && b.get(i + 1) == Some(&b'*') {
            let (sl, sc) = (line, col);
            i += 2;
            col += 2;
            loop {
                if i + 1 >= b.len() {
                    return Err(err(sl, sc, "a comment is not closed with */".into()));
                }
                if b[i] == b'*' && b[i + 1] == b'/' {
                    i += 2;
                    col += 2;
                    break;
                }
                if b[i] == b'\n' {
                    line += 1;
                    col = 1;
                    nl = true;
                } else {
                    col += 1;
                }
                i += 1;
            }
            continue;
        }
        if out.len() >= MAX_TOKENS {
            return Err(err(line, col, "the expression is too long".into()));
        }
        let (tl, tc) = (line, col);
        let start = i;
        let tok = if c.is_ascii_digit()
            || (c == b'.' && b.get(i + 1).is_some_and(u8::is_ascii_digit))
        {
            while i < b.len() && (b[i].is_ascii_digit() || b[i] == b'.') {
                i += 1;
            }
            if i < b.len() && (b[i] == b'e' || b[i] == b'E') {
                let mut j = i + 1;
                if j < b.len() && (b[j] == b'+' || b[j] == b'-') {
                    j += 1;
                }
                if j < b.len() && b[j].is_ascii_digit() {
                    i = j;
                    while i < b.len() && b[i].is_ascii_digit() {
                        i += 1;
                    }
                }
            }
            let text = &src[start..i];
            match text.parse::<f64>() {
                Ok(v) if v.is_finite() => Tok::Num(v),
                _ => return Err(err(tl, tc, format!("'{text}' is not a number"))),
            }
        } else if c.is_ascii_alphabetic() || c == b'_' || c == b'$' {
            while i < b.len() && (b[i].is_ascii_alphanumeric() || b[i] == b'_' || b[i] == b'$') {
                i += 1;
            }
            Tok::Ident(src[start..i].to_string())
        } else if c == b'"' || c == b'\'' {
            i += 1;
            let mut s = String::new();
            loop {
                let Some(&d) = b.get(i) else {
                    return Err(err(tl, tc, "a text in quotes is not closed".into()));
                };
                if d == c {
                    i += 1;
                    break;
                }
                if d == b'\n' {
                    return Err(err(tl, tc, "a text in quotes is not closed".into()));
                }
                if d == b'\\' && i + 1 < b.len() && b[i + 1].is_ascii() && b[i + 1] != b'\n' {
                    s.push(b[i + 1] as char);
                    i += 2;
                    continue;
                }
                // Whole characters (names may hold any letters).
                let ch = src[i..].chars().next().unwrap_or('?');
                s.push(ch);
                i += ch.len_utf8();
                if s.len() > MAX_STR {
                    return Err(err(tl, tc, "a text in quotes is too long".into()));
                }
            }
            Tok::Str(s)
        } else if let Some(sym) = SYMS.iter().find(|s| b[i..].starts_with(s.as_bytes())) {
            i += sym.len();
            Tok::Sym(sym)
        } else {
            let ch = src[i..].chars().next().unwrap_or('?');
            return Err(err(tl, tc, format!("'{ch}' cannot be used here")));
        };
        col += src[start..i].chars().count() as u32;
        out.push(Token {
            tok,
            line: tl,
            col: tc,
            nl_before: nl,
        });
        nl = false;
    }
    out.push(Token {
        tok: Tok::End,
        line,
        col,
        nl_before: nl,
    });
    Ok(out)
}
