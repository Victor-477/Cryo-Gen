//! What fits at the cursor of the script editor, what to say about a name and where it was
//! declared. (What is in the script comes from `outline.rs`; what the engine has, from `api.rs`.)

use crate::api::{self, Item};
use crate::highlight::Kind;
use crate::outline::{group_of, Block, Called, Decl, Outline, What};
use cryo_lang::lexer::TYPES;
use std::ops::Range;

/// What is expected at the cursor.
#[derive(Clone, Debug, PartialEq)]
pub enum Want {
    Nothing,
    /// After a dot: a member of this type ("" when it cannot be told).
    Member(String),
    /// A name; `first` when a statement begins here.
    Name { first: bool },
    Event,
    State,
    Type,
    /// The words that begin what goes in a file, in the script or in a state.
    Start(Block),
    /// Inside of a text: a name of this kind (`key`, `sound`...).
    Text(String),
}

/// A place where something is being written.
#[derive(Clone, Debug, PartialEq)]
pub struct Spot {
    pub want: Want,
    /// Where the name being written begins, and where it ends (it may go on after the cursor).
    pub range: Range<usize>,
    /// What was written of it before the cursor.
    pub typed: String,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Icon {
    Value,
    Call,
    Word,
    Event,
    Text,
}

/// Something that fits there.
#[derive(Clone, Debug, PartialEq)]
pub struct Choice {
    pub name: String,
    pub icon: Icon,
    /// At the right: its type or where it comes from.
    pub kind: String,
    /// The whole of it: `raycast(from: vec3, ...): hit`.
    pub title: String,
    pub help: String,
    /// What is written, and how many bytes from its end the cursor goes to.
    pub insert: String,
    pub back: usize,
}

/// A name of the project that goes inside a text (a key, a sound...) and what it is.
pub type Named = (String, String);

/// What is known about a name, for who points at it.
#[derive(Clone, Debug, PartialEq)]
pub struct Note {
    pub title: String,
    pub help: String,
}

/// Where something was declared: in a file (`None`: the open one), from a byte.
#[derive(Clone, Debug, PartialEq)]
pub struct Place {
    pub file: Option<String>,
    pub at: usize,
}

/// The call the cursor is inside of.
#[derive(Clone, Debug, PartialEq)]
pub struct CallHelp {
    pub name: String,
    /// How each value is written, and which one the cursor is at.
    pub params: Vec<String>,
    pub now: usize,
    pub gives: String,
    pub help: String,
}

/// How well a name answers to what was typed: 0 is the best; `None` when it does not.
fn score(name: &str, typed: &str) -> Option<u32> {
    if typed.is_empty() || name.starts_with(typed) {
        return Some(0);
    }
    let (name, typed) = (name.to_lowercase(), typed.to_lowercase());
    if name.starts_with(&typed) {
        return Some(1);
    }
    if name.split(['_', '/', ' ', '.']).any(|part| part.starts_with(&typed)) {
        return Some(2);
    }
    if name.contains(&typed) {
        return Some(3);
    }
    // the letters in their order, from the first: `mvt` is `move_toward`
    let mut rest = name.chars();
    let first = name.chars().next() == typed.chars().next();
    (first && typed.chars().all(|c| rest.any(|n| n == c))).then_some(4)
}

fn title_of(d: &Decl, ty: &str) -> String {
    let params: Vec<String> = d.params.iter().map(|(n, t)| if t.is_empty() { n.clone() } else { format!("{n}: {}", api::plain(t)) }).collect();
    let ty = if ty.is_empty() { String::new() } else { format!(": {}", api::plain(ty)) };
    match d.what {
        What::Fn => format!("fn {}({}){ty}", d.name, params.join(", ")),
        What::Event => format!("on {}({})", d.name, params.join(", ")),
        What::State => format!("state {}", d.name),
        What::Script => format!("script {}", d.name),
        What::Prop => format!("prop {}{ty}", d.name),
        What::Field => format!("var {}{ty}", d.name),
        What::Local => format!("{}{ty}", d.name),
    }
}

/// A call is written with its parentheses, and the cursor inside when it takes something.
fn call_text(name: &str, takes: bool) -> (String, usize) {
    (format!("{name}()"), usize::from(takes))
}

impl Choice {
    fn of_item(i: &Item, note: &str) -> Choice {
        let (insert, back) = if i.is_call() { call_text(i.name, i.more || i.params.iter().flatten().next().is_some()) } else { (i.name.to_string(), 0) };
        Choice {
            name: i.name.to_string(),
            icon: if i.is_call() { Icon::Call } else { Icon::Value },
            kind: if note.is_empty() { api::plain(i.ty) } else { note.to_string() },
            title: i.signature(),
            help: i.help().to_string(),
            insert,
            back,
        }
    }

    fn of_decl(d: &Decl, ty: &str, file: Option<&str>) -> Choice {
        let call = d.what == What::Fn;
        let (insert, back) = if call { call_text(&d.name, !d.params.is_empty()) } else { (d.name.clone(), 0) };
        let from = file.map(|f| f.rsplit('/').next().unwrap_or(f).to_string());
        Choice {
            name: d.name.clone(),
            icon: if call { Icon::Call } else { Icon::Value },
            kind: from.unwrap_or_else(|| api::plain(ty)),
            title: title_of(d, ty),
            help: d.help.clone(),
            insert,
            back,
        }
    }

    fn of_word(i: &Item) -> Choice {
        let object = api::is_object(i.name) || matches!(i.name, "self" | "PI" | "TAU" | "E");
        Choice {
            name: i.name.to_string(),
            icon: if object { Icon::Value } else { Icon::Word },
            kind: String::new(),
            title: i.name.to_string(),
            help: i.help().to_string(),
            insert: i.name.to_string(),
            back: 0,
        }
    }
}

impl Outline {
    /// What is being written at the cursor.
    pub fn spot(&self, cursor: usize) -> Spot {
        let nothing = Spot { want: Want::Nothing, range: cursor..cursor, typed: String::new() };
        if self.in_comment(cursor) {
            return nothing;
        }
        let Some(k) = self.before(cursor) else {
            return Spot { want: Want::Start(Block::File), ..nothing };
        };
        let t = self.token(k).expect("it is there");
        let (mut range, mut before) = (cursor..cursor, Some(k));
        if cursor <= t.end {
            match t.kind {
                Kind::Text => {
                    let closed = t.end - t.start > 1 && self.word(k).ends_with('"') && !self.word(k).ends_with("\\\"");
                    if cursor < t.end || !closed {
                        let typed = self.src()[t.start + 1..cursor].to_string();
                        return Spot { want: Want::Text(self.text_kind(k)), range: t.start + 1..t.end - usize::from(closed), typed };
                    }
                }
                Kind::Format if cursor < t.end || !self.word(k).ends_with('{') => return nothing,
                Kind::Number => return nothing,
                // between the two dots of `self.position..x`
                Kind::Sign if cursor < t.end => {
                    let want = if self.word(k) == ".." { Want::Member(self.type_before(k)) } else { Want::Nothing };
                    return Spot { want, ..nothing };
                }
                Kind::Word => {
                    range = t.start..t.end;
                    before = k.checked_sub(1);
                }
                _ => {}
            }
        }
        let typed = self.src()[range.start..cursor].to_string();
        let new_line = before.is_none_or(|b| self.token(b).is_none_or(|b| self.src()[b.end..range.start].contains('\n')));
        let block = self.block(range.start);
        let prev = before.map_or("", |b| self.word(b));
        let after_dot = before.is_some_and(|b| b > 0 && self.word(b - 1) == ".");
        let want = match prev {
            "." => Want::Member(self.type_before(before.unwrap_or(0))),
            "on" if !after_dot && !new_line => Want::Event,
            "goto" if !after_dot && !new_line => Want::State,
            "let" | "var" | "prop" | "fn" | "script" | "for" if !after_dot && !new_line => Want::Nothing,
            "state" if block == Block::Script && !new_line => Want::Nothing,
            "->" => Want::Type,
            ":" if before.is_some_and(|b| self.is_annotation(b)) => Want::Type,
            _ => match block {
                // (the value of a field)
                Block::Script if !new_line && !matches!(prev, "{" | "}" | ";") => Want::Name { first: false },
                Block::Body => Want::Name { first: new_line || matches!(prev, "{" | "}" | ";" | "=>" | "else") },
                block => Want::Start(block),
            },
        };
        Spot { want, range, typed }
    }

    /// Is this `:` the one of `var x: num`, or of a parameter?
    fn is_annotation(&self, colon: usize) -> bool {
        let Some(name) = colon.checked_sub(1) else { return false };
        if name > 0 && matches!(self.word(name - 1), "var" | "let" | "prop") {
            return true;
        }
        // `fn f(a: num, b: ...`
        let mut j = name;
        while j > 0 {
            match self.word(j) {
                "(" => return j > 1 && matches!(self.word(j - 2), "fn" | "on"),
                ")" | "{" | "}" | ";" => return false,
                _ => j -= 1,
            }
        }
        false
    }

    /// Which kind of name goes in a text, from where it is written.
    fn text_kind(&self, k: usize) -> String {
        let kind = |ty: &str, in_list: bool| -> String {
            let ty = if in_list { api::inside(ty).1 } else { ty };
            ty.split('|').map(api::inside).find(|t| t.0 == "text" && !t.1.is_empty()).map(|t| t.1.to_string()).unwrap_or_default()
        };
        let Some(before) = k.checked_sub(1) else { return String::new() };
        match self.word(before) {
            "use" => return "script".into(),
            "==" | "!=" | "=" => return kind(&self.type_before(before), false),
            _ => {}
        }
        let Some((name, arg, in_list)) = self.call_around(before) else { return String::new() };
        match self.called(name) {
            Some(Called::Engine(i)) => {
                let params = i.params.as_deref().unwrap_or_default();
                params.get(arg).map(|p| kind(p.ty, in_list)).unwrap_or_default()
            }
            _ => String::new(),
        }
    }

    /// What fits there, the best first. `texts` gives the project's names of a kind.
    pub fn choices(&self, spot: &Spot, texts: &mut dyn FnMut(&str) -> Vec<Named>) -> Vec<Choice> {
        let mut out: Vec<Choice> = vec![];
        let own = |out: &mut Vec<Choice>| {
            for (file, d) in self.seen_from(spot.range.start) {
                out.push(Choice::of_decl(d, &self.type_of(file, d), file));
            }
        };
        let words = |out: &mut Vec<Choice>, which: &dyn Fn(&str) -> bool| {
            out.extend(api::group("words").iter().filter(|i| which(i.name)).map(Choice::of_word));
        };
        match &spot.want {
            Want::Nothing => {}
            Want::Member(ty) => match group_of(ty) {
                "" if ty.is_empty() || ty == "any" => {
                    // it could be anything: everything, with what has it
                    for of in ["entity", "vec3", "list", "map", "text", "hit"] {
                        out.extend(api::group(of).iter().map(|i| Choice::of_item(i, of)));
                    }
                }
                of => {
                    out.extend(api::group(of).iter().map(|i| Choice::of_item(i, "")));
                    if of == "global" {
                        // what the scripts of the project keep there
                        out.extend(texts("global").into_iter().map(|(name, file)| Choice {
                            icon: Icon::Value,
                            kind: file.rsplit('/').next().unwrap_or_default().to_string(),
                            title: format!("global.{name}"),
                            help: String::new(),
                            insert: name.clone(),
                            back: 0,
                            name,
                        }));
                    }
                }
            },
            Want::Name { first } => {
                own(&mut out);
                let expression = |w: &str| {
                    !matches!(w, "script" | "use" | "prop" | "on" | "fn" | "state")
                        && (*first || !matches!(w, "var" | "let" | "goto" | "if" | "while" | "for" | "match" | "return" | "break" | "continue"))
                        && (!*first || !matches!(w, "and" | "or" | "in" | "true" | "false" | "nil"))
                };
                words(&mut out, &expression);
                out.extend(api::group("functions").iter().map(|i| Choice::of_item(i, "")));
            }
            Want::Start(block) => words(&mut out, &|w| match block {
                Block::File => matches!(w, "script" | "use"),
                Block::State => w == "on",
                _ => matches!(w, "prop" | "var" | "on" | "fn" | "state"),
            }),
            Want::Event => self.event_choices(spot, texts, &mut out),
            Want::State => {
                out.extend(self.decls.iter().filter(|d| d.what == What::State).map(|d| Choice::of_decl(d, "", None)));
            }
            Want::Type => {
                out.extend(TYPES.iter().map(|t| Choice {
                    name: t.to_string(),
                    icon: Icon::Word,
                    kind: String::new(),
                    title: t.to_string(),
                    help: String::new(),
                    insert: t.to_string(),
                    back: 0,
                }));
            }
            Want::Text(kind) => {
                if !kind.is_empty() {
                    let mine = |d: &&Decl| kind == "event" && d.what == What::Event || kind == "state" && d.what == What::State;
                    let own = self.decls.iter().filter(mine).map(|d| (d.name.clone(), title_of(d, "")));
                    out.extend(own.chain(texts(kind)).map(|(name, what)| Choice {
                        icon: Icon::Text,
                        kind: String::new(),
                        title: name.clone(),
                        help: what,
                        insert: name.clone(),
                        back: 0,
                        name,
                    }));
                }
            }
        }
        // what is already there needs no parentheses
        if self.src()[spot.range.end..].trim_start_matches(' ').starts_with('(') {
            for c in out.iter_mut().filter(|c| c.icon == Icon::Call) {
                c.insert = c.name.clone();
                c.back = 0;
            }
        }
        let mut scored: Vec<(u32, Choice)> = out.into_iter().filter_map(|c| score(&c.name, &spot.typed).map(|s| (s, c))).collect();
        scored.sort_by_key(|c| c.0);
        let mut names = std::collections::HashSet::new();
        scored.retain(|(_, c)| names.insert((c.name.clone(), matches!(spot.want, Want::Member(_)).then(|| c.kind.clone()))));
        scored.into_iter().map(|c| c.1).collect()
    }

    fn event_choices(&self, spot: &Spot, texts: &mut dyn FnMut(&str) -> Vec<Named>, out: &mut Vec<Choice>) {
        let line_start = self.src()[..spot.range.start].rfind('\n').map_or(0, |n| n + 1);
        let indent: String = self.src()[line_start..].chars().take_while(|c| matches!(c, ' ' | '\t')).collect();
        let rest = self.src()[spot.range.end..].split('\n').next().unwrap_or("").trim();
        let in_state = self.block(spot.range.start) == Block::State;
        let body = |name: &str, params: &str| -> (String, usize) {
            // the whole of it when nothing comes after
            if !rest.is_empty() && rest != "}" {
                return (name.to_string(), 0);
            }
            let end = format!("\n{indent}}}");
            (format!("{name}({params}) {{\n{indent}    {end}"), end.len())
        };
        for i in api::group("events").iter().filter(|i| in_state || !matches!(i.name, "enter" | "exit")) {
            let params: Vec<&str> = i.params.iter().flatten().map(|p| p.name).collect();
            let (insert, back) = body(i.name, &params.join(", "));
            out.push(Choice { icon: Icon::Event, kind: String::new(), title: format!("on {}", i.signature()), insert, back, ..Choice::of_item(i, "") });
        }
        if in_state {
            out.sort_by_key(|c| !matches!(c.name.as_str(), "enter" | "exit"));
        }
        for (name, what) in texts("event") {
            let (insert, back) = body(&name, "");
            out.push(Choice { title: format!("on {name}()"), help: what, icon: Icon::Event, kind: String::new(), insert, back, name });
        }
    }

    /// The call the cursor is inside the parentheses of.
    pub fn call_help(&self, cursor: usize) -> Option<CallHelp> {
        if self.in_comment(cursor) {
            return None;
        }
        let k = self.before(cursor)?;
        let (name, now, _) = self.call_around(k)?;
        let (params, gives, help, more) = match self.called(name)? {
            Called::Engine(i) => {
                let params = i.params.iter().flatten().map(|p| p.written()).chain(i.more.then(|| "...".to_string())).collect::<Vec<_>>();
                (params, i.ty.to_string(), i.help().to_string(), i.more)
            }
            Called::Own(file, d) => {
                let params = d.params.iter().map(|(n, t)| if t.is_empty() { n.clone() } else { format!("{n}: {t}") }).collect();
                (params, self.type_of(file, d), d.help.clone(), false)
            }
        };
        let now = if more { now.min(params.len() - 1) } else { now };
        Some(CallHelp { name: self.word(name).to_string(), params, now, gives: api::plain(&gives), help })
    }

    /// The name at a place, by the number of its piece.
    fn name_at(&self, at: usize) -> Option<usize> {
        let k = self.before(at + 1)?;
        // (right after a name is still on it)
        let is = |k: &usize| self.token(*k).is_some_and(|t| at <= t.end && matches!(t.kind, Kind::Word | Kind::Text));
        [Some(k), k.checked_sub(1)].into_iter().flatten().find(is).filter(|_| !self.in_comment(at))
    }

    /// What to say about the name at a place.
    pub fn explain(&self, at: usize) -> Option<Note> {
        let k = self.name_at(at)?;
        if self.token(k)?.kind == Kind::Text {
            return None;
        }
        let word = self.word(k);
        let prev = k.checked_sub(1).map_or("", |b| self.word(b));
        let of_item = |i: &Item| Note { title: i.signature(), help: i.help().to_string() };
        let of_decl = |(file, d): (Option<&str>, &Decl)| {
            let from = file.map(|f| format!("{f}, ")).unwrap_or_default();
            let line = tr!("{from}line {}", "{from}linha {}", d.line);
            Note { title: title_of(d, &self.type_of(file, d)), help: if d.help.is_empty() { line } else { format!("{}\n{line}", d.help) } }
        };
        if prev == "." {
            let ty = self.type_before(k - 1);
            return api::group(group_of(&ty)).iter().find(|i| i.name == word).map(of_item);
        }
        match prev {
            "on" => {
                let known = api::method("events", word);
                return known.map(|i| Note { title: format!("on {}", i.signature()), help: i.help().to_string() }).or_else(|| self.declared(What::Event, word).map(of_decl));
            }
            "goto" | "state" => return self.declared(What::State, word).map(of_decl),
            _ => {}
        }
        let own = self.find(word, self.token(k)?.start).or_else(|| self.decls.iter().find(|d| d.at == self.token(k).map_or(0, |t| t.start)).map(|d| (None, d)));
        own.map(of_decl).or_else(|| {
            let called = self.word(k + 1) == "(" && !self.new_line(k + 1);
            let word = api::group("words").iter().find(|i| i.name == word);
            called.then(|| api::function(self.word(k))).flatten().or(word).map(of_item)
        })
    }

    /// Where the name at a place was declared. `events`: the files of the project that have an
    /// event, for the ones that are only sent from here.
    pub fn definition(&self, at: usize, events: &mut dyn FnMut(&str) -> Option<Place>) -> Option<Place> {
        let k = self.name_at(at)?;
        let t = self.token(k)?;
        let prev = k.checked_sub(1).map_or("", |b| self.word(b));
        let place = |(file, d): (Option<&str>, &Decl)| Place { file: file.map(str::to_string), at: d.at };
        if t.kind == Kind::Text {
            let text = self.word(k).trim_matches('"').to_string();
            return match self.text_kind(k).as_str() {
                "script" => Some(Place { file: Some(text), at: 0 }),
                "event" => self.declared(What::Event, &text).map(place).or_else(|| events(&text)),
                _ => None,
            };
        }
        match prev {
            "." => None,
            "goto" => self.declared(What::State, self.word(k)).map(place),
            _ => self.find(self.word(k), t.start).map(place),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const UTIL: &str = "script Util {\n // Half of it\n fn half(x: num) -> num { return x / 2 }\n on tick() {}\n}";

    /// A script with the cursor at the `|`.
    fn at(src: &str) -> (Outline, usize) {
        let cursor = src.find('|').unwrap();
        let read = &mut |f: &str| (f == "scripts/util.cryo").then(|| UTIL.to_string());
        (Outline::with_files(&src.replacen('|', "", 1), read), cursor)
    }

    fn body(code: &str) -> String {
        format!("use \"scripts/util.cryo\"\nscript A {{\n    prop speed: num = 5\n    // Who it follows\n    var target = scene.find(\"x\")\n    fn heal(amount: num, who) {{ }}\n    on update(dt) {{\n        let dir = target.position - self.position\n        {code}\n    }}\n    state idle {{ }}\n    state chase {{ }}\n}}")
    }

    fn list(src: &str) -> Vec<Choice> {
        let (o, cursor) = at(src);
        let texts = &mut |kind: &str| match kind {
            "key" => vec![("space".to_string(), "Space".to_string()), ("shift".into(), String::new())],
            "event" => vec![("won".to_string(), "Gate.cryo".to_string())],
            "script" => vec![("scripts/util.cryo".to_string(), String::new())],
            _ => vec![],
        };
        o.choices(&o.spot(cursor), texts)
    }

    fn names(src: &str) -> Vec<String> {
        list(src).into_iter().map(|c| c.name).collect()
    }

    #[test]
    fn self_and_a_dot_list_the_members_with_their_help() {
        let all = list(&body("self.|"));
        assert_eq!(all.len(), api::group("entity").len());
        assert_eq!((all[0].name.as_str(), all[0].kind.as_str()), ("position", "vec3"));
        assert_eq!(all[0].help, "Where it is, measured from its parent");
        assert!(all.iter().all(|c| !c.help.is_empty() && !c.title.is_empty()));
        crate::i18n::set_lang(crate::i18n::Lang::Pt);
        assert_eq!(list(&body("self.|"))[0].help, "Onde está, medido a partir do pai");
        crate::i18n::set_lang(crate::i18n::Lang::En);
        // the same in the middle of anything, and of what other things are
        for (code, first) in [
            ("if self.pos|", "position"),
            ("foo(1, target.gr|", "grounded"),
            ("log(f\"at {self.posi|", "position"),
            ("dir.norm|", "normalized"),
            ("scene.sp|", "spawn"),
            ("scene.spwnp|", "spawn_prefab"),
            ("for e in scene.all() { e.chi|", "child"),
            ("input.|", "down"),
            ("self.position.|.x", "x"),
        ] {
            assert_eq!(names(&body(code)).first().map(String::as_str), Some(first), "{code}");
        }
        assert!(names(&body("global.|")).is_empty());
        // not known: all of them, saying what has each
        let any = list(&body("let q = heal(1, 2)\n q.|"));
        assert!(any.iter().any(|c| c.name == "position" && c.kind == "entity") && any.iter().any(|c| c.name == "len" && c.kind == "list") && any.iter().any(|c| c.name == "len" && c.kind == "text"));
    }

    #[test]
    fn names_fit_where_they_are_written() {
        assert_eq!(names(&body("|"))[..7], ["dir", "dt", "speed", "target", "heal", "half", "var"]);
        assert_eq!(names(&body("let a = |"))[..6], ["dir", "dt", "speed", "target", "heal", "half"]);
        assert!(names(&body("re|")).contains(&"return".into()) && !names(&body("let a = re|")).contains(&"return".into()));
        assert_eq!(names(&body("let a = cla|")), ["clamp"]);
        assert_eq!(names(&body("goto |")), ["idle", "chase"]);
        assert_eq!(names(&body("let a: v|"))[0], "vec3");
        for nothing in ["let |", "for |", "// self.|", "/* self.| */", "let a = 1|", "log(f\"hp| {dt}\")", "log(\"any |\")"] {
            assert_eq!(names(&body(nothing)), Vec::<String>::new(), "{nothing}");
        }
        assert_eq!(names("|"), ["script", "use"]);
        assert_eq!(names("script A {\n    |\n}"), ["prop", "var", "fn", "on", "state"]);
        assert_eq!(names("script A {\n    fn f(a: |\n}").len(), TYPES.len());
        assert_eq!(names("script A {\n    fn f(a) -> |\n}").len(), TYPES.len());
        assert_eq!(names("script A {\n    var a = 1\n    var b = |\n}")[0], "a");
        assert_eq!(names("script A {\n state s {\n  |\n }\n}"), ["on"]);
    }

    #[test]
    fn what_is_written_when_it_is_chosen() {
        let first = |src: &str| {
            let c = list(src).remove(0);
            (c.insert, c.back)
        };
        assert_eq!(first(&body("self.des|")), ("destroy()".into(), 0));
        assert_eq!(first(&body("self.trans|")), ("translate()".into(), 1));
        assert_eq!(first(&body("self.trans|(vec3())")), ("translate".into(), 0));
        assert_eq!(first(&body("hea|")), ("heal()".into(), 1));
        assert_eq!(first(&body("self.velo|")), ("velocity".into(), 0));
        // an event comes with its parameters and a place to write in
        assert_eq!(first("script A {\n    on upd|\n}"), ("update(dt) {\n        \n    }".into(), 6));
        assert_eq!(first("script A {\n    on upd|(dt) {\n    }\n}"), ("update".into(), 0));
        assert_eq!(names("script A {\n state s {\n  on |\n }\n}")[..2], ["enter", "exit"]);
        let events = names("script A {\n on |\n}");
        assert!(events.contains(&"won".into()) && !events.contains(&"enter".into()), "events of other scripts too");
    }

    #[test]
    fn texts_are_completed_by_what_goes_in_them() {
        let kind = |code: &str| {
            let (o, cursor) = at(&body(code));
            match o.spot(cursor).want {
                Want::Text(k) => k,
                w => panic!("{code}: {w:?}"),
            }
        };
        for (code, k) in [
            ("input.down(\"|\")", "key"),
            ("input.down(\"sp|", "key"),
            ("audio.play_at(\"|\", self.position)", "sound"),
            ("scene.spawn(\"|\")", "shape"),
            ("self.add_physics(\"dynamic\", \"|\")", "collider"),
            ("emit(\"|\")", "event"),
            ("after(1, \"|\")", "event"),
            ("qte.sequence([\"e\", \"|\"], 2)", "key"),
            ("if self.tag == \"|\" { }", "tag"),
            ("self.tag = \"|\"", "tag"),
            ("log(\"|\")", ""),
            ("heal(\"|\")", ""),
        ] {
            assert_eq!(kind(code), k, "{code}");
        }
        let keys = list(&body("input.down(\"s|x\")"));
        assert_eq!(keys.iter().map(|c| c.name.as_str()).collect::<Vec<_>>(), ["space", "shift"]);
        let (o, cursor) = at(&body("input.down(\"s|x\")"));
        assert_eq!(&o.src()[o.spot(cursor).range], "sx", "the whole of what was there is replaced");
        assert_eq!(names("use \"|\"\nscript A { }"), ["scripts/util.cryo"]);
        let events = names(&body("emit(\"|\")"));
        assert!(events.contains(&"update".into()) && events.contains(&"won".into()));
        let (o, cursor) = at("script A {\n on key_down(key) {\n  if key == \"|\" { }\n }\n}");
        assert_eq!(o.spot(cursor).want, Want::Text("key".into()), "the key an event gives");
    }

    #[test]
    fn the_call_being_written_is_shown() {
        let help = |code: &str| {
            let (o, cursor) = at(&body(code));
            o.call_help(cursor)
        };
        let h = help("scene.raycast(self.position, |").unwrap();
        assert_eq!((h.name.as_str(), h.now, h.params[1].as_str()), ("raycast", 1, "direction: vec3"));
        assert_eq!(h.params[3], "ignore?: entity|nil");
        let h = help("let a = clamp(half(|), 1, 2)").unwrap();
        assert_eq!((h.name.as_str(), h.now, h.gives.as_str(), h.help.as_str()), ("half", 0, "num", "Half of it"));
        let h = help("let a = clamp(half(1), 1, |2)").unwrap();
        assert_eq!((h.name.as_str(), h.now), ("clamp", 2));
        assert_eq!(help("log(1, 2, 3|").unwrap().now, 0, "takes any number of them");
        assert_eq!(help("heal(1, self|").unwrap().params, ["amount: num", "who"]);
        for no in ["|", "if (1 + |) > 2 { }", "let a = (1 + |", "let a = [1, |", "foo.bar(|"] {
            assert_eq!(help(no), None, "{no}");
        }
    }

    /// Wherever the cursor is, and whatever is written so far.
    #[test]
    fn nothing_written_stops_the_editor() {
        let whole = body("for e in scene.all() { if e.tag == \"é\" { log(f\"{e.name} at {e.position..x}\", vec3(1).) } }\n /* é */ // é");
        let ask = |o: &Outline, c: usize| {
            let spot = o.spot(c);
            assert!(spot.range.start <= c && c <= spot.range.end && o.src().get(spot.range.clone()).is_some(), "{spot:?}");
            for choice in o.choices(&spot, &mut |k| vec![(k.to_string(), String::new())]) {
                assert!(choice.back <= choice.insert.len());
            }
            (o.call_help(c), o.explain(c), o.definition(c, &mut |_| None));
        };
        let o = Outline::new(&whole);
        for (n, _) in whole.char_indices() {
            ask(&o, n);
            ask(&Outline::new(&whole[..n]), n);
        }
        ask(&o, whole.len());
        ask(&Outline::new(""), 0);
    }

    #[test]
    fn names_are_explained_and_found() {
        let note = |code: &str| {
            let (o, cursor) = at(&body(code));
            o.explain(cursor)
        };
        let n = note("self.posi|tion.x = 1").unwrap();
        assert_eq!((n.title.as_str(), n.help.as_str()), ("position: vec3", "Where it is, measured from its parent"));
        assert_eq!(note("tar|get").unwrap(), Note { title: "var target: entity".into(), help: "Who it follows\nline 5".into() });
        assert_eq!(note("half(|)"), None);
        assert_eq!(note("ha|lf(1)").unwrap(), Note { title: "fn half(x: num): num".into(), help: "Half of it\nscripts/util.cryo, line 3".into() });
        assert_eq!(note("let z| = dir").unwrap().title, "z: vec3");
        assert_eq!(note("ra|ndom()").unwrap().title, "random(low?: num, high?: num): num");
        assert!(note("in|put.down(\"a\")").unwrap().help.contains("Keyboard"));
        assert_eq!(note("wh|at"), None);

        let place = |code: &str| {
            let src = body(code);
            let (o, cursor) = at(&src);
            let p = o.definition(cursor, &mut |e| (e == "won").then(|| Place { file: Some("scripts/Gate.cryo".into()), at: 7 }))?;
            let line = p.file.is_none().then(|| o.line_of(p.at)).unwrap_or(p.at);
            Some((p.file, line))
        };
        assert_eq!(place("tar|get"), Some((None, 5)));
        assert_eq!(place("log(d|ir)"), Some((None, 8)));
        assert_eq!(place("goto cha|se"), Some((None, 12)));
        assert_eq!(place("half|(1)"), Some((Some("scripts/util.cryo".into()), UTIL.find("half").unwrap())));
        assert_eq!(place("emit(\"up|date\")"), Some((None, 7)));
        assert_eq!(place("emit(\"ti|ck\")"), Some((Some("scripts/util.cryo".into()), UTIL.find("tick").unwrap())));
        assert_eq!(place("emit(\"wo|n\")"), Some((Some("scripts/Gate.cryo".into()), 7)));
        assert_eq!(place("self.posi|tion"), None);
        let (o, cursor) = at("use \"scri|pts/util.cryo\"\nscript A { }");
        assert_eq!(o.definition(cursor, &mut |_| None), Some(Place { file: Some("scripts/util.cryo".into()), at: 0 }));
    }
}
