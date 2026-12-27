//! Lexer for the Cryo language.

use crate::CryoError;

#[derive(Debug, Clone, PartialEq)]
pub enum Tok {
    Num(f64),
    Str(String),
    FStr(String),
    Ident(String),
    // keywords
    Script,
    Prop,
    Var,
    Let,
    On,
    Fn,
    If,
    Else,
    While,
    For,
    In,
    Return,
    Break,
    Continue,
    True,
    False,
    Nil,
    And,
    Or,
    Not,
    Match,
    Goto,
    // symbols
    LParen,
    RParen,
    LBrace,
    RBrace,
    LBracket,
    RBracket,
    Comma,
    Dot,
    DotDot,
    Colon,
    Semi,
    Question,
    QuestionQuestion,
    Arrow,
    FatArrow,
    Plus,
    Minus,
    Star,
    StarStar,
    Slash,
    Percent,
    Amp,
    Pipe,
    Caret,
    Shl,
    Shr,
    Assign,
    PlusEq,
    MinusEq,
    StarEq,
    SlashEq,
    PercentEq,
    Eq,
    Ne,
    Lt,
    Le,
    Gt,
    Ge,
    Eof,
}

#[derive(Debug, Clone)]
pub struct Token {
    pub tok: Tok,
    pub line: usize,
    /// There is a line break between the previous token and this one.
    pub newline_before: bool,
}

pub const KEYWORDS: &[&str] = &[
    "script", "prop", "var", "let", "on", "fn", "if", "else", "while", "for", "in", "return",
    "break", "continue", "true", "false", "nil", "and", "or", "not", "match", "goto", "state", "use",
];

pub const TYPES: &[&str] = &["num", "bool", "text", "vec3", "entity", "list", "map", "any"];

pub fn keyword(s: &str) -> Option<Tok> {
    Some(match s {
        "script" => Tok::Script,
        "prop" => Tok::Prop,
        "var" => Tok::Var,
        "let" => Tok::Let,
        "on" => Tok::On,
        "fn" => Tok::Fn,
        "if" => Tok::If,
        "else" => Tok::Else,
        "while" => Tok::While,
        "for" => Tok::For,
        "in" => Tok::In,
        "return" => Tok::Return,
        "break" => Tok::Break,
        "continue" => Tok::Continue,
        "true" => Tok::True,
        "false" => Tok::False,
        "nil" => Tok::Nil,
        "and" => Tok::And,
        "or" => Tok::Or,
        "not" => Tok::Not,
        "match" => Tok::Match,
        "goto" => Tok::Goto,
        _ => return None,
    })
}

#[cold]
fn no_quote(line: usize) -> CryoError {
    CryoError::new(line, tr!("text is missing its closing quote", "falta fechar as aspas do texto"))
}

pub fn lex(src: &str) -> Result<Vec<Token>, CryoError> {
    let chars: Vec<char> = src.chars().collect();
    let mut i = 0;
    let mut line = 1;
    let mut newline = false;
    let mut out = Vec::new();

    macro_rules! push {
        ($t:expr) => {{
            out.push(Token { tok: $t, line, newline_before: newline });
            newline = false;
        }};
    }

    while i < chars.len() {
        let c = chars[i];
        let next = chars.get(i + 1).copied().unwrap_or('\0');
        match c {
            '\n' => {
                line += 1;
                newline = true;
                i += 1;
            }
            ' ' | '\t' | '\r' => i += 1,
            // what some Windows programs write at the start of a file
            '\u{feff}' if i == 0 => i += 1,
            '/' if next == '/' => {
                while i < chars.len() && chars[i] != '\n' {
                    i += 1;
                }
            }
            '/' if next == '*' => {
                let start_line = line;
                i += 2;
                let mut closed = false;
                while i < chars.len() {
                    if chars[i] == '\n' {
                        line += 1;
                        newline = true;
                        i += 1;
                    } else if chars[i] == '*' && chars.get(i + 1) == Some(&'/') {
                        i += 2;
                        closed = true;
                        break;
                    } else {
                        i += 1;
                    }
                }
                if !closed {
                    return Err(CryoError::new(start_line, tr!("block comment is missing closing `*/`", "falta fechar o comentário com `*/`")));
                }
            }
            '0'..='9' => {
                if c == '0' && matches!(next, 'x' | 'X') {
                    i += 2;
                    let start = i;
                    let mut hex = String::new();
                    while i < chars.len() && (chars[i].is_ascii_hexdigit() || chars[i] == '_') {
                        if chars[i] != '_' {
                            hex.push(chars[i]);
                        }
                        i += 1;
                    }
                    if hex.is_empty() {
                        return Err(CryoError::new(line, tr!("invalid hex number after `0x`", "número hexadecimal inválido depois de `0x`")));
                    }
                    let _ = start;
                    let n = u64::from_str_radix(&hex, 16)
                        .map_err(|_| CryoError::new(line, tr!("invalid hex number: 0x{hex}", "número hexadecimal inválido: 0x{hex}")))?;
                    push!(Tok::Num(n as f64));
                } else {
                    let mut s = String::new();
                    while i < chars.len() && (chars[i].is_ascii_digit() || chars[i] == '_') {
                        if chars[i] != '_' {
                            s.push(chars[i]);
                        }
                        i += 1;
                    }
                    // decimal part (but not the `..` operator)
                    if i + 1 < chars.len() && chars[i] == '.' && chars[i + 1].is_ascii_digit() {
                        s.push('.');
                        i += 1;
                        while i < chars.len() && (chars[i].is_ascii_digit() || chars[i] == '_') {
                            if chars[i] != '_' {
                                s.push(chars[i]);
                            }
                            i += 1;
                        }
                    }
                    // exponent: 1e5, 2.5e-3
                    if i < chars.len() && matches!(chars[i], 'e' | 'E') {
                        let sign = matches!(chars.get(i + 1), Some('+' | '-')) as usize;
                        if chars.get(i + 1 + sign).is_some_and(|c| c.is_ascii_digit()) {
                            s.push('e');
                            i += 1;
                            if sign == 1 {
                                s.push(chars[i]);
                                i += 1;
                            }
                            while i < chars.len() && chars[i].is_ascii_digit() {
                                s.push(chars[i]);
                                i += 1;
                            }
                        }
                    }
                    let n = s
                        .parse::<f64>()
                        .map_err(|_| CryoError::new(line, tr!("invalid number: {s}", "número inválido: {s}")))?;
                    push!(Tok::Num(n));
                }
            }
            'f' if next == '"' => {
                i += 2;
                let mut s = String::new();
                let mut brace_depth = 0usize;
                let mut in_inner_str = false;
                loop {
                    if i >= chars.len() || chars[i] == '\n' {
                        return Err(no_quote(line));
                    }
                    if brace_depth > 0 {
                        let ch = chars[i];
                        if in_inner_str {
                            if ch == '\\' {
                                s.push(ch);
                                i += 1;
                                if i >= chars.len() {
                                    return Err(no_quote(line));
                                }
                                if chars[i] == '\n' {
                                    line += 1;
                                }
                                s.push(chars[i]);
                                i += 1;
                                continue;
                            }
                            if ch == '"' {
                                in_inner_str = false;
                            }
                            s.push(ch);
                            i += 1;
                        } else {
                            match ch {
                                '"' => in_inner_str = true,
                                '{' => brace_depth += 1,
                                '}' => brace_depth -= 1,
                                _ => {}
                            }
                            s.push(ch);
                            i += 1;
                        }
                        continue;
                    }
                    match chars[i] {
                        '"' => {
                            i += 1;
                            break;
                        }
                        '{' => {
                            brace_depth += 1;
                            s.push('{');
                            i += 1;
                        }
                        '\\' => {
                            i += 1;
                            match chars.get(i) {
                                Some('n') => s.push('\n'),
                                Some('t') => s.push('\t'),
                                Some('r') => s.push('\r'),
                                Some('0') => s.push('\0'),
                                Some('\n') => {
                                    line += 1;
                                    s.push('\n');
                                }
                                Some('{') => {
                                    s.push('\\');
                                    s.push('{');
                                }
                                Some('}') => {
                                    s.push('\\');
                                    s.push('}');
                                }
                                // kept in two, so that `f"\\{x}"` is a backslash and the value of x
                                Some('\\') => s.push_str("\\\\"),
                                Some(&c) => s.push(c),
                                None => {
                                    return Err(no_quote(line));
                                }
                            }
                            i += 1;
                        }
                        c => {
                            s.push(c);
                            i += 1;
                        }
                    }
                }
                push!(Tok::FStr(s));
            }
            '"' => {
                i += 1;
                let mut s = String::new();
                loop {
                    if i >= chars.len() || chars[i] == '\n' {
                        return Err(no_quote(line));
                    }
                    match chars[i] {
                        '"' => {
                            i += 1;
                            break;
                        }
                        '\\' => {
                            i += 1;
                            match chars.get(i) {
                                Some('n') => s.push('\n'),
                                Some('t') => s.push('\t'),
                                Some('r') => s.push('\r'),
                                Some('0') => s.push('\0'),
                                Some('\n') => {
                                    line += 1;
                                    s.push('\n');
                                }
                                Some(&c) => s.push(c),
                                None => {
                                    return Err(no_quote(line));
                                }
                            }
                            i += 1;
                        }
                        c => {
                            s.push(c);
                            i += 1;
                        }
                    }
                }
                push!(Tok::Str(s));
            }
            c if c.is_alphabetic() || c == '_' => {
                let start = i;
                while i < chars.len() && (chars[i].is_alphanumeric() || chars[i] == '_') {
                    i += 1;
                }
                let s: String = chars[start..i].iter().collect();
                push!(keyword(&s).unwrap_or(Tok::Ident(s)));
            }
            _ => {
                let (tok, len) = match (c, next) {
                    ('.', '.') => (Tok::DotDot, 2),
                    // what other languages write
                    ('&', '&') => return Err(CryoError::new(line, tr!("use `and` instead of `&&`", "use `and` em vez de `&&`"))),
                    ('|', '|') => return Err(CryoError::new(line, tr!("use `or` instead of `||`", "use `or` em vez de `||`"))),
                    ('+', '+') if out.last().is_some_and(|t: &Token| matches!(t.tok, Tok::Ident(_) | Tok::RBracket)) => {
                        return Err(CryoError::new(line, tr!("there is no `++`; use `+= 1`", "não existe `++`; use `+= 1`")))
                    }
                    ('-', '>') => (Tok::Arrow, 2),
                    ('+', '=') => (Tok::PlusEq, 2),
                    ('-', '=') => (Tok::MinusEq, 2),
                    ('*', '=') => (Tok::StarEq, 2),
                    ('*', '*') => (Tok::StarStar, 2),
                    ('/', '=') => (Tok::SlashEq, 2),
                    ('%', '=') => (Tok::PercentEq, 2),
                    ('?', '?') => (Tok::QuestionQuestion, 2),
                    ('<', '<') => (Tok::Shl, 2),
                    ('>', '>') => (Tok::Shr, 2),
                    ('=', '=') => (Tok::Eq, 2),
                    ('=', '>') => (Tok::FatArrow, 2),
                    ('!', '=') => (Tok::Ne, 2),
                    ('!', _) => return Err(CryoError::new(line, tr!("use `not` instead of `!`", "use `not` em vez de `!`"))),
                    ('<', '=') => (Tok::Le, 2),
                    ('>', '=') => (Tok::Ge, 2),
                    ('(', _) => (Tok::LParen, 1),
                    (')', _) => (Tok::RParen, 1),
                    ('{', _) => (Tok::LBrace, 1),
                    ('}', _) => (Tok::RBrace, 1),
                    ('[', _) => (Tok::LBracket, 1),
                    (']', _) => (Tok::RBracket, 1),
                    (',', _) => (Tok::Comma, 1),
                    ('.', _) => (Tok::Dot, 1),
                    (':', _) => (Tok::Colon, 1),
                    (';', _) => (Tok::Semi, 1),
                    ('?', _) => (Tok::Question, 1),
                    ('+', _) => (Tok::Plus, 1),
                    ('-', _) => (Tok::Minus, 1),
                    ('*', _) => (Tok::Star, 1),
                    ('/', _) => (Tok::Slash, 1),
                    ('%', _) => (Tok::Percent, 1),
                    ('&', _) => (Tok::Amp, 1),
                    ('|', _) => (Tok::Pipe, 1),
                    ('^', _) => (Tok::Caret, 1),
                    ('=', _) => (Tok::Assign, 1),
                    ('<', _) => (Tok::Lt, 1),
                    ('>', _) => (Tok::Gt, 1),
                    _ => {
                        return Err(CryoError::new(line, tr!("unexpected character: '{c}'", "caractere inesperado: '{c}'")))
                    }
                };
                push!(tok);
                i += len;
            }
        }
    }
    out.push(Token { tok: Tok::Eof, line, newline_before: true });
    Ok(out)
}
