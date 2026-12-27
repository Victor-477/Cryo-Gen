//! What the script editor knows about a script while it is being written: what is declared in it,
//! where each name can be used and what each thing is. It reads the pieces of the text (see
//! `highlight.rs`) and not the finished program, because a script being written is wrong most
//! of the time.

use crate::api;
use crate::highlight::{tokens, Kind, Token};
use cryo_lang::lexer::{KEYWORDS, TYPES};
use std::ops::Range;

/// How far what a name is worth is followed: `let a = b`, `let b = c`...
const DEEPEST: u32 = 12;

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum What {
    Script,
    /// A field that shows in the Inspector.
    Prop,
    Field,
    Fn,
    Event,
    State,
    /// A parameter or a variable of a function.
    Local,
}

#[derive(Clone, Debug)]
pub struct Decl {
    pub what: What,
    pub name: String,
    /// Where its name is written.
    pub at: usize,
    pub line: usize,
    /// The part of the file that can use it.
    seen: Range<usize>,
    /// Its type (or what it returns), when it is written.
    ty: String,
    /// The pieces of its first value, or of the body of a function.
    value: Range<usize>,
    /// The value is a list that a `for` goes through.
    each: bool,
    /// Of functions and events: names and types.
    pub params: Vec<(String, String)>,
    /// The comment above it.
    pub help: String,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Block {
    /// Outside of the script.
    File,
    Script,
    State,
    Body,
}

#[derive(Default)]
pub struct Outline {
    src: String,
    /// Without the comments.
    toks: Vec<Token>,
    comments: Vec<Token>,
    pub decls: Vec<Decl>,
    /// Files it uses: where the name of each is written, and the name.
    pub uses: Vec<(usize, String)>,
    /// The files it uses, and the ones they use.
    pub others: Vec<(String, Outline)>,
    /// From the `{` to the `}`.
    blocks: Vec<(Range<usize>, Block)>,
}

/// (`state` and `use` are only words of the language where they begin something)
fn is_name(word: &str) -> bool {
    word.starts_with(|c: char| c.is_alphabetic() || c == '_') && (matches!(word, "state" | "use") || !KEYWORDS.contains(&word))
}

/// The type of what is in a list: `entity` for `list<entity>`.
fn item_of(ty: &str) -> &str {
    match api::inside(ty) {
        ("list", item) => item,
        ("vec3", _) => "num",
        ("text", _) => "text",
        _ => "",
    }
}

/// What has members among the things something may be: `entity` for `entity|nil`.
pub fn group_of(ty: &str) -> &str {
    ty.split('|').map(|t| api::inside(t).0).find(|t| !api::group(t).is_empty() || *t == "global").unwrap_or("")
}

impl Outline {
    /// `others`: the files it uses, already read.
    pub fn new(src: &str) -> Outline {
        let (comments, toks) = tokens(src).into_iter().partition(|t| t.kind == Kind::Comment);
        let mut o = Outline { src: src.to_string(), toks, comments, ..Default::default() };
        o.read();
        o
    }

    /// The same, with the files it uses.
    pub fn with_files(src: &str, read: &mut dyn FnMut(&str) -> Option<String>) -> Outline {
        let mut o = Outline::new(src);
        let mut wanted: Vec<String> = o.uses.iter().map(|u| u.1.clone()).collect();
        while let Some(path) = wanted.pop() {
            if o.others.iter().any(|(p, _)| *p == path) {
                continue;
            }
            if let Some(text) = read(&path) {
                let used = Outline::new(&text);
                wanted.extend(used.uses.iter().map(|u| u.1.clone()));
                o.others.push((path, used));
            }
        }
        o
    }

    pub fn src(&self) -> &str {
        &self.src
    }

    /// The text of a piece (nothing past the end).
    pub fn word(&self, i: usize) -> &str {
        self.toks.get(i).map_or("", |t| &self.src[t.start..t.end])
    }

    pub fn token(&self, i: usize) -> Option<Token> {
        self.toks.get(i).copied()
    }

    /// Is there a line break before this piece?
    pub fn new_line(&self, i: usize) -> bool {
        match (i.checked_sub(1).and_then(|p| self.toks.get(p)), self.toks.get(i)) {
            (Some(a), Some(b)) => self.src[a.end..b.start].contains('\n'),
            _ => true,
        }
    }

    pub fn line_of(&self, at: usize) -> usize {
        self.src[..at].matches('\n').count() + 1
    }

    pub fn in_comment(&self, at: usize) -> bool {
        self.comments.iter().any(|c| {
            let whole = self.src[c.start..].starts_with("/*") && self.src[..c.end].ends_with("*/") && c.end - c.start >= 4;
            c.start < at && (at < c.end || (at == c.end && !whole))
        })
    }

    /// The last piece that begins before a place.
    pub fn before(&self, at: usize) -> Option<usize> {
        self.toks.partition_point(|t| t.start < at).checked_sub(1)
    }

    /// What kind of block a place is in.
    pub fn block(&self, at: usize) -> Block {
        self.blocks.iter().filter(|(r, _)| r.start < at && at <= r.end).max_by_key(|(r, _)| r.start).map_or(Block::File, |b| b.1)
    }

    // ---------- declarations ----------

    fn read(&mut self) {
        let end = self.src.len();
        // the blocks open, with the variables that end with each
        let mut open: Vec<(usize, Block, Vec<usize>, Option<usize>)> = vec![];
        // what the next `{` begins
        let mut next: Option<(Block, Vec<usize>, Option<usize>)> = None;
        let mut i = 0;
        while i < self.toks.len() {
            let at = self.toks[i];
            let here = open.last().map_or(Block::File, |o| o.1);
            let member = i > 0 && self.word(i - 1) == ".";
            let named = is_name(self.word(i + 1));
            match self.word(i) {
                "{" => {
                    let (block, locals, of) = next.take().unwrap_or((if here == Block::File { Block::Script } else { Block::Body }, vec![], None));
                    for l in &locals {
                        self.decls[*l].seen.start = at.end;
                    }
                    if let Some(d) = of {
                        self.decls[d].value = i + 1..self.toks.len();
                    }
                    self.blocks.push((at.start..end, block));
                    open.push((self.blocks.len() - 1, block, locals, of));
                }
                "}" => {
                    if let Some((block, _, locals, of)) = open.pop() {
                        self.blocks[block].0.end = at.start;
                        for l in locals {
                            self.decls[l].seen.end = at.start;
                        }
                        if let Some(d) = of {
                            self.decls[d].value.end = i;
                        }
                    }
                }
                "use" if here == Block::File && self.toks.get(i + 1).is_some_and(|t| t.kind == Kind::Text) => {
                    let t = self.toks[i + 1];
                    self.uses.push((t.start, self.word(i + 1).trim_matches('"').to_string()));
                }
                "script" if here == Block::File && named => {
                    self.declare(What::Script, i + 1, 0..end);
                    next = Some((Block::Script, vec![], None));
                }
                "state" if here == Block::Script && named => {
                    self.declare(What::State, i + 1, 0..end);
                    next = Some((Block::State, vec![], None));
                }
                "fn" | "on" if !member && named && self.word(i + 2) == "(" => {
                    let what = if self.word(i) == "fn" { What::Fn } else { What::Event };
                    let d = self.declare(what, i + 1, 0..end);
                    let mut locals = vec![];
                    let mut j = i + 3;
                    while j < self.toks.len() && !matches!(self.word(j), ")" | "{" | "}") {
                        if is_name(self.word(j)) {
                            let l = self.declare(What::Local, j, end..end);
                            self.decls[l].help.clear();
                            if self.word(j + 1) == ":" {
                                self.decls[l].ty = self.word(j + 2).to_string();
                                j += 2;
                            } else if what == What::Event {
                                let known = api::method("events", &self.decls[d].name).and_then(|e| e.params.as_ref());
                                self.decls[l].ty = known.and_then(|p| p.get(locals.len())).map(|p| p.ty.to_string()).unwrap_or_default();
                            }
                            let param = (self.decls[l].name.clone(), self.decls[l].ty.clone());
                            self.decls[d].params.push(param);
                            locals.push(l);
                        }
                        j += 1;
                    }
                    if self.word(j + 1) == "->" {
                        self.decls[d].ty = self.word(j + 2).to_string();
                        j += 2;
                    }
                    next = Some((Block::Body, locals, Some(d)));
                    i = if self.word(j) == "{" { j } else { j + 1 };
                    continue;
                }
                "prop" | "var" | "let" if !member && named => {
                    let what = match (self.word(i), here) {
                        ("prop", _) => What::Prop,
                        ("var", Block::Script) => What::Field,
                        _ => What::Local,
                    };
                    let d = self.declare(what, i + 1, 0..end);
                    let mut j = i + 2;
                    if self.word(j) == ":" {
                        self.decls[d].ty = self.word(j + 1).to_string();
                        j += 2;
                    }
                    if self.word(j) == "=" {
                        let from = j + 1;
                        j = from;
                        self.expr(&mut j, DEEPEST);
                        self.decls[d].value = from..j;
                    }
                    if what == What::Local {
                        // (not inside of its own value, written or not)
                        let unwritten = self.word(j - 1) == "=";
                        self.decls[d].seen.start = match self.toks.get(if unwritten { j } else { j.max(i + 2) - 1 }) {
                            Some(t) if unwritten => t.start,
                            Some(t) => t.end,
                            None => end + 1,
                        };
                        if let Some(o) = open.last_mut() {
                            o.2.push(d);
                        }
                    }
                    // the value is read again: it may hold other declarations by mistake
                    i += 2;
                    continue;
                }
                "for" if !member && named => {
                    let d = self.declare(What::Local, i + 1, end..end);
                    let mut j = i + 2;
                    if self.word(j) == "in" {
                        j += 1;
                        self.expr(&mut j, DEEPEST);
                        self.decls[d].value = i + 3..j;
                        self.decls[d].each = true;
                        if self.word(j) == ".." {
                            j += 1;
                            self.expr(&mut j, DEEPEST);
                        }
                    }
                    next = Some((Block::Body, vec![d], None));
                    i = j;
                    continue;
                }
                _ => {}
            }
            i += 1;
        }
    }

    fn declare(&mut self, what: What, i: usize, seen: Range<usize>) -> usize {
        let t = self.toks[i];
        // the comments of the lines right above it
        let mut help = vec![];
        let mut line = self.src[..t.start].rfind('\n').unwrap_or(0);
        for c in self.comments[..self.comments.partition_point(|c| c.end <= line)].iter().rev() {
            let alone = self.src[..c.start].rsplit('\n').next().is_some_and(|l| l.trim().is_empty());
            if self.src[c.end..line].contains('\n') || !alone || !self.src[c.end..line].trim().is_empty() {
                break;
            }
            help.push(self.src[c.start..c.end].trim_start_matches(['/', '*']).trim_end_matches(['/', '*']).trim());
            line = self.src[..c.start].rfind('\n').unwrap_or(0);
        }
        help.reverse();
        self.decls.push(Decl {
            what,
            name: self.word(i).to_string(),
            at: t.start,
            line: self.line_of(t.start),
            seen,
            ty: String::new(),
            value: 0..0,
            each: false,
            params: vec![],
            help: help.join("\n"),
        });
        self.decls.len() - 1
    }

    /// What this file and the ones it uses declare that a place can see, the nearest first.
    /// With the file of each (`None`: this one).
    pub fn seen_from(&self, at: usize) -> Vec<(Option<&str>, &Decl)> {
        let mut locals: Vec<&Decl> = self.decls.iter().filter(|d| d.what == What::Local && d.seen.start <= at && at <= d.seen.end).collect();
        locals.sort_by_key(|d| std::cmp::Reverse(d.at));
        let own = self.decls.iter().filter(|d| matches!(d.what, What::Prop | What::Field | What::Fn));
        let others = self.others.iter().flat_map(|(file, o)| {
            o.decls.iter().filter(|d| matches!(d.what, What::Prop | What::Field | What::Fn)).map(move |d| (Some(file.as_str()), d))
        });
        locals.into_iter().chain(own).map(|d| (None, d)).chain(others).collect()
    }

    /// What a name means at a place.
    pub fn find(&self, name: &str, at: usize) -> Option<(Option<&str>, &Decl)> {
        let named = || self.decls.iter().filter(|d| d.name == name);
        let shared = |d: &&Decl| matches!(d.what, What::Prop | What::Field | What::Fn);
        let local = named().filter(|d| d.what == What::Local && d.seen.start <= at && at <= d.seen.end).max_by_key(|d| d.at);
        if let Some(d) = local.or_else(|| named().find(shared)) {
            return Some((None, d));
        }
        self.others.iter().find_map(|(file, o)| o.decls.iter().filter(|d| d.name == name).find(shared).map(|d| (Some(file.as_str()), d)))
    }

    /// Events and states: they are not used as values.
    pub fn declared(&self, what: What, name: &str) -> Option<(Option<&str>, &Decl)> {
        let is = |d: &&Decl| d.what == what && d.name == name;
        let own = self.decls.iter().find(is).map(|d| (None, d));
        own.or_else(|| self.others.iter().find_map(|(file, o)| o.decls.iter().find(is).map(|d| (Some(file.as_str()), d))))
    }

    // ---------- types ----------

    fn outline_of(&self, file: Option<&str>) -> &Outline {
        file.and_then(|f| self.others.iter().find(|(p, _)| p == f)).map_or(self, |(_, o)| o)
    }

    /// The type of what was declared, as in `api.txt` ("" when it cannot be told).
    pub fn type_of(&self, file: Option<&str>, d: &Decl) -> String {
        self.outline_of(file).type_in(d, 0)
    }

    fn type_in(&self, d: &Decl, deep: u32) -> String {
        if !d.ty.is_empty() || d.value.is_empty() || deep >= DEEPEST {
            return if TYPES.contains(&api::inside(&d.ty).0) || d.ty.contains(['|', '<']) { d.ty.clone() } else { String::new() };
        }
        if d.what == What::Fn {
            // what its first `return` gives
            let gives = |i: &usize| self.word(*i) == "return" && !self.new_line(*i + 1) && self.word(*i + 1) != "}";
            return d.value.clone().find(gives).map(|i| self.expr(&mut (i + 1), deep + 1)).unwrap_or_default();
        }
        let mut i = d.value.start;
        let ty = self.expr(&mut i, deep + 1);
        if !d.each {
            return ty;
        }
        match (self.word(i), group_of(&ty)) {
            ("..", _) => "num".into(),
            (_, "map") => "text".into(),
            _ => item_of(&ty).to_string(),
        }
    }

    /// The type of the expression that begins at a piece; `i` goes to what comes after it.
    /// (At the deepest level only the end is looked for.)
    pub fn expr(&self, i: &mut usize, deep: u32) -> String {
        let mut ty = self.operand(i, deep, usize::MAX);
        while let Some(t) = self.toks.get(*i) {
            let op = &self.src[t.start..t.end];
            match op {
                "==" | "!=" | "<" | "<=" | ">" | ">=" | "and" | "or" => {
                    *i += 1;
                    self.operand(i, deep, usize::MAX);
                    ty = "bool".into();
                }
                "??" => {
                    *i += 1;
                    let other = self.operand(i, deep, usize::MAX);
                    if ty.is_empty() || ty == "nil" || ty == "any" {
                        ty = other;
                    }
                }
                "?" if !self.new_line(*i) => {
                    *i += 1;
                    ty = self.expr(i, deep);
                    if self.word(*i) == ":" {
                        *i += 1;
                        let other = self.expr(i, deep);
                        if ty.is_empty() || ty == "nil" {
                            ty = other;
                        }
                    }
                    return ty;
                }
                "-" if self.new_line(*i) => break,
                "+" | "-" | "*" | "/" | "%" | "**" | "|" | "&" | "^" | "<<" | ">>" => {
                    *i += 1;
                    let other = self.operand(i, deep, usize::MAX);
                    let (a, b) = (group_of(&ty), group_of(&other));
                    if ty != "bool" {
                        ty = match (op, a, b) {
                            ("+", "text", _) | ("+", _, "text") => "text",
                            (_, "vec3", _) | (_, _, "vec3") => "vec3",
                            ("+", "list", "list") => "list",
                            _ if ty.contains("num") || other.contains("num") => "num",
                            _ => "",
                        }
                        .into();
                    }
                }
                _ => break,
            }
        }
        ty
    }

    /// After the piece that closes the one at `i` (a bracket of any kind). When it was not
    /// closed, before the one that closes what is around it.
    fn skip(&self, i: usize) -> usize {
        let mut open = vec![];
        for j in i..self.toks.len() {
            match self.word(j) {
                "(" => open.push(")"),
                "[" => open.push("]"),
                "{" => open.push("}"),
                w @ (")" | "]" | "}") => {
                    if open.last() != Some(&w) {
                        return j;
                    }
                    open.pop();
                    if open.is_empty() {
                        return j + 1;
                    }
                }
                _ => {}
            }
        }
        self.toks.len()
    }

    /// The piece that opens what the one at `i` closes.
    fn opening(&self, i: usize) -> Option<usize> {
        let mut closed = vec![];
        for j in (0..=i).rev() {
            match self.word(j) {
                ")" => closed.push("("),
                "]" => closed.push("["),
                "}" => closed.push("{"),
                w @ ("(" | "[" | "{") => {
                    if closed.pop() != Some(w) {
                        return None;
                    }
                    if closed.is_empty() {
                        return Some(j);
                    }
                }
                _ => {}
            }
        }
        None
    }

    /// A value and what follows it (`.name`, `(...)`, `[...]`), up to the piece `stop`.
    fn operand(&self, i: &mut usize, deep: u32, stop: usize) -> String {
        let Some(t) = self.toks.get(*i).copied() else { return String::new() };
        let start = *i;
        let mut ty = match (t.kind, self.word(start)) {
            (Kind::Sign, ")" | "]" | "}" | "," | ";" | ":" | "=" | "=>") => return String::new(),
            (Kind::Sign, "-") => {
                *i += 1;
                return self.operand(i, deep, stop);
            }
            (Kind::Word, "not") => {
                *i += 1;
                self.operand(i, deep, stop);
                return "bool".into();
            }
            (Kind::Sign, "(") => {
                *i += 1;
                let ty = self.expr(i, deep);
                *i = self.skip(start).max(*i);
                ty
            }
            (Kind::Sign, "[") => {
                let item = if deep < DEEPEST { self.expr(&mut (start + 1), deep) } else { String::new() };
                *i = self.skip(start);
                if item.is_empty() || item.contains('|') { "list".into() } else { format!("list<{item}>") }
            }
            (Kind::Sign, "{") => {
                *i = self.skip(start);
                "map".into()
            }
            (Kind::Format, _) => {
                // to the part that does not open another `{`
                while self.toks.get(*i).is_some_and(|t| t.kind == Kind::Format && self.src[..t.end].ends_with('{')) {
                    *i += 1;
                    while self.toks.get(*i).is_some_and(|t| t.kind != Kind::Format) && !self.new_line(*i) {
                        *i += 1;
                    }
                }
                *i += usize::from(self.toks.get(*i).is_some_and(|t| t.kind == Kind::Format));
                "text".into()
            }
            (Kind::Number, _) => {
                *i += 1;
                "num".into()
            }
            (Kind::Text, _) => {
                *i += 1;
                "text".into()
            }
            (Kind::Word, name) => {
                *i += 1;
                if self.word(*i) == "(" && !self.new_line(*i) && *i < stop {
                    *i = self.skip(*i);
                    match (deep < DEEPEST).then(|| self.find(name, t.start)) {
                        Some(Some((file, d))) => self.outline_of(file).type_in(d, deep + 1),
                        Some(None) => api::function(name).map(|f| f.ty.to_string()).unwrap_or_default(),
                        None => String::new(),
                    }
                } else {
                    self.name_type(name, t.start, deep)
                }
            }
            _ => {
                *i += 1;
                String::new()
            }
        };
        while *i < stop {
            match self.word(*i) {
                "." => {
                    let name = self.toks.get(*i + 1).filter(|t| t.kind == Kind::Word).map(|_| self.word(*i + 1));
                    *i += 1 + usize::from(name.is_some());
                    let (of, name) = (group_of(&ty).to_string(), name.unwrap_or(""));
                    ty = if self.word(*i) == "(" && !self.new_line(*i) && *i < stop {
                        *i = self.skip(*i);
                        api::method(&of, name).map(|m| m.ty.to_string()).unwrap_or_default()
                    } else {
                        api::member(&of, name).map(|m| m.ty.to_string()).unwrap_or_default()
                    };
                }
                "[" if !self.new_line(*i) => {
                    *i = self.skip(*i);
                    ty = item_of(&ty).to_string();
                }
                "(" if !self.new_line(*i) => {
                    *i = self.skip(*i);
                    ty.clear();
                }
                _ => break,
            }
        }
        ty
    }

    fn name_type(&self, name: &str, at: usize, deep: u32) -> String {
        if deep >= DEEPEST {
            return String::new();
        }
        if let Some((file, d)) = self.find(name, at) {
            return self.outline_of(file).type_in(d, deep + 1);
        }
        match name {
            "true" | "false" => "bool",
            "nil" => "nil",
            "self" => "entity",
            "PI" | "TAU" | "E" => "num",
            _ if api::is_object(name) => name,
            _ => "",
        }
        .into()
    }

    /// The type of what comes before a piece: of `self.position` before the second `.` of
    /// `self.position.x`.
    pub fn type_before(&self, dot: usize) -> String {
        let Some(mut j) = dot.checked_sub(1) else { return String::new() };
        if self.toks[j].kind == Kind::Format {
            return "text".into();
        }
        loop {
            if matches!(self.word(j), ")" | "]" | "}") {
                let Some(open) = self.opening(j) else { return String::new() };
                j = open;
                // what is called or looked into
                let value = |t: &Token| t.kind == Kind::Word || matches!(&self.src[t.start..t.end], ")" | "]");
                if j > 0 && !self.new_line(j) && self.word(j) != "{" && value(&self.toks[j - 1]) && (is_name(self.word(j - 1)) || self.toks[j - 1].kind == Kind::Sign) {
                    j -= 1;
                    continue;
                }
            }
            if j > 1 && self.word(j - 1) == "." {
                j -= 2;
                continue;
            }
            break;
        }
        self.operand(&mut j.clone(), 0, dot)
    }

    /// The call a place is inside of the parentheses of: the name's piece and which of the
    /// values it is at. `true` when it is inside a list given to it.
    pub fn call_around(&self, before: usize) -> Option<(usize, usize, bool)> {
        let (mut arg, mut in_list) = (0, false);
        let mut j = before;
        loop {
            match self.word(j) {
                ")" | "]" | "}" => j = self.opening(j)?,
                "," => arg += 1,
                "[" => (arg, in_list) = (0, true),
                "(" => {
                    let name = j.checked_sub(1)?;
                    let called = self.toks[name].kind == Kind::Word && !self.new_line(j) && !matches!(self.word(name), "and" | "or" | "not" | "in" | "if" | "while" | "return" | "match");
                    let declared = name > 0 && matches!(self.word(name - 1), "fn" | "on");
                    if called && !declared {
                        return Some((name, arg, in_list));
                    }
                    (arg, in_list) = (0, false);
                }
                "{" | ";" => return None,
                _ => {}
            }
            j = j.checked_sub(1)?;
        }
    }

    /// The function or method whose name is a piece: of the engine or of the scripts.
    pub fn called(&self, name: usize) -> Option<Called<'_>> {
        let word = self.word(name);
        if name > 0 && self.word(name - 1) == "." {
            let ty = self.type_before(name - 1);
            return api::method(group_of(&ty), word).map(Called::Engine);
        }
        match self.find(word, self.toks.get(name)?.start) {
            Some((file, d)) => (d.what == What::Fn).then_some(Called::Own(file, d)),
            None => api::function(word).map(Called::Engine),
        }
    }
}

pub enum Called<'a> {
    Engine(&'static api::Item),
    Own(Option<&'a str>, &'a Decl),
}

#[cfg(test)]
mod tests {
    use super::*;

    const SRC: &str = r#"use "scripts/util.cryo"
// The hero
// of the game
script Hero {
    // metres per second
    prop speed: num = 5
    var foes = scene.tagged("foe")
    var home = vec3(1, 2, 3)
    fn near(e, r: num) -> bool {
        let d = e.position - self.position
        return length(d) < r
    }
    fn first() { return foes[0] }
    on collide(other, normal) {
        let k = half(speed) + 1
        for foe in foes {
            var p = foe.position.normalized()
        }
        for i in 0..3 { }
        for name in {a: 1} { }
        let hit = scene.raycast(self.position, normal, 3)
        let best = first()
        let words = "a,b".split(",")
        let far = near(other, 2) ? "yes" : "no"
        let c = (home * 2 - normal).length() > 3 and true
    }
    state idle { on enter() { let here = 1 } }
}
"#;

    fn read(src: &str) -> Outline {
        Outline::with_files(src, &mut |f| (f == "scripts/util.cryo").then(|| "script Util {\n  // in two\n  fn half(x) { return x / 2 }\n  var shared = [1, 2]\n}".to_string()))
    }

    #[test]
    fn what_is_declared_and_where_it_is_seen() {
        let o = read(SRC);
        let list: Vec<(What, &str)> = o.decls.iter().filter(|d| d.what != What::Local).map(|d| (d.what, d.name.as_str())).collect();
        use What::*;
        assert_eq!(
            list,
            [(Script, "Hero"), (Prop, "speed"), (Field, "foes"), (Field, "home"), (Fn, "near"), (Fn, "first"), (Event, "collide"), (State, "idle"), (Event, "enter")]
        );
        assert_eq!(o.decls[0].help, "The hero\nof the game");
        assert_eq!(o.declared(State, "idle").unwrap().1.line, 27);
        let at = |s: &str| SRC.find(s).unwrap() + s.len();
        let names = |place: usize| -> Vec<&str> { o.seen_from(place).iter().map(|(_, d)| d.name.as_str()).collect() };
        assert_eq!(names(at("return length(")), ["d", "r", "e", "speed", "foes", "home", "near", "first", "half", "shared"]);
        assert_eq!(names(at("var p = foe"))[..4], ["foe", "k", "normal", "other"], "not `p`, inside of its own value");
        assert_eq!(names(at("let hit = "))[..3], ["k", "normal", "other"], "what the loops had is gone");
        assert_eq!(names(at("let here = 1 "))[..2], ["here", "speed"]);
        assert_eq!(o.find("half", at("let k = ")).unwrap().0, Some("scripts/util.cryo"));
        assert_eq!(o.find("half", 0).unwrap().1.help, "in two");
        assert_eq!((o.block(at("prop ")), o.block(at("state idle {")), o.block(at("let k")), o.block(3)), (Block::Script, Block::State, Block::Body, Block::File));
    }

    #[test]
    fn types_are_told_from_the_first_values() {
        let o = read(SRC);
        for (name, ty) in [
            ("speed", "num"),
            ("foes", "list<entity>"),
            ("home", "vec3"),
            ("near", "bool"),
            ("first", "entity"),
            ("other", "entity"),
            ("normal", "vec3"),
            ("k", "num"),
            ("foe", "entity"),
            ("p", "vec3"),
            ("i", "num"),
            ("name", "text"),
            ("best", "entity"),
            ("words", "list<text>"),
            ("far", "text"),
            ("c", "bool"),
            ("d", "vec3"),
            ("e", ""),
        ] {
            let d = o.decls.iter().find(|d| d.name == name).unwrap();
            assert_eq!(o.type_of(None, d), ty, "{name}");
        }
        let hit = o.decls.iter().find(|d| d.name == "hit").unwrap();
        assert_eq!(group_of(&o.type_of(None, hit)), "hit");
        // a circle has no answer, and no end
        let o = read("script A { on update(dt) { let a = b\n let b = a } fn f() { return g() } fn g() { return f() } var x = y\n var y = x }");
        assert!(o.decls.iter().all(|d| o.type_of(None, d).is_empty() || d.name == "dt"));
    }

    #[test]
    fn the_type_before_a_dot() {
        let ty = |code: &str| {
            let src = format!("script A {{\n var m = {{}}\n on update(dt) {{\n  let e = scene.find(\"x\")\n  let l = [e]\n  {code}\n }}\n}}");
            let at = src.find(code).unwrap() + code.len();
            let o = read(&src);
            o.type_before(o.before(at).unwrap())
        };
        for (code, want) in [
            ("self.", "entity"),
            ("self.position.", "vec3"),
            ("(self.position * 2).", "vec3"),
            ("scene.find(\"a\").", "entity"),
            ("e.children()[0].", "entity"),
            ("l[1].position.", "vec3"),
            ("\"a,b\".split(\",\").", "list<text>"),
            ("if e.", "entity"),
            ("let q = 1 + e.position.x.", "num"),
            ("foo(1, e.", "entity"),
            ("f\"hp {e.", "entity"),
            ("f\"hp {dt}\".", "text"),
            ("input.", "input"),
            ("m.", "map"),
            ("vec3(1).", "vec3"),
            ("[1, 2].", "list<num>"),
            ("who.", ""),
            (").", ""),
            ("{a: 1}.", "map"),
        ] {
            assert_eq!(ty(code), want, "{code}");
        }
    }

    /// Whatever is written so far, nothing stops the editor.
    #[test]
    fn a_script_cut_anywhere_is_read() {
        let hero = include_str!("../template/ashen_scripts/Hero.cryo");
        for src in [SRC, &hero[..6000]] {
            for (n, _) in src.char_indices().step_by(if src.len() > 2000 { 23 } else { 1 }) {
                let o = read(&src[..n]);
                for d in &o.decls {
                    o.type_of(None, d);
                }
                for i in 0..=o.toks.len().min(200) {
                    o.type_before(i);
                    o.called(i);
                }
                if let Some(b) = o.before(n) {
                    o.call_around(b);
                }
                o.block(n);
            }
        }
    }
}
