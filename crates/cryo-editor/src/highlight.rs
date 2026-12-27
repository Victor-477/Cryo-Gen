//! The pieces of a script, however unfinished it is, and their colours in the script editor.

use cryo_lang::lexer::{KEYWORDS, TYPES};
use eframe::egui::{text::LayoutJob, Color32, FontId, TextFormat};

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Kind {
    Word,
    Number,
    /// `"..."`, to the end of the line when it is not closed.
    Text,
    /// A part of `f"..."` outside of its `{ }`.
    Format,
    Comment,
    Sign,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Token {
    pub kind: Kind,
    pub start: usize,
    pub end: usize,
}

const SIGNS: [&str; 16] = ["**", "..", "->", "=>", "==", "!=", "<=", ">=", "+=", "-=", "*=", "/=", "%=", "??", "<<", ">>"];

/// Splits a script into its pieces; the spaces between them are left out.
pub fn tokens(src: &str) -> Vec<Token> {
    let b = src.as_bytes();
    let mut out = Vec::with_capacity(src.len() / 4);
    // inside the `{ }` of a f"...": how many other `{` are open there
    let mut inside: Vec<usize> = vec![];
    let mut i = 0;
    while let Some(c) = src[i..].chars().next() {
        let start = i;
        let rest = &src[i..];
        let kind = match c {
            c if c.is_whitespace() => {
                if c == '\n' {
                    inside.clear(); // (it was not closed)
                }
                i += c.len_utf8();
                continue;
            }
            '/' if rest.starts_with("//") => {
                i += rest.find('\n').unwrap_or(rest.len());
                Kind::Comment
            }
            '/' if rest.starts_with("/*") => {
                i += rest.find("*/").map_or(rest.len(), |n| n + 2);
                Kind::Comment
            }
            '"' => {
                i = text_end(b, i + 1, None);
                Kind::Text
            }
            'f' if rest.starts_with("f\"") => {
                i = text_end(b, i + 2, Some(&mut inside));
                Kind::Format
            }
            '}' if inside.last() == Some(&0) => {
                inside.pop();
                i = text_end(b, i + 1, Some(&mut inside));
                Kind::Format
            }
            '0'..='9' => {
                i = number_end(b, i);
                Kind::Number
            }
            c if c.is_alphabetic() || c == '_' => {
                i += rest.find(|c: char| !c.is_alphanumeric() && c != '_').unwrap_or(rest.len());
                Kind::Word
            }
            _ => {
                if let Some(open) = inside.last_mut() {
                    match c {
                        '{' => *open += 1,
                        '}' => *open -= 1,
                        _ => {}
                    }
                }
                i += SIGNS.iter().find(|s| rest.starts_with(**s)).map_or(c.len_utf8(), |s| s.len());
                Kind::Sign
            }
        };
        out.push(Token { kind, start, end: i });
    }
    out
}

/// Where a text ends, from inside of it. One with values (`f"..."`) also ends at a `{`.
fn text_end(b: &[u8], mut i: usize, values: Option<&mut Vec<usize>>) -> usize {
    while i < b.len() {
        match b[i] {
            b'\\' => i += 1,
            b'"' => return i + 1,
            b'\n' => return i,
            b'{' if values.is_some() => {
                values.into_iter().for_each(|v| v.push(0));
                return i + 1;
            }
            _ => {}
        }
        i += 1;
    }
    // (a `\` before a letter of several bytes, or at the very end)
    i.min(b.len())
}

fn number_end(b: &[u8], mut i: usize) -> usize {
    let run = |mut i: usize, ok: fn(&u8) -> bool| {
        while b.get(i).is_some_and(|c| ok(c) || *c == b'_') {
            i += 1;
        }
        i
    };
    let digit = |i: usize| b.get(i).is_some_and(u8::is_ascii_digit);
    if b[i] == b'0' && matches!(b.get(i + 1), Some(b'x' | b'X')) {
        return run(i + 2, u8::is_ascii_hexdigit);
    }
    i = run(i, u8::is_ascii_digit);
    if b.get(i) == Some(&b'.') && digit(i + 1) {
        i = run(i + 1, u8::is_ascii_digit);
    }
    if matches!(b.get(i), Some(b'e' | b'E')) {
        let sign = usize::from(matches!(b.get(i + 1), Some(b'+' | b'-')));
        if digit(i + 1 + sign) {
            i = run(i + 1 + sign, u8::is_ascii_digit);
        }
    }
    i
}

/// Names that every script sees: `self`, `input`, `PI`...
fn is_engine(word: &str) -> bool {
    matches!(word, "self" | "PI" | "TAU" | "E") || crate::api::is_object(word)
}

pub fn highlight(src: &str, font: FontId) -> LayoutJob {
    let plain = Color32::from_rgb(212, 212, 212);
    let builtin = Color32::from_rgb(220, 220, 170);
    let mut job = LayoutJob::default();
    let mut push = |from: usize, to: usize, color: Color32| {
        if to > from {
            job.append(&src[from..to], 0.0, TextFormat::simple(font.clone(), color));
        }
    };
    let mut done = 0;
    let mut after_dot = false;
    for t in tokens(src) {
        let word = &src[t.start..t.end];
        let color = match t.kind {
            Kind::Comment => Color32::from_rgb(106, 153, 85),
            Kind::Text | Kind::Format => Color32::from_rgb(206, 145, 120),
            Kind::Number => Color32::from_rgb(181, 206, 168),
            Kind::Sign => plain,
            // `doors.in` is a member, whatever its name
            Kind::Word if after_dot && src[t.end..].starts_with('(') => builtin,
            Kind::Word if after_dot => plain,
            Kind::Word if KEYWORDS.contains(&word) => Color32::from_rgb(86, 156, 214),
            Kind::Word if TYPES.contains(&word) => Color32::from_rgb(78, 201, 176),
            Kind::Word if is_engine(word) => Color32::from_rgb(156, 220, 254),
            Kind::Word if src[t.end..].starts_with('(') => builtin,
            Kind::Word => plain,
        };
        push(done, t.start, plain);
        push(t.start, t.end, color);
        done = t.end;
        after_dot = word == ".";
    }
    push(done, src.len(), plain);
    job
}

#[cfg(test)]
mod tests {
    use super::*;

    fn words(src: &str) -> Vec<(&str, Kind)> {
        tokens(src).iter().map(|t| (&src[t.start..t.end], t.kind)).collect()
    }

    #[test]
    fn a_script_is_split_into_its_pieces() {
        use Kind::*;
        assert_eq!(
            words("let a_1 = 0xFF ?? 1.5e-3 .. b // é\n/* x\n */ \"ol\\\"á\""),
            [("let", Word), ("a_1", Word), ("=", Sign), ("0xFF", Number), ("??", Sign), ("1.5e-3", Number), ("..", Sign), ("b", Word), ("// é", Comment), ("/* x\n */", Comment), ("\"ol\\\"á\"", Text)]
        );
        assert_eq!(words("0..10"), [("0", Number), ("..", Sign), ("10", Number)]);
        assert_eq!(
            words("f\"a \\{ {m.get(\"k\") + {x: 1}.x} b{c}\" d"),
            [
                ("f\"a \\{ {", Format), ("m", Word), (".", Sign), ("get", Word), ("(", Sign), ("\"k\"", Text), (")", Sign), ("+", Sign),
                ("{", Sign), ("x", Word), (":", Sign), ("1", Number), ("}", Sign), (".", Sign), ("x", Word), ("} b{", Format), ("c", Word), ("}\"", Format), ("d", Word)
            ]
        );
        // what is not finished ends with its line
        assert_eq!(words("\"abc\nx"), [("\"abc", Text), ("x", Word)]);
        assert_eq!(words("f\"a {b\n}"), [("f\"a {", Format), ("b", Word), ("}", Sign)]);
        assert_eq!(words("/* é"), [("/* é", Comment)]);
        assert_eq!(words("\"\\"), [("\"\\", Text)]);
        assert_eq!(words("\"a\\é"), [("\"a\\é", Text)]);
    }

    #[test]
    fn colours_never_change_the_text() {
        let font = FontId::monospace(12.0);
        let long = include_str!("../template/ashen_scripts/Hero.cryo");
        for src in ["", "é", "a\\\"b", "\"\\", "f\"{", "f\"{\"", "//", "/*", "/", "1.", "1..", "0x", "🎮 script { on", "f\"a{b}c\n\"é\\", long] {
            assert_eq!(highlight(src, font.clone()).text, src);
        }
        // cut anywhere, as while it is being written
        for (i, _) in long.char_indices().step_by(7) {
            assert_eq!(highlight(&long[..i], font.clone()).text, &long[..i]);
        }
    }
}
