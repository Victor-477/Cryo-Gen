//! What scripts can use: names, parameters, types and help in two languages, read from `api.txt`.
//! The script editor completes, explains and checks names with it, and the game explains wrong
//! calls with it.

use cryo_lang::{Ask, Asked, CryoError, Script, Value};
use std::sync::OnceLock;

#[derive(Debug)]
pub struct Param {
    pub name: &'static str,
    pub ty: &'static str,
    pub optional: bool,
}

#[derive(Debug)]
pub struct Item {
    pub name: &'static str,
    /// `None`: not something to call.
    pub params: Option<Vec<Param>>,
    /// Takes any number of values after those.
    pub more: bool,
    /// Of the member or of the result ("" for none).
    pub ty: &'static str,
    pub read_only: bool,
    en: &'static str,
    pt: &'static str,
}

impl Param {
    /// `ignore?: entity`
    pub fn written(&self) -> String {
        format!("{}{}: {}", self.name, if self.optional { "?" } else { "" }, plain(self.ty))
    }
}

impl Item {
    pub fn help(&self) -> &'static str {
        if crate::i18n::lang() == crate::i18n::Lang::Pt { self.pt } else { self.en }
    }

    /// `(from: vec3, distance: num, ignore?: entity)`
    pub fn arguments(&self) -> String {
        let mut list: Vec<String> = self.params.iter().flatten().map(Param::written).collect();
        if self.more {
            list.push("...".into());
        }
        format!("({})", list.join(", "))
    }

    /// `raycast(from: vec3, distance: num): hit` or `position: vec3`
    pub fn signature(&self) -> String {
        let mut s = self.name.to_string();
        if self.params.is_some() {
            s += &self.arguments();
        }
        if !self.ty.is_empty() {
            s = format!("{s}: {}", plain(self.ty));
        }
        s
    }

    pub fn is_call(&self) -> bool {
        self.params.is_some()
    }
}

/// A type without what is said about it: `text<key>` is `text`, `list<entity>` stays.
pub fn plain(ty: &str) -> String {
    ty.split('|')
        .map(|t| match inside(t) {
            ("text", _) => "text".to_string(),
            ("list", item) if !item.is_empty() => format!("list<{}>", plain(item)),
            _ => t.to_string(),
        })
        .collect::<Vec<_>>()
        .join("|")
}

/// `text<key>` is `text` of `key`, `list<entity>` a `list` of `entity`.
pub fn inside(ty: &str) -> (&str, &str) {
    match ty.split_once('<') {
        Some((of, what)) => (of, what.strip_suffix('>').unwrap_or(what)),
        None => (ty, ""),
    }
}

pub struct Group {
    pub name: &'static str,
    pub items: Vec<Item>,
}

pub fn parse(text: &'static str) -> Vec<Group> {
    let mut groups: Vec<Group> = vec![];
    for line in text.lines().map(str::trim).filter(|l| !l.is_empty() && !l.starts_with('#')) {
        if let Some(name) = line.strip_prefix('[').and_then(|l| l.strip_suffix(']')) {
            groups.push(Group { name, items: vec![] });
            continue;
        }
        let mut cols = line.split(" | ");
        let (what, en, pt) = (cols.next().unwrap_or(""), cols.next().unwrap_or(""), cols.next().unwrap_or(""));
        let (what, read_only) = match what.strip_suffix(", read-only") {
            Some(w) => (w, true),
            None => (what, false),
        };
        let item = match what.split_once('(') {
            Some((name, rest)) => {
                let (args, after) = rest.rsplit_once(')').unwrap_or((rest, ""));
                let args: Vec<&str> = args.split(", ").filter(|a| !a.is_empty()).collect();
                let params = args
                    .iter()
                    .filter(|a| **a != "...")
                    .map(|a| {
                        let (name, ty) = a.split_once(": ").unwrap_or((a, "any"));
                        Param { name: name.trim_end_matches('?'), ty, optional: name.ends_with('?') }
                    })
                    .collect();
                Item { name, params: Some(params), more: args.contains(&"..."), ty: after.trim_start_matches(": "), read_only, en, pt }
            }
            None => {
                let (name, ty) = what.split_once(": ").unwrap_or((what, ""));
                Item { name, params: None, more: false, ty, read_only, en, pt }
            }
        };
        if let Some(g) = groups.last_mut() {
            g.items.push(item);
        }
    }
    groups
}

pub fn groups() -> &'static [Group] {
    static TABLE: OnceLock<Vec<Group>> = OnceLock::new();
    TABLE.get_or_init(|| parse(include_str!("api.txt")))
}

/// What a kind of value has (`entity`, `vec3`, `input`...), or `functions`, `events`, `words`.
pub fn group(name: &str) -> &'static [Item] {
    groups().iter().find(|g| g.name == name).map(|g| &g.items[..]).unwrap_or(&[])
}

/// Is it one of the objects every script sees: `input`, `scene`...?
pub fn is_object(name: &str) -> bool {
    !matches!(name, "entity" | "hit" | "item" | "vec3" | "list" | "map" | "text" | "functions" | "events" | "words")
        && groups().iter().any(|g| g.name == name)
}

/// What an object of a script is: `input2`, which is what the second player does, is an `input`.
pub fn kind(object: &str) -> &str {
    if object.starts_with("input") { "input" } else { object }
}

/// What is read: `self.position`.
pub fn member(of: &str, name: &str) -> Option<&'static Item> {
    group(of).iter().find(|i| i.name == name && !i.is_call())
}

/// What is called: `self.destroy()`.
pub fn method(of: &str, name: &str) -> Option<&'static Item> {
    group(of).iter().find(|i| i.name == name && i.is_call())
}

pub fn function(name: &str) -> Option<&'static Item> {
    method("functions", name)
}

/// How many letters to change, add, take out or swap with the next to go from one word to another.
fn changes(a: &str, b: &str) -> usize {
    let (a, b): (Vec<char>, Vec<char>) = (a.chars().collect(), b.chars().collect());
    let mut t = vec![vec![0; b.len() + 1]; a.len() + 1];
    for i in 0..=a.len() {
        for j in 0..=b.len() {
            if i == 0 || j == 0 {
                t[i][j] = i + j;
                continue;
            }
            let same = a[i - 1] == b[j - 1];
            t[i][j] = (t[i - 1][j - 1] + usize::from(!same)).min(t[i - 1][j] + 1).min(t[i][j - 1] + 1);
            if i > 1 && j > 1 && a[i - 1] == b[j - 2] && a[i - 2] == b[j - 1] {
                t[i][j] = t[i][j].min(t[i - 2][j - 2] + 1);
            }
        }
    }
    t[a.len()][b.len()]
}

/// The name that was probably meant: ` (did you mean `position`?)`, or nothing.
pub fn did_you_mean<'a>(name: &str, names: impl IntoIterator<Item = &'a str>) -> String {
    let most = (name.chars().count() / 3).clamp(1, 3);
    let lower = name.to_lowercase();
    let best = names.into_iter().map(|n| (changes(&lower, &n.to_lowercase()), n)).min();
    match best {
        Some((n, best)) if n <= most && best != name => tr!(" (did you mean `{best}`?)", " (você quis dizer `{best}`?)"),
        _ => String::new(),
    }
}

/// `entity` has no `positon` (did you mean `position`?)
pub fn no_member(of: &str, name: &str) -> String {
    let of = kind(of);
    let maybe = did_you_mean(name, group(of).iter().map(|i| i.name));
    match (method(of, name), of) {
        (Some(m), _) => {
            let call = m.name.to_string() + &m.arguments();
            tr!("`{name}` is called with parentheses: `{call}`", "`{name}` é chamado com parênteses: `{call}`")
        }
        (None, "entity") => tr!("an object has no `{name}`{maybe}", "um objeto não tem `{name}`{maybe}"),
        _ => tr!("`{of}` has no `{name}`{maybe}", "`{of}` não tem `{name}`{maybe}"),
    }
}

/// `scene` has no method `fnd` (did you mean `find`?)
pub fn no_method(of: &str, name: &str) -> String {
    let of = kind(of);
    let maybe = did_you_mean(name, group(of).iter().filter(|i| i.is_call()).map(|i| i.name));
    match (member(of, name), of) {
        (Some(_), _) => tr!("`{name}` is a value: write it without parentheses", "`{name}` é um valor: escreva sem parênteses"),
        (None, "functions") => tr!("there is no function `{name}`{maybe}", "não existe a função `{name}`{maybe}"),
        (None, "entity") => tr!("an object has no method `{name}`{maybe}", "um objeto não tem o método `{name}`{maybe}"),
        _ => tr!("`{of}` has no method `{name}`{maybe}", "`{of}` não tem o método `{name}`{maybe}"),
    }
}

/// Why the engine did not take a call: there is no such method, or not with these values.
/// `of`: `functions` for the ones that are called alone.
pub fn wrong_call(of: &str, name: &str, args: &[Value]) -> String {
    let of = kind(of);
    let Some(m) = method(of, name) else { return no_method(of, name) };
    let full = if matches!(of, "functions" | "entity") { name.to_string() } else { format!("{of}.{name}") };
    let wanted = m.arguments();
    let given: Vec<&str> = args.iter().map(|a| a.type_name()).collect();
    let given = given.join(", ");
    tr!("`{full}` expects {wanted}, not ({given})", "`{full}` espera {wanted}, não ({given})")
}

/// How many values a call takes, at least and at most.
fn counts(i: &Item) -> (usize, usize) {
    let all = i.params.as_ref().map(|p| p.len()).unwrap_or(0);
    let needed = i.params.iter().flatten().filter(|p| !p.optional).count();
    (needed, if i.more { usize::MAX } else { all })
}

/// What is wrong with something a script asks of the engine, if it is certain.
fn check(a: &Asked) -> Option<String> {
    let name = &*a.name;
    let of = if name == "self" { "entity" } else { name };
    if name != "self" && !matches!(a.what, Ask::Value | Ask::Call(_)) && (!is_object(name) || name == "global") {
        return None;
    }
    let wrong_count = |i: &Item, given: usize| {
        let (least, most) = counts(i);
        (given < least || given > most).then(|| {
            let full = if matches!(a.what, Ask::Call(_)) { name.to_string() } else { format!("{name}.{}", i.name) };
            let wanted = i.arguments();
            tr!("`{full}` expects {wanted}, not {given} value(s)", "`{full}` espera {wanted}, não {given} valor(es)")
        })
    };
    match &a.what {
        Ask::Value => {
            let known = name == "self" || is_object(name);
            let maybe = did_you_mean(name, groups().iter().map(|g| g.name).filter(|g| is_object(g)).chain(["self"]));
            (!known).then(|| tr!("`{name}` was not declared{maybe}", "`{name}` não foi declarado{maybe}"))
        }
        Ask::Call(given) => match function(name) {
            Some(i) => wrong_count(i, *given),
            None => Some(no_method("functions", name)),
        },
        Ask::Member(m) => member(of, m).is_none().then(|| no_member(of, m)),
        Ask::Change(m) => match member(of, m) {
            None => Some(no_member(of, m)),
            Some(i) => i.read_only.then(|| tr!("`{m}` can be read, not changed", "`{m}` pode ser lido, não mudado")),
        },
        Ask::Method(m, given) => match method(of, m) {
            Some(i) => wrong_count(i, *given),
            None => Some(no_method(of, m)),
        },
    }
}

/// What will certainly fail in a script if the game gets there.
pub fn mistakes(script: &Script) -> Vec<CryoError> {
    let mut all = cryo_lang::validate(script);
    all.extend(cryo_lang::asked(script).iter().filter_map(|a| {
        check(a).map(|message| CryoError { line: a.line, message, file: a.file.clone() })
    }));
    all.sort_by_key(|e| (e.file.clone(), e.line));
    all.dedup();
    all
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn mistakes_are_found_while_typing() {
        let wrong = |body: &str| -> Vec<String> {
            mistakes(&cryo_lang::parse(&format!("script T {{\n on update(dt) {{ {body} }}\n}}")).unwrap()).iter().map(|e| e.message.clone()).collect()
        };
        for fine in [
            "self.position.x += input.axis(\"horizontal\") * dt",
            "let e = scene.find(\"A\")\n if e != nil { e.anything = 1; e.whatever() }",
            "global.score = 1; log(global.score, \"a\", 3); global.list.push(2)",
            "emit(\"x\"); emit(\"x\", 1, 2, 3); after(1, \"x\", self)",
            "let input = [1]; input.push(2)",
            "fx.burst(self.position, \"fire\", 10, nil, vec3(0, 1, 0))",
        ] {
            assert_eq!(wrong(fine), Vec::<String>::new(), "{fine}");
        }
        assert_eq!(wrong("scnee.find(\"A\")"), ["`scnee` was not declared (did you mean `scene`?)"]);
        assert_eq!(wrong("self.positon = vec3()"), ["an object has no `positon` (did you mean `position`?)"]);
        assert_eq!(wrong("self.grounded = true"), ["`grounded` can be read, not changed"]);
        assert_eq!(wrong("self.destory()"), ["an object has no method `destory` (did you mean `destroy`?)"]);
        assert_eq!(wrong("let a = self.destroy"), ["`destroy` is called with parentheses: `destroy()`"]);
        assert_eq!(wrong("input.down()"), ["`input.down` expects (key: text), not 0 value(s)"]);
        assert_eq!(wrong("banner(\"a\")"), ["`banner` expects (text: text, seconds: num), not 1 value(s)"]);
        assert_eq!(wrong("clmp(1, 2, 3)"), ["there is no function `clmp` (did you mean `clamp`?)"]);
        assert_eq!(wrong("time.total = 1"), ["`total` can be read, not changed"]);
        assert_eq!(wrong("let a = PI * TAU * E; let b = vec3(1, 2, 3); let c = min(1)").len(), 1);
    }

    /// The scripts that come with the engine, each with the ones of its game.
    #[test]
    fn the_scripts_of_the_examples_have_no_mistakes() {
        let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("template");
        let mut seen = 0;
        for dir in ["", "scripts", "ashen_scripts", "outpost_scripts"] {
            for f in std::fs::read_dir(root.join(dir)).unwrap().flatten() {
                let path = f.path();
                if path.extension().is_none_or(|e| e != "cryo") {
                    continue;
                }
                let name = path.file_name().unwrap().to_string_lossy().to_string();
                let read = |file: &str| std::fs::read_to_string(root.join(dir).join(file.trim_start_matches("scripts/"))).map_err(|e| e.to_string());
                let script = cryo_lang::load(&name, &mut { read }).unwrap_or_else(|e| panic!("{dir}/{name}: {e}"));
                let wrong: Vec<String> = mistakes(&script).iter().map(|e| e.to_string()).collect();
                assert!(wrong.is_empty(), "{dir}/{name}: {wrong:?}");
                seen += 1;
            }
        }
        assert!(seen > 30, "{seen}");
    }

    /// The pieces of Cryo in a page of the documentation, without their marks.
    fn code_in(page: &str) -> Vec<String> {
        let text = std::fs::read_to_string(std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../..").join(page)).unwrap().replace('\r', "");
        let (open, close) = if page.ends_with(".html") { ("<pre><code>", "</code></pre>") } else { ("```cryo\n", "```") };
        let plain = |t: &str| {
            let out: String = t.split('<').enumerate().map(|(i, p)| if i == 0 { p } else { p.split_once('>').unwrap().1 }).collect();
            out.replace("&lt;", "<").replace("&gt;", ">").replace("&amp;", "&")
        };
        let blocks = text.split(open).skip(1).map(|b| b.split(close).next().unwrap());
        // (settings, tables and commands of the terminal are not Cryo)
        blocks.map(|b| if page.ends_with(".html") { plain(b) } else { b.to_string() }).filter(|b| !b.contains(" # ") && !b.starts_with("{ \"")).collect()
    }

    /// Scripts in the documentation run, and its loose pieces use only what exists.
    #[test]
    fn the_code_in_the_documentation_is_right() {
        let mut whole = 0;
        // what the pieces take from the script they would be in
        let own = ["other", "score", "lives", "my_colour", "head", "yaw", "pitch", "sensitivity", "speed", "model", "hero", "lever", "health", "max_health", "damage"];
        let own = own.map(|n| format!("var {n}: any = nil\n")).concat() + "fn respawn() { }\n";
        for block in ["docs/index.html", "README.md"].iter().flat_map(|p| code_in(p)) {
            let block = block.replace("{ ... }", "{ }");
            if !block.lines().any(|l| l.starts_with("script ")) {
                // events and states stay as they are; what is loose goes in an event
                let (mut top, mut loose, mut inside) = (String::new(), String::new(), false);
                for l in block.lines() {
                    inside |= ["on ", "fn ", "state "].iter().any(|k| l.starts_with(k));
                    let to = if inside { &mut top } else { &mut loose };
                    to.push_str(l);
                    to.push('\n');
                    inside &= !(l.starts_with('}') || l.trim_end().ends_with('}') && !l.starts_with(' '));
                }
                let text = format!("script Piece {{\n{own}{top}\non loose() {{\n{loose}\n}}\nstate whirl {{ }}\nstate strike {{ }}\n}}");
                let script = cryo_lang::parse(&text).unwrap_or_else(|e| panic!("{e}\n{text}"));
                let wrong: Vec<String> = mistakes(&script).iter().map(|e| e.to_string()).collect();
                assert!(wrong.is_empty(), "{wrong:?}\n{text}");
                continue;
            }
            // several files: each after a comment with its name
            let mut files: Vec<(String, String)> = vec![];
            for l in block.lines() {
                match l.strip_prefix("// scripts/") {
                    Some(name) => files.push((format!("scripts/{name}"), String::new())),
                    None if files.is_empty() => files.push(("scripts/It.cryo".into(), String::new())),
                    None => {}
                }
                let text = &mut files.last_mut().unwrap().1;
                text.push_str(l);
                text.push('\n');
            }
            for (name, _) in &files {
                let read = |file: &str| files.iter().find(|f| f.0 == file).map(|f| f.1.clone()).ok_or_else(|| "?".to_string());
                let script = cryo_lang::load(name, &mut { read }).unwrap_or_else(|e| panic!("{name}: {e}\n{block}"));
                let wrong: Vec<String> = mistakes(&script).iter().map(|e| e.to_string()).collect();
                assert!(wrong.is_empty(), "{name}: {wrong:?}\n{block}");
                whole += 1;
            }
        }
        assert!(whole >= 7, "{whole}");
    }

    /// What two scripts of a game need is in a file that both `use`.
    #[test]
    fn the_examples_write_each_function_once() {
        let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("template");
        for dir in ["scripts", "ashen_scripts", "outpost_scripts"] {
            let mut seen = std::collections::HashMap::new();
            for f in std::fs::read_dir(root.join(dir)).unwrap().flatten() {
                let name = f.file_name().to_string_lossy().to_string();
                let text = std::fs::read_to_string(f.path()).unwrap().replace('\r', "");
                for (at, _) in text.match_indices("\n    fn ") {
                    let function = text[at..].split_inclusive("\n    }\n").next().unwrap().to_string();
                    if let Some(other) = seen.insert(function.clone(), name.clone()) {
                        panic!("{dir}: {other} and {name} both have{function}");
                    }
                }
            }
        }
    }

    #[test]
    fn the_table_is_well_written() {
        let types = ["num", "bool", "text", "vec3", "list", "map", "entity", "any", "nil", "hit", "item", "input"];
        for g in groups() {
            for i in &g.items {
                let at = format!("{}.{}", g.name, i.name);
                assert!(!i.en.is_empty() && !i.pt.is_empty(), "{at}: no help");
                assert!(i.name.chars().all(|c| c.is_alphanumeric() || c == '_'), "{at}");
                let mut used: Vec<&str> = i.params.iter().flatten().flat_map(|p| p.ty.split('|')).collect();
                used.extend(i.ty.split('|').filter(|t| !t.is_empty()));
                for t in used {
                    let (of, what) = inside(t);
                    assert!(types.contains(&of), "{at}: type {t}");
                    assert!(of != "list" || what.is_empty() || types.contains(&inside(what).0), "{at}: type {t}");
                }
                // what may be left out comes last
                let optional: Vec<bool> = i.params.iter().flatten().map(|p| p.optional).collect();
                assert!(optional.is_sorted(), "{at}");
            }
            for (k, i) in g.items.iter().enumerate() {
                let again = g.items[..k].iter().any(|o| o.name == i.name && o.is_call() == i.is_call());
                assert!(!again, "{}.{} is there twice", g.name, i.name);
            }
        }
        assert_eq!(method("scene", "find").unwrap().signature(), "find(name: text): entity");
        assert_eq!(member("entity", "grounded").unwrap().signature(), "grounded: bool");
        assert!(member("entity", "grounded").unwrap().read_only);
        assert_eq!(function("emit").unwrap().signature(), "emit(event: text, ...)");
        assert_eq!(method("scene", "tagged").unwrap().ty, "list<entity>");
    }

    /// Every name the language or the engine knows is in the table, and the other way round.
    #[test]
    fn the_table_has_what_the_language_and_the_engine_have() {
        let here: Vec<&str> = group("functions").iter().map(|i| i.name).collect();
        for f in cryo_lang::builtins() {
            assert!(here.contains(&f), "the function `{f}` is not in api.txt");
        }
        for (kind, names) in cryo_lang::methods() {
            let mut table: Vec<&str> = group(kind).iter().filter(|i| i.is_call()).map(|i| i.name).collect();
            let mut names = names.to_vec();
            table.sort_unstable();
            names.sort_unstable();
            assert_eq!(table, names, "methods of `{kind}`");
        }
        for w in cryo_lang::lexer::KEYWORDS {
            assert!(member("words", w).is_some(), "the word `{w}` is not in api.txt");
        }
        // the engine's: read from its source, where each has a `match` arm of its own
        let src = include_str!("runtime.rs");
        let host = &src[src.find("impl Host for EngineHost").unwrap()..src.find("\nstruct Running").unwrap()];
        let (_, host) = host.split_once("fn get_member").unwrap();
        let (get, rest) = host.split_once("fn set_member").unwrap();
        let (_, call) = rest.split_once("fn call(").unwrap();
        let (alone, call) = call.split_once("Some(Value::Entity(id)) =>").unwrap();
        let (of_entity, of_object) = call.split_once("Some(Value::Object(o)) =>").unwrap();
        let (get_entity, get_object) = get.split_once("Value::Object(o) =>").unwrap();
        let quoted = |line: &str| -> Vec<String> {
            line.split('"').skip(1).step_by(2).filter(|w| !w.is_empty() && w.chars().all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '_')).map(String::from).collect()
        };
        let mut seen: Vec<(String, String, bool)> = vec![];
        for l in get_entity.lines().map(str::trim).filter(|l| l.starts_with('"') && l.contains("=>")) {
            for n in quoted(l.split("=>").next().unwrap()) {
                seen.push(("entity".into(), n, false));
            }
        }
        for l in alone.lines().map(str::trim).filter(|l| l.starts_with('"') && l.contains("=>")) {
            for n in quoted(l.split("=>").next().unwrap()) {
                seen.push(("functions".into(), n, true));
            }
        }
        for l in of_entity.lines().map(str::trim).filter(|l| l.starts_with("(\"")) {
            for n in quoted(l.split(", ").next().unwrap()) {
                seen.push(("entity".into(), n, true));
            }
        }
        for (part, call) in [(get_object, false), (of_object, true)] {
            for l in part.lines().map(str::trim).filter(|l| l.starts_with("(\"") && l.contains("=>")) {
                let mut names = l.trim_start_matches('(').splitn(3, ", ");
                let (object, names) = (names.next().unwrap(), names.next().unwrap());
                let object = object.trim_matches('"').to_string();
                for n in quoted(names) {
                    seen.push((object.clone(), n, call));
                }
            }
        }
        seen.retain(|s| s.0 != "global");
        for (of, name, call) in &seen {
            let known = if *call { method(of, name) } else { member(of, name) };
            assert!(known.is_some(), "`{of}.{name}` of the engine is not in api.txt (call: {call})");
        }
        assert!(seen.len() > 120, "the source is read as expected: {}", seen.len());
        for g in groups().iter().filter(|g| g.name == "entity" || g.name == "functions" || is_object(g.name)) {
            for i in &g.items {
                let known = seen.iter().any(|(of, n, call)| of == g.name && n == i.name && *call == i.is_call())
                    || (g.name == "functions" && cryo_lang::is_builtin(i.name));
                assert!(known, "`{}.{}` is in api.txt and not in the engine", g.name, i.name);
            }
        }
    }

    #[test]
    fn wrong_names_and_calls_are_explained() {
        assert_eq!(no_member("entity", "positon"), "an object has no `positon` (did you mean `position`?)");
        assert_eq!(no_member("entity", "zzz"), "an object has no `zzz`");
        assert_eq!(no_member("entity", "destroy"), "`destroy` is called with parentheses: `destroy()`");
        assert_eq!(no_method("input", "presed"), "`input` has no method `presed` (did you mean `pressed`?)");
        assert_eq!(no_method("entity", "position"), "`position` is a value: write it without parentheses");
        assert_eq!(wrong_call("input", "down", &[Value::Num(1.0)]), "`input.down` expects (key: text), not (num)");
        assert_eq!(wrong_call("functions", "banner", &[]), "`banner` expects (text: text, seconds: num), not ()");
        crate::i18n::set_lang(crate::i18n::Lang::Pt);
        assert_eq!(no_method("functions", "lgo"), "não existe a função `lgo` (você quis dizer `log`?)");
        assert_eq!(wrong_call("input", "down", &[Value::Num(1.0)]), "`input.down` espera (key: text), não (num)");
    }
}
