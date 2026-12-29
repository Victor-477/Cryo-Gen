//! The text of a script while it is typed: what each change did to its lines (breakpoints go
//! with them), and what the keys of a code editor do: indent, close brackets, comment.

use crate::highlight::{tokens, Kind};
use std::ops::Range;

const INDENT: &str = "    ";

/// The line of a byte, from 1.
pub fn line_of(text: &str, at: usize) -> usize {
    text.as_bytes()[..at.min(text.len())].iter().filter(|b| **b == b'\n').count() + 1
}

/// The bytes of a line (from 1), without its line break.
pub fn line_range(text: &str, line: usize) -> Option<Range<usize>> {
    let mut start = 0;
    for (n, l) in text.split('\n').enumerate() {
        if n + 1 == line {
            return Some(start..start + l.len());
        }
        start += l.len() + 1;
    }
    None
}

/// The first letter of a line: it is what tells where the line went.
fn first_letter(text: &str, line: usize) -> Option<usize> {
    let r = line_range(text, line)?;
    let l = &text[r.clone()];
    Some(if l.trim().is_empty() { r.start } else { r.start + l.len() - l.trim_start().len() })
}

/// A change: from a byte, some bytes went out and others came in.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Edit {
    pub at: usize,
    pub was: usize,
    pub now: usize,
}

impl Edit {
    /// What changed between two versions of a text. The cursor tells which of two equal letters
    /// is the new one: what was typed is right before it.
    pub fn between(old: &str, new: &str, cursor: Option<usize>) -> Option<Edit> {
        if old == new {
            return None;
        }
        let (a, b) = (old.as_bytes(), new.as_bytes());
        let least = a.len().min(b.len());
        let split = |most_after: usize| {
            let after = a.iter().rev().zip(b.iter().rev()).take(most_after.min(least)).take_while(|(x, y)| x == y).count();
            let before = a.iter().zip(b).take(least - after).take_while(|(x, y)| x == y).count();
            Edit { at: before, was: a.len() - after - before, now: b.len() - after - before }
        };
        let small = split(least);
        let by_cursor = cursor.map(|c| split(b.len() - c.min(b.len())));
        by_cursor.filter(|e| e.was + e.now <= small.was + small.now).or(Some(small))
    }

    /// Where a byte of the old text went (`None`: it was taken out).
    fn moved(&self, at: usize) -> Option<usize> {
        if at < self.at {
            Some(at)
        } else if at >= self.at + self.was {
            Some(at - self.was + self.now)
        } else {
            None
        }
    }

    /// The same change, undone.
    fn back(&self) -> Edit {
        Edit { at: self.at, was: self.now, now: self.was }
    }

    /// Where a line of the old text is in the new one (`None`: it was taken out).
    pub fn line_after(&self, old: &str, new: &str, line: usize) -> Option<usize> {
        if let Some(at) = self.moved(first_letter(old, line)?) {
            return Some(line_of(new, at));
        }
        let whole = line_range(old, line)?;
        if whole.end > self.at + self.was {
            // its beginning went out: what is left of it is after the change
            return Some(line_of(new, self.at + self.now));
        }
        // another text took the place of it: the line in the same order
        let n = line_of(new, self.at) + line - line_of(old, self.at);
        let whole = line_range(new, n)?;
        let came = whole.start.max(self.at)..whole.end.min(self.at + self.now);
        // (bytes: a change may begin in the middle of a letter)
        new.as_bytes().get(came)?.iter().any(|b| !b.is_ascii_whitespace()).then_some(n)
    }
}

/// Where a line is after many changes: `texts` are both ends of them.
pub fn line_after_all(edits: &[Edit], old: &str, new: &str, line: usize) -> Option<usize> {
    let at = edits.iter().try_fold(first_letter(old, line)?, |at, e| e.moved(at))?;
    Some(line_of(new, at))
}

/// The other way: where a line of the new text was in the old one.
pub fn line_before_all(edits: &[Edit], old: &str, new: &str, line: usize) -> Option<usize> {
    let at = edits.iter().rev().try_fold(first_letter(new, line)?, |at, e| e.back().moved(at))?;
    Some(line_of(old, at))
}

/// What a key does: the bytes of `range` give place to `with`, and `select` stays selected (an
/// empty range is the cursor).
#[derive(Clone, Debug, PartialEq)]
pub struct Change {
    pub range: Range<usize>,
    pub with: String,
    pub select: Range<usize>,
}

impl Change {
    /// Puts a text in the place of another, with the cursor some bytes before its end.
    pub fn put(range: Range<usize>, with: impl Into<String>, back: usize) -> Change {
        let with = with.into();
        let cursor = range.start + with.len() - back;
        Change { range, with, select: cursor..cursor }
    }
}

fn indent_of(line: &str) -> &str {
    &line[..line.len() - line.trim_start_matches([' ', '\t']).len()]
}

/// The start of the line of a byte, and its end.
fn line_around(text: &str, at: usize) -> Range<usize> {
    let start = text[..at].rfind('\n').map_or(0, |n| n + 1);
    start..text[at..].find('\n').map_or(text.len(), |n| at + n)
}

/// How many `{` of a script were not closed.
fn unclosed(text: &str) -> i32 {
    let signs = tokens(text).into_iter().filter(|t| t.kind == Kind::Sign);
    signs.map(|t| match &text[t.start..t.end] {
        "{" => 1,
        "}" => -1,
        _ => 0,
    }).sum()
}

/// Enter: the new line begins where the one above does, or further in after a `{`.
pub fn enter(text: &str, sel: Range<usize>) -> Change {
    let line = line_around(text, sel.start).start..line_around(text, sel.end).end;
    let before = &text[line.start..sel.start];
    let after = &text[sel.end..line.end];
    let indent = indent_of(before);
    let opens = before.trim_end().chars().last().filter(|c| matches!(c, '{' | '(' | '['));
    let Some(open) = opens else {
        // (the spaces that were after the cursor do not go down with it)
        let spaces = after.len() - after.trim_start_matches(' ').len();
        return Change::put(sel.start..sel.end + spaces, format!("\n{indent}"), 0);
    };
    let close = match open {
        '{' => "}",
        '(' => ")",
        _ => "]",
    };
    let spaces = after.len() - after.trim_start().len();
    if after.trim_start().starts_with(close) {
        let end = format!("\n{indent}");
        return Change::put(sel.start..sel.end + spaces, format!("\n{indent}{INDENT}{end}"), end.len());
    }
    if open == '{' && after.trim().is_empty() && unclosed(text) > 0 {
        let end = format!("\n{indent}}}");
        return Change::put(sel.start..line.end, format!("\n{indent}{INDENT}{end}"), end.len());
    }
    Change::put(sel.start..sel.end + spaces, format!("\n{indent}{INDENT}"), 0)
}

/// Changes each line touched by a selection.
fn each_line(text: &str, sel: Range<usize>, change: impl Fn(&str) -> String) -> Change {
    // (a selection that ends at the start of a line does not touch it)
    let end = if sel.end > sel.start && text[..sel.end].ends_with('\n') { sel.end - 1 } else { sel.end };
    let range = line_around(text, sel.start).start..line_around(text, end).end;
    let lines: Vec<&str> = text[range.clone()].split('\n').collect();
    let new: Vec<String> = lines.iter().map(|l| change(l)).collect();
    let grown = |k: usize| new[k].len() as isize - lines[k].len() as isize;
    let with = new.join("\n");
    let select = if sel.is_empty() {
        let at = sel.start.saturating_add_signed(grown(0)).max(range.start);
        at..at
    } else {
        range.start..range.start + with.len()
    };
    Change { range, with, select }
}

/// Tab: to the next column of four, or all the selected lines further in (or out).
pub fn tab(text: &str, sel: Range<usize>, back: bool) -> Change {
    if back {
        return each_line(text, sel, |l| {
            let spaces = l.len() - l.trim_start_matches(' ').len();
            l.strip_prefix('\t').unwrap_or(&l[spaces.min(4)..]).to_string()
        });
    }
    if text[sel.clone()].contains('\n') {
        return each_line(text, sel, |l| if l.trim().is_empty() { l.to_string() } else { format!("{INDENT}{l}") });
    }
    let column = text[line_around(text, sel.start).start..sel.start].chars().count();
    Change::put(sel, &INDENT[column % 4..], 0)
}

/// Ctrl+/: the selected lines become comments, or stop being.
pub fn comment(text: &str, sel: Range<usize>) -> Change {
    let end = if sel.end > sel.start && text[..sel.end].ends_with('\n') { sel.end - 1 } else { sel.end };
    let lines = || text[line_around(text, sel.start).start..line_around(text, end).end].split('\n').filter(|l| !l.trim().is_empty());
    let all = lines().count() > 0 && lines().all(|l| l.trim_start().starts_with("//"));
    let least = lines().map(|l| indent_of(l).len()).min().unwrap_or(0);
    each_line(text, sel, |l| {
        if l.trim().is_empty() {
            return l.to_string();
        }
        if all {
            let indent = indent_of(l);
            let rest = &l[indent.len() + 2..];
            return format!("{indent}{}", rest.strip_prefix(' ').unwrap_or(rest));
        }
        format!("{}// {}", &l[..least], &l[least..])
    })
}

/// Is the place inside of a text or a comment?
fn inside_of(text: &str, at: usize) -> Option<Kind> {
    let t = tokens(text).into_iter().find(|t| t.start < at && at <= t.end)?;
    let open = match t.kind {
        Kind::Text => at < t.end || t.end - t.start < 2 || !text[..t.end].ends_with('"'),
        Kind::Format => at < t.end || !text[..t.end].ends_with(['"', '{']),
        Kind::Comment => at < t.end || !text[..t.end].ends_with("*/"),
        _ => false,
    };
    open.then_some(t.kind)
}

/// A bracket or quote was typed: its pair comes with it, or it steps over the one that is
/// already there. (`None`: just that letter.)
pub fn pair(text: &str, sel: Range<usize>, c: char) -> Option<Change> {
    let close = match c {
        '(' => ")",
        '[' => "]",
        '{' => "}",
        '"' => "\"",
        ')' | ']' | '}' => "",
        _ => return None,
    };
    let inside = inside_of(text, sel.start);
    let next = text[sel.end..].chars().next();
    if sel.is_empty() && next == Some(c) {
        // only when that one is not needed by what comes before
        let over = match c {
            '"' => inside.is_some_and(|k| k != Kind::Comment),
            _ if close.is_empty() => {
                let line = &text[line_around(text, sel.start)];
                let open = match c {
                    ')' => '(',
                    ']' => '[',
                    _ => '{',
                };
                inside.is_none() && line.matches(c).count() >= line.matches(open).count()
            }
            _ => false,
        };
        if over {
            return Some(Change::put(sel.end..sel.end + 1, c, 0));
        }
    }
    // (`{` inside of a f"..." begins a value)
    if close.is_empty() || inside.is_some_and(|k| k != Kind::Format || c != '{') {
        return None;
    }
    if !sel.is_empty() {
        let with = format!("{c}{}{close}", &text[sel.clone()]);
        let select = sel.start + 1..sel.end + 1;
        return Some(Change { range: sel, with, select });
    }
    let before = text[..sel.start].chars().last();
    if c == '"' {
        let word = |c: char| c.is_alphanumeric() || c == '_' || c == '"';
        let f = before == Some('f') && !text[..sel.start - 1].ends_with(word);
        if before.is_some_and(word) && !f {
            return None;
        }
    }
    let free = next.is_none_or(|n| n.is_whitespace() || matches!(n, ')' | ']' | '}' | ',' | ';') || (n == '"' && inside == Some(Kind::Format)));
    free.then(|| Change::put(sel, format!("{c}{close}"), 1))
}

/// Backspace: an empty pair goes out whole, and spaces at the start of a line four at a time.
pub fn backspace(text: &str, sel: Range<usize>) -> Option<Change> {
    if !sel.is_empty() || sel.start == 0 {
        return None;
    }
    let at = sel.start;
    let (before, after) = (&text[..at], &text[at..]);
    let pair = [("(", ")"), ("[", "]"), ("{", "}"), ("\"", "\"")];
    if pair.iter().any(|(a, b)| before.ends_with(a) && after.starts_with(b)) && !before.ends_with("\\\"") {
        return Some(Change::put(at - 1..at + 1, "", 0));
    }
    let spaces = &before[line_around(text, at).start..];
    if !spaces.is_empty() && spaces.chars().all(|c| c == ' ') {
        let n = (spaces.len() - 1) % 4 + 1;
        return Some(Change::put(at - n..at, "", 0));
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A text with the cursor at the `|`, or a selection between two of them.
    fn at(marked: &str) -> (String, Range<usize>) {
        let a = marked.find('|').unwrap();
        let rest = marked.replacen('|', "", 1);
        let b = rest.find('|').unwrap_or(a);
        (rest.replacen('|', "", 1), a..b)
    }

    fn after(marked: &str, key: impl Fn(&str, Range<usize>) -> Option<Change>) -> String {
        let (mut text, sel) = at(marked);
        let Some(c) = key(&text, sel) else { return "(nothing)".into() };
        text.replace_range(c.range, &c.with);
        if !c.select.is_empty() {
            text.insert(c.select.end, '|');
        }
        text.insert(c.select.start, '|');
        text
    }

    #[test]
    fn enter_keeps_the_place_and_closes_the_block() {
        let key = |t: &str| after(t, |t, s| Some(enter(t, s)));
        assert_eq!(key("  a|  b"), "  a\n  |b");
        assert_eq!(key("|a"), "\n|a");
        assert_eq!(key("on x() {|"), "on x() {\n    |\n}");
        assert_eq!(key("  on x() {|}"), "  on x() {\n      |\n  }");
        assert_eq!(key("s {\n    if a {|\n}\n"), "s {\n    if a {\n        |\n    }\n}\n", "one was not closed");
        assert_eq!(key("s {\n    if a {|\n    }\n}\n"), "s {\n    if a {\n        |\n    }\n}\n");
        assert_eq!(key("f(|)"), "f(\n    |\n)");
        assert_eq!(key("s { a |b| }"), "s { a \n|}");
        assert_eq!(key("\tlet é = 1|"), "\tlet é = 1\n\t|");
    }

    #[test]
    fn tab_and_comments_on_the_selected_lines() {
        assert_eq!(after("  a|b", |t, s| Some(tab(t, s, false))), "  a |b");
        assert_eq!(after("|a", |t, s| Some(tab(t, s, false))), "    |a");
        assert_eq!(after("x\n  |a\n\nb\n|c", |t, s| Some(tab(t, s, false))), "x\n|      a\n\n    b|\nc");
        assert_eq!(after("      a|", |t, s| Some(tab(t, s, true))), "  a|");
        assert_eq!(after("|\ta\n  b\nc|", |t, s| Some(tab(t, s, true))), "|a\nb\nc|");
        assert_eq!(after(" |a", |t, s| Some(tab(t, s, true))), "|a");
        let c = |t: &str| after(t, |t, s| Some(comment(t, s)));
        assert_eq!(c("  a|b"), "  // a|b");
        assert_eq!(c("  // a|b"), "  a|b");
        assert_eq!(c("|  a\n\n    b|\n"), "|  // a\n\n  //   b|\n");
        assert_eq!(c("|  // a\n\n  //   b|\n"), "|  a\n\n    b|\n");
        assert_eq!(c("|"), "|");
    }

    #[test]
    fn brackets_and_quotes_come_in_pairs() {
        let key = |t: &str, c: char| after(t, |t, s| pair(t, s, c));
        assert_eq!(key("log|", '('), "log(|)");
        assert_eq!(key("log|x", '('), "(nothing)");
        assert_eq!(key("log(|)", ')'), "log()|");
        assert_eq!(key("f(g(|)", ')'), "(nothing)", "one is missing");
        assert_eq!(key("|a + b| * 2", '('), "(|a + b|) * 2");
        assert_eq!(key("log(|)", '"'), "log(\"|\")");
        assert_eq!(key("log(\"a|\")", '"'), "log(\"a\"|)");
        assert_eq!(key("log(f|)", '"'), "log(f\"|\")");
        assert_eq!(key("log(if|)", '"'), "(nothing)");
        assert_eq!(key("log(\"a |b\")", '('), "(nothing)");
        assert_eq!(key("log(f\"a |\")", '{'), "log(f\"a {|}\")");
        assert_eq!(key("// it|", '('), "(nothing)");
        assert_eq!(key("a|", 'x'), "(nothing)");
        let back = |t: &str| after(t, |t, s| backspace(t, s));
        assert_eq!(back("log(|)"), "log|");
        assert_eq!(back("log(\"|\")"), "log(|)");
        assert_eq!(back("log(a|)"), "(nothing)");
        assert_eq!(back("x\n        |a"), "x\n    |a");
        assert_eq!(back("x\n      |a"), "x\n    |a");
        assert_eq!(back("x\n|a"), "(nothing)");
        assert_eq!(back("|"), "(nothing)");
    }

    #[test]
    fn lines_are_followed_through_changes() {
        // (`was`: the lines of the old text; the answer: where each one is now)
        let lines = |old: &str, new: &str| -> Vec<Option<usize>> {
            let (new, cursor) = match new.find('|') {
                Some(c) => (new.replacen('|', "", 1), Some(c)),
                None => (new.to_string(), None),
            };
            let e = Edit::between(old, &new, cursor);
            (1..=line_of(old, old.len())).map(|l| e.map_or(Some(l), |e| e.line_after(old, &new, l))).collect()
        };
        let old = "a\n  b\n  c\nd";
        assert_eq!(lines(old, old), [Some(1), Some(2), Some(3), Some(4)]);
        assert_eq!(lines(old, "a\n  new\n  b\n  c\nd"), [Some(1), Some(3), Some(4), Some(5)]);
        assert_eq!(lines(old, "a\n  |\n  b\n  c\nd"), [Some(1), Some(3), Some(4), Some(5)], "Enter at the end of a");
        assert_eq!(lines(old, "a\n  \n  |b\n  c\nd"), [Some(1), Some(3), Some(4), Some(5)], "Enter before b");
        assert_eq!(lines(old, "a\n  bx|\n  c\nd"), [Some(1), Some(2), Some(3), Some(4)]);
        assert_eq!(lines(old, "a\n  x|\n  c\nd"), [Some(1), Some(2), Some(3), Some(4)], "typed over the first letter");
        assert_eq!(lines(old, "a\n  |c\nd"), [Some(1), None, Some(2), Some(3)], "b was deleted");
        assert_eq!(lines(old, "a|d"), [Some(1), None, None, Some(1)], "joined with the one above");
        assert_eq!(lines(old, "a\n  x\n  y|\nd"), [Some(1), Some(2), Some(3), Some(4)], "pasted over two lines");
        assert_eq!(lines(old, ""), [None; 4]);
        // the same line again: the cursor says which one is new
        assert_eq!(lines("f()\nf()\nf()", "f()\nf()|\nf()\nf()"), [Some(1), Some(3), Some(4)]);
        assert_eq!(lines("f()\nf()\nf()", "f()\n|f()"), [Some(1), None, Some(2)]);
        assert_eq!(lines("é\nê", "é\nè\nê"), [Some(1), Some(3)]);
    }

    #[test]
    fn lines_go_there_and_back() {
        let steps = ["a\nb\nc\nd", "a\nx\nb\nc\nd", "a\nx\nb\nd", "0\na\nx\nb\nd"];
        let edits: Vec<Edit> = steps.windows(2).filter_map(|w| Edit::between(w[0], w[1], None)).collect();
        let (old, new) = (steps[0], steps[3]);
        let there: Vec<_> = (1..=4).map(|l| line_after_all(&edits, old, new, l)).collect();
        assert_eq!(there, [Some(2), Some(4), None, Some(5)]);
        let back: Vec<_> = (1..=5).map(|l| line_before_all(&edits, old, new, l)).collect();
        assert_eq!(back, [None, Some(1), None, Some(2), Some(4)]);
        assert_eq!(line_after_all(&[], old, old, 3), Some(3));
    }
}
