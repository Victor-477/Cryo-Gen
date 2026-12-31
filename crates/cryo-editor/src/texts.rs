//! The texts of a game in several languages.
//!
//! A game is written in one language, and the text itself is the key: `texts.csv` says what each
//! one is in the others. The first column has the texts as the game has them (its title is the
//! code of the language the game was written in) and each other column is a language. Any
//! spreadsheet program opens it.
//!
//! Menus, the HUD, subtitles and what scripts write go through [`Table::of`] on their way to the
//! screen, so nothing in the game changes to be translated. What a script puts together is known
//! by its form: `"Coins: " + coins` is the text `Coins: {1}` of the table, and a translation may
//! put the numbered parts in another order.

use crate::i18n::Lang;
use cryo_lang::ast::{BinOp, Expr, ExprKind, Script, StmtKind};
use std::cell::RefCell;
use std::collections::{BTreeSet, HashMap, HashSet};
use std::path::Path;
use std::rc::Rc;

pub const FILE: &str = "texts.csv";

/// Codes of languages, with the name each one gives itself and its name in English. (The engine's
/// fonts do not have all the letters of the last five: a game that uses them brings a font.)
const LANGUAGES: [(&str, &str, &str); 27] = [
    ("en", "English", "English"),
    ("pt", "Português", "Portuguese"),
    ("es", "Español", "Spanish"),
    ("fr", "Français", "French"),
    ("de", "Deutsch", "German"),
    ("it", "Italiano", "Italian"),
    ("nl", "Nederlands", "Dutch"),
    ("pl", "Polski", "Polish"),
    ("cs", "Čeština", "Czech"),
    ("sk", "Slovenčina", "Slovak"),
    ("hu", "Magyar", "Hungarian"),
    ("ro", "Română", "Romanian"),
    ("sv", "Svenska", "Swedish"),
    ("da", "Dansk", "Danish"),
    ("nb", "Norsk", "Norwegian"),
    ("fi", "Suomi", "Finnish"),
    ("tr", "Türkçe", "Turkish"),
    ("el", "Ελληνικά", "Greek"),
    ("ru", "Русский", "Russian"),
    ("uk", "Українська", "Ukrainian"),
    ("bg", "Български", "Bulgarian"),
    ("id", "Bahasa Indonesia", "Indonesian"),
    ("vi", "Ti\u{1ebf}ng Vi\u{1ec7}t", "Vietnamese"),
    ("ja", "\u{65e5}\u{672c}\u{8a9e}", "Japanese"),
    ("ko", "\u{d55c}\u{ad6d}\u{c5b4}", "Korean"),
    ("zh", "\u{4e2d}\u{6587}", "Chinese"),
    ("hi", "\u{939}\u{93f}\u{928}\u{94d}\u{926}\u{940}", "Hindi"),
];

/// Languages a game can be given.
pub fn languages() -> impl Iterator<Item = &'static str> {
    LANGUAGES.iter().map(|l| l.0)
}

/// The name of a language, written in it (or in English, when `can_draw` says that the letters
/// are missing). A code that is not known is its own name.
pub fn name_of(code: &str, can_draw: impl Fn(&str) -> bool) -> String {
    let code = code.trim();
    let short = code.split(['-', '_']).next().unwrap_or(code).to_lowercase();
    let Some((_, own, english)) = LANGUAGES.iter().find(|l| l.0 == short) else { return code.to_string() };
    let name = if can_draw(own) { own } else { english };
    // "pt-BR" beside "pt-PT"
    if code.len() > short.len() { format!("{name} ({})", &code[short.len() + 1..]) } else { name.to_string() }
}

/// A text of the game and what it is in each language.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Row {
    pub text: String,
    pub to: Vec<String>,
}

/// The table of a game, as `texts.csv` has it.
#[derive(Clone, Debug, PartialEq)]
pub struct Texts {
    /// The language the game is written in. Empty: it was not said.
    pub original: String,
    pub languages: Vec<String>,
    pub rows: Vec<Row>,
    /// What is between the cells: spreadsheets in some countries write `;`.
    pub separator: char,
}

impl Default for Texts {
    fn default() -> Self {
        Texts { original: String::new(), languages: vec![], rows: vec![], separator: ',' }
    }
}

/// The cells of a table: `"a ""quoted"" one, with a comma"` is one cell.
fn cells(src: &str, separator: char) -> Vec<Vec<String>> {
    let (mut rows, mut row, mut cell) = (vec![], vec![], String::new());
    let (mut quoted, mut chars) = (false, src.chars().peekable());
    while let Some(c) = chars.next() {
        match c {
            '"' if quoted && chars.peek() == Some(&'"') => {
                chars.next();
                cell.push('"');
            }
            '"' if quoted => quoted = false,
            '"' if cell.is_empty() => quoted = true,
            '\r' if !quoted => {}
            '\n' if !quoted => {
                row.push(std::mem::take(&mut cell));
                rows.push(std::mem::take(&mut row));
            }
            c if c == separator && !quoted => row.push(std::mem::take(&mut cell)),
            c => cell.push(c),
        }
    }
    if !cell.is_empty() || !row.is_empty() {
        row.push(cell);
        rows.push(row);
    }
    rows
}

impl Texts {
    pub fn parse(src: &str) -> Texts {
        let src = src.trim_start_matches('\u{feff}');
        let head = src.lines().next().unwrap_or("");
        let separator = [',', ';', '\t'].into_iter().max_by_key(|s| (head.matches(*s).count(), *s == ',')).unwrap_or(',');
        let mut rows = cells(src, separator).into_iter();
        let mut head = rows.next().unwrap_or_default().into_iter().map(|c| c.trim().to_string());
        let original = head.next().unwrap_or_default();
        let languages: Vec<String> = head.collect();
        let mut known = HashSet::new();
        let rows = rows.filter_map(|r| {
            let mut r = r.into_iter();
            let text = r.next().filter(|t| !t.trim().is_empty() && known.insert(t.clone()))?;
            let mut to: Vec<String> = r.collect();
            to.resize(languages.len(), String::new());
            Some(Row { text, to })
        }).collect();
        let mut out = Texts { original, languages, rows, separator };
        // (a column without a title is of nobody)
        while let Some(i) = out.languages.iter().position(|l| l.is_empty()) {
            out.remove_language(i);
        }
        out
    }

    pub fn to_csv(&self) -> String {
        let cell = |t: &str| {
            let quote = t.contains([self.separator, '"', '\n', '\r']) || t.starts_with(char::is_whitespace) || t.ends_with(char::is_whitespace);
            if quote { format!("\"{}\"", t.replace('"', "\"\"")) } else { t.to_string() }
        };
        let line = |first: &str, rest: &[String]| {
            let cells: Vec<String> = std::iter::once(first).chain(rest.iter().map(|c| c.as_str())).map(cell).collect();
            cells.join(&self.separator.to_string()) + "\r\n"
        };
        // (without the first mark, some spreadsheet programs do not know what the accents are)
        let mut out = String::from("\u{feff}") + &line(&self.original, &self.languages);
        self.rows.iter().for_each(|r| out.push_str(&line(&r.text, &r.to)));
        out
    }

    /// The table of a project. One that does not have it is in no other language.
    pub fn load(project: &Path) -> Texts {
        std::fs::read(project.join(FILE)).map(|b| Texts::parse(&String::from_utf8_lossy(&b))).unwrap_or_default()
    }

    pub fn save(&self, project: &Path) -> Result<(), String> {
        crate::project::write_atomic(&project.join(FILE), self.to_csv()).map_err(|e| format!("{FILE}: {e}"))
    }

    pub fn add_language(&mut self, code: &str) {
        if !code.is_empty() && !self.languages.iter().any(|l| l == code) {
            self.languages.push(code.to_string());
            self.rows.iter_mut().for_each(|r| r.to.push(String::new()));
        }
    }

    pub fn remove_language(&mut self, i: usize) {
        self.languages.remove(i);
        self.rows.iter_mut().for_each(|r| {
            r.to.remove(i);
        });
    }

    /// Adds the texts that are not here yet; gives how many.
    pub fn add<'a>(&mut self, texts: impl IntoIterator<Item = &'a str>) -> usize {
        let mut known: HashSet<String> = self.rows.iter().map(|r| r.text.clone()).collect();
        let before = self.rows.len();
        for t in texts {
            if known.insert(t.to_string()) {
                self.rows.push(Row { text: t.to_string(), to: vec![String::new(); self.languages.len()] });
            }
        }
        self.rows.len() - before
    }

    /// The usual words of menus come translated, between the two languages of the engine.
    pub fn fill_ready(&mut self) {
        let lang = |code: &str| code.split(['-', '_']).next().unwrap_or("").to_string();
        for (i, code) in self.languages.iter().enumerate() {
            let pair = (lang(&self.original), lang(code));
            for r in self.rows.iter_mut().filter(|r| r.to[i].is_empty()) {
                let ready = match (pair.0.as_str(), pair.1.as_str()) {
                    ("en", "pt") => READY.iter().find(|w| w.0 == r.text).map(|w| w.1),
                    ("pt", "en") => READY.iter().find(|w| w.1 == r.text).map(|w| w.0),
                    _ => None,
                };
                r.to[i] = ready.unwrap_or_default().to_string();
            }
        }
    }

    /// How many texts have a translation in a language.
    pub fn done(&self, language: usize) -> usize {
        self.rows.iter().filter(|r| !r.to[language].trim().is_empty()).count()
    }

    /// The codes a player can choose from: the language of the game and the others.
    pub fn codes(&self) -> Vec<String> {
        let mut out: Vec<String> = std::iter::once(&self.original).chain(&self.languages).filter(|c| !c.is_empty()).cloned().collect();
        let mut known = HashSet::new();
        out.retain(|c| known.insert(c.clone()));
        out
    }

    /// The language of the game nearest to a wish: "pt-BR" takes "pt", and "pt" takes "pt-BR".
    pub fn nearest(&self, wish: &str) -> Option<String> {
        let short = |c: &str| c.split(['-', '_', '.']).next().unwrap_or("").to_lowercase();
        let codes = self.codes();
        let whole = |c: &&String| c.replace('_', "-").eq_ignore_ascii_case(&wish.replace('_', "-"));
        codes.iter().find(whole).or_else(|| codes.iter().find(|c| !short(wish).is_empty() && short(c) == short(wish))).cloned()
    }
}

/// The language of the computer, as "pt-BR".
pub fn of_the_system() -> String {
    fn clean(s: &str) -> String {
        let s = s.trim().split(['.', '@', ',']).next().unwrap_or("").replace('_', "-");
        if s == "C" || s == "POSIX" { String::new() } else { s }
    }
    #[cfg(windows)]
    {
        #[link(name = "kernel32")]
        extern "system" {
            fn GetUserDefaultLocaleName(name: *mut u16, size: i32) -> i32;
        }
        let mut name = [0u16; 85];
        let n = unsafe { GetUserDefaultLocaleName(name.as_mut_ptr(), name.len() as i32) };
        if n > 1 {
            return clean(&String::from_utf16_lossy(&name[..n as usize - 1]));
        }
    }
    // programs opened from the Finder do not have the language in their environment
    #[cfg(target_os = "macos")]
    if let Ok(out) = std::process::Command::new("defaults").args(["read", "-g", "AppleLocale"]).output() {
        let code = clean(&String::from_utf8_lossy(&out.stdout));
        if !code.is_empty() {
            return code;
        }
    }
    ["LC_ALL", "LC_MESSAGES", "LANG"].iter().filter_map(|v| std::env::var(v).ok()).map(|v| clean(&v)).find(|v| !v.is_empty()).unwrap_or_default()
}

/// A text with numbered parts, `You have {1} of {2}`: what is between them, and their numbers.
#[derive(Clone, Debug, PartialEq)]
struct Form {
    between: Vec<String>,
    parts: Vec<usize>,
}

impl Form {
    /// (None without numbered parts.)
    fn of(text: &str) -> Option<Form> {
        let (mut between, mut parts, mut rest) = (vec![String::new()], vec![], text);
        while let Some(i) = rest.find('{') {
            let number = rest[i + 1..].find('}').and_then(|j| Some((rest[i + 1..i + 1 + j].parse::<usize>().ok()?, i + j + 2)));
            match number {
                Some((n, end)) => {
                    between.last_mut().unwrap().push_str(&rest[..i]);
                    between.push(String::new());
                    parts.push(n);
                    rest = &rest[end..];
                }
                None => {
                    between.last_mut().unwrap().push_str(&rest[..=i]);
                    rest = &rest[i + 1..];
                }
            }
        }
        between.last_mut().unwrap().push_str(rest);
        (!parts.is_empty()).then_some(Form { between, parts })
    }

    /// How many letters it has of its own: the text with more of them is the one meant.
    fn weight(&self) -> usize {
        self.between.iter().map(|b| b.chars().filter(|c| c.is_alphanumeric()).count()).sum()
    }

    /// The parts of a text that has this form.
    fn read<'a>(&self, text: &'a str) -> Option<Vec<(usize, &'a str)>> {
        let mut rest = text.strip_prefix(self.between[0].as_str())?;
        let (last, middle) = self.between[1..].split_last()?;
        let mut out = vec![];
        for (n, after) in self.parts.iter().zip(middle) {
            // (two parts with nothing between them cannot be told apart)
            let at = if after.is_empty() { 0 } else { rest.find(after.as_str())? };
            out.push((*n, &rest[..at]));
            rest = &rest[at + after.len()..];
        }
        out.push((*self.parts.last()?, rest.strip_suffix(last.as_str())?));
        Some(out)
    }

    fn write(&self, part: impl Fn(usize) -> String) -> String {
        self.between.iter().enumerate().map(|(i, b)| b.clone() + &self.parts.get(i).map(|n| part(*n)).unwrap_or_default()).collect()
    }
}

/// The numbered parts of a text, replaced: `fill("{1} of {2}", ["3", "8"])`.
pub fn fill(text: &str, with: &[String]) -> String {
    match Form::of(text) {
        Some(f) => f.write(|n| n.checked_sub(1).and_then(|i| with.get(i)).cloned().unwrap_or_default()),
        None => text.to_string(),
    }
}

fn has_letters(text: &str) -> bool {
    text.chars().any(|c| c.is_alphabetic())
}

/// What the player reads: the texts of the game in one language.
#[derive(Default)]
pub struct Table {
    /// The code of the language ("" when the game does not say in which it is).
    pub code: String,
    /// Every language of the game.
    pub codes: Vec<String>,
    whole: HashMap<String, String>,
    forms: Vec<(Form, Form)>,
    /// Texts of the table, translated or not.
    known: HashSet<String>,
    known_forms: Vec<Form>,
    /// What was asked lately.
    asked: RefCell<HashMap<String, String>>,
    /// Texts that were shown and are not in the table.
    new: RefCell<BTreeSet<String>>,
}

impl Table {
    pub fn new(texts: &Texts, code: &str) -> Rc<Table> {
        let mut t = Table { code: code.to_string(), codes: texts.codes(), ..Default::default() };
        let column = texts.languages.iter().position(|l| l == code);
        for r in &texts.rows {
            t.known.insert(r.text.clone());
            let form = Form::of(&r.text);
            t.known_forms.extend(form.clone());
            let Some(to) = column.map(|c| r.to[c].trim()).filter(|to| !to.is_empty()) else { continue };
            // (also as it is written: `translate("Coins: {1}", coins)`)
            t.whole.insert(r.text.clone(), to.to_string());
            if let Some(f) = form {
                t.forms.push((f, Form::of(to).unwrap_or(Form { between: vec![to.to_string()], parts: vec![] })));
            }
        }
        t.forms.sort_by_key(|(f, _)| std::cmp::Reverse(f.weight()));
        t.known_forms.sort_by_key(|f| std::cmp::Reverse(f.weight()));
        Rc::new(t)
    }

    /// In which of its languages the engine writes its own texts.
    pub fn lang(&self) -> Lang {
        Lang::from_code(&self.code)
    }

    /// Whether the engine does not have its own texts in this language: they come from the table.
    pub fn foreign(&self) -> bool {
        !["", "en", "pt"].contains(&self.code.split(['-', '_']).next().unwrap_or("").to_lowercase().as_str())
    }

    /// A text of the game, as the player reads it.
    pub fn of(&self, text: &str) -> String {
        if !has_letters(text) {
            return text.to_string();
        }
        if let Some(t) = self.asked.borrow().get(text) {
            return t.clone();
        }
        let out = self.find(text, 0);
        self.remember(text, &out);
        out
    }

    fn remember(&self, text: &str, shown: &str) {
        let mut asked = self.asked.borrow_mut();
        // (a clock on the screen is a new text each time)
        if asked.len() > 2000 {
            asked.clear();
        }
        asked.insert(text.to_string(), shown.to_string());
    }

    /// This is already in the language of the player, should it come here again.
    pub fn is_ready(&self, text: &str) {
        if !self.asked.borrow().contains_key(text) && !self.whole.contains_key(text) {
            self.remember(text, text);
        }
    }

    fn find(&self, text: &str, deep: usize) -> String {
        if let Some(t) = self.whole.get(text) {
            return t.clone();
        }
        // each line is a text, and so is what is between the spaces around it
        if text.contains('\n') {
            return text.split('\n').map(|l| self.find(l, deep)).collect::<Vec<_>>().join("\n");
        }
        let core = text.trim();
        if core.len() < text.len() {
            let from = text.len() - text.trim_start().len();
            return format!("{}{}{}", &text[..from], self.find(core, deep), &text[from + core.len()..]);
        }
        if !has_letters(text) {
            return text.to_string();
        }
        if !self.known.contains(text) {
            for (from, to) in &self.forms {
                if let Some(parts) = from.read(text) {
                    // a part may be a text too: the name of a thing that was found
                    let part = |n: usize| parts.iter().find(|p| p.0 == n).map_or(String::new(), |p| if deep < 3 { self.find(p.1, deep + 1) } else { p.1.to_string() });
                    return to.write(part);
                }
            }
            if deep == 0 && has_letters(&outside_braces(text)) && !self.known_forms.iter().any(|f| f.read(text).is_some()) {
                self.new.borrow_mut().insert(numbers_as_parts(text));
            }
        }
        text.to_string()
    }

    /// The texts shown that the table does not have, once.
    pub fn take_new(&self) -> Vec<String> {
        std::mem::take(&mut *self.new.borrow_mut()).into_iter().filter(|t| !self.known.contains(t)).collect()
    }
}

/// `Coins: 12` is `Coins: {1}`.
fn numbers_as_parts(text: &str) -> String {
    let (mut out, mut n, mut rest) = (String::new(), 0, text);
    while let Some(i) = rest.find(|c: char| c.is_ascii_digit()) {
        let number = &rest[i..];
        let mut end = number.find(|c: char| !c.is_ascii_digit() && c != '.' && c != ',').unwrap_or(number.len());
        end = number[..end].trim_end_matches(['.', ',']).len();
        n += 1;
        out += &format!("{}{{{n}}}", &rest[..i]);
        rest = &number[end..];
    }
    out + rest
}

// ---------------------------------------------------------------------------------- collecting

/// A text found in the game, and where.
#[derive(Clone, Debug, PartialEq)]
pub struct Found {
    pub text: String,
    pub place: String,
}

/// Functions of scripts whose first value goes to the screen.
const SHOWN: [&str; 6] = ["hud", "bar", "banner", "subtitle", "translate", "hud.message"];

/// Every text that a game shows, as far as its files tell.
pub fn collect(project: &Path) -> Vec<Found> {
    let mut out = Collected::default();
    out.menus(&crate::menus::Menus::load(project));
    for e in crate::hud::Hud::load(project).elements {
        for t in [&e.source, &e.label] {
            // what it shows of another object or file is not a text
            if (e.kind == "text" || std::ptr::eq(t, &e.label)) && has_letters(&outside_braces(t)) {
                out.add(t, &tr!("Game HUD", "HUD do jogo"));
            }
        }
    }
    let rpg = crate::rpg::Rpg::load(project);
    if rpg.enabled {
        out.rpg(&rpg);
    }
    // (the usual controls are named by the engine)
    if project.join("input.json").exists() {
        for b in crate::input::load(project, None) {
            out.add(&b.label, &tr!("Controls", "Controles"));
        }
    }
    for file in crate::project::list_files(project, crate::project::SCRIPT_EXT) {
        if let Some(script) = std::fs::read_to_string(project.join(&file)).ok().and_then(|s| cryo_lang::parser::parse(&s).ok()) {
            out.script(&script, &file);
        }
    }
    for file in crate::project::list_files(project, crate::project::SCENE_EXT) {
        if let Some(scene) = std::fs::read_to_string(project.join(&file)).ok().and_then(|s| crate::scene::Scene::from_json(&s).ok()) {
            out.entities(&scene.entities, &file);
            for clip in &scene.animations {
                for m in &clip.markers {
                    if let crate::anim::Action::Subtitle { text, .. } = &m.action {
                        out.add(text, &format!("{file}, {}", clip.name));
                    }
                }
            }
        }
    }
    for file in crate::project::list_files(project, crate::scene::PREFAB_EXT) {
        if let Ok(entities) = crate::prefab::read_raw(project, &file) {
            out.entities(&entities, &file);
        }
    }
    out.list
}

fn outside_braces(text: &str) -> String {
    let mut deep = 0;
    text.chars().filter(|c| {
        deep += (*c == '{') as i32;
        let out = deep == 0;
        deep -= (*c == '}') as i32;
        out
    }).collect()
}

#[derive(Default)]
struct Collected {
    list: Vec<Found>,
    known: HashSet<String>,
}

impl Collected {
    /// (Each line is a text.)
    fn add(&mut self, text: &str, place: &str) {
        for line in text.lines().map(|l| l.trim()) {
            if has_letters(&outside_braces(line)) && self.known.insert(line.to_string()) {
                self.list.push(Found { text: line.to_string(), place: place.to_string() });
            }
        }
    }

    fn menus(&mut self, m: &crate::menus::Menus) {
        let place = tr!("Game menus", "Menus do jogo");
        for t in [&m.title, &m.subtitle, &m.footer, &m.credits, &m.loading.text].into_iter().chain(&m.loading.tips) {
            self.add(t, &place);
        }
        for b in m.main.iter().chain(&m.pause).chain(m.screens.iter().flat_map(|s| &s.buttons)) {
            self.add(&b.label, &place);
            self.add(&b.hint, &place);
        }
        for s in &m.screens {
            self.add(&s.title, &place);
            self.add(&s.text, &place);
        }
        for o in &m.options {
            self.add(&o.label, &place);
            o.choices.iter().for_each(|c| self.add(c, &place));
        }
    }

    fn rpg(&mut self, r: &crate::rpg::Rpg) {
        let mut one = |place: &str, texts: &[&String]| texts.iter().for_each(|t| self.add(t, place));
        r.items.iter().for_each(|i| one(&tr!("Items", "Itens"), &[&i.name, &i.description]));
        r.skills.iter().for_each(|s| one(&tr!("Skills", "Habilidades"), &[&s.name, &s.description, &s.cost]));
        r.talents.iter().for_each(|t| one(&tr!("Talents", "Talentos"), &[&t.name, &t.description]));
        r.branches.iter().for_each(|b| one(&tr!("Talents", "Talentos"), &[b]));
        let stats: BTreeSet<&String> = r.items.iter().flat_map(|i| i.stats.keys()).chain(r.talents.iter().flat_map(|t| t.stats.keys())).chain(r.levels.stats_per_level.keys()).collect();
        stats.into_iter().for_each(|s| one(&tr!("Items", "Itens"), &[&crate::rpg::stat_label(s)]));
    }

    /// The texts given to the scripts of objects, in the Inspector.
    fn entities(&mut self, list: &[crate::scene::Entity], file: &str) {
        for e in list {
            for v in e.script.iter().flat_map(|s| s.props.values()) {
                if let crate::scene::PropValue::Text(t) = v {
                    if sentence(t) {
                        self.add(t, &format!("{file}, {}", e.name));
                    }
                }
            }
        }
    }

    fn script(&mut self, s: &Script, file: &str) {
        let states = s.states.iter().flat_map(|s| s.handlers.values());
        let mut funcs: Vec<&cryo_lang::ast::Func> = s.funcs.values().chain(s.handlers.values()).chain(states).collect();
        funcs.sort_by_key(|f| f.line);
        for f in &s.fields {
            self.expr(&f.default, false, file);
        }
        for f in funcs {
            f.each(&mut |s| match &s.kind {
                StmtKind::Decl { value, .. } | StmtKind::Expr(value) | StmtKind::Return(Some(value)) => self.expr(value, false, file),
                StmtKind::Assign { value, .. } => self.expr(value, false, file),
                StmtKind::If { cond, .. } | StmtKind::While { cond, .. } => self.expr(cond, false, file),
                StmtKind::ForEach { iter, .. } => self.expr(iter, false, file),
                _ => {}
            });
        }
    }

    /// `shown`: it goes to the screen. Otherwise only what looks like something to read counts.
    fn expr(&mut self, e: &Expr, shown: bool, file: &str) {
        let place = || format!("{file}:{}", e.line);
        match &e.kind {
            ExprKind::Str(_) | ExprKind::Interp(_) | ExprKind::Binary(BinOp::Add, ..) => {
                let (mut text, mut n) = (String::new(), 0);
                self.form(e, shown, file, &mut text, &mut n);
                // the numbers begin again on each line, as each line is a text
                for line in text.lines() {
                    let line = match Form::of(line) {
                        Some(f) => {
                            let i = std::cell::Cell::new(0);
                            f.write(|_| {
                                i.set(i.get() + 1);
                                format!("{{{}}}", i.get())
                            })
                        }
                        None => line.to_string(),
                    };
                    if shown || sentence(&line) {
                        self.add(line.trim_start_matches('!'), &place());
                    }
                }
            }
            ExprKind::Call(callee, args) => {
                let (of, name) = match &callee.kind {
                    ExprKind::Ident(name) => (String::new(), name.clone()),
                    ExprKind::Member(of, name) => {
                        self.expr(of, false, file);
                        (match &of.kind { ExprKind::Ident(o) => o.clone(), _ => String::new() }, name.clone())
                    }
                    _ => Default::default(),
                };
                let whole = if of.is_empty() { name.clone() } else { format!("{of}.{name}") };
                let item = if of.is_empty() { crate::api::function(&name) } else { crate::api::method(&of, &name).or_else(|| crate::api::method("entity", &name)) };
                for (i, a) in args.iter().enumerate() {
                    // names of keys, sounds, objects and events are not for people, nor is the Console
                    let named = item.and_then(|m| m.params.as_ref()?.get(i)).is_some_and(|p| p.ty.contains("text<"));
                    if !named && whole != "log" && whole != "emit" {
                        self.expr(a, SHOWN.contains(&whole.as_str()) && (i == 0 || name == "hud"), file);
                    }
                }
            }
            ExprKind::Ternary(c, a, b) => {
                self.expr(c, false, file);
                self.expr(a, shown, file);
                self.expr(b, shown, file);
            }
            ExprKind::Binary(BinOp::Coalesce, a, b) => {
                self.expr(a, shown, file);
                self.expr(b, shown, file);
            }
            // what is compared is the state of something
            ExprKind::Binary(..) | ExprKind::Not(_) => {}
            ExprKind::List(l) => l.iter().for_each(|e| self.expr(e, shown, file)),
            ExprKind::Map(l) => l.iter().for_each(|(_, v)| self.expr(v, shown, file)),
            _ => {}
        }
    }

    /// Writes what is put together with `+` and in `f"…"`, with numbers in the place of values.
    fn form(&mut self, e: &Expr, shown: bool, file: &str, text: &mut String, n: &mut usize) {
        match &e.kind {
            ExprKind::Str(s) => text.push_str(s),
            ExprKind::Interp(l) => l.iter().for_each(|e| self.form(e, shown, file, text, n)),
            ExprKind::Binary(BinOp::Add, a, b) => {
                self.form(a, shown, file, text, n);
                self.form(b, shown, file, text, n);
            }
            _ => {
                *n += 1;
                *text += &format!("{{{n}}}");
                self.expr(e, shown, file);
            }
        }
    }
}

/// Whether a text looks like something to read, and not a name: words with spaces, or a cry.
fn sentence(text: &str) -> bool {
    let t = outside_braces(text);
    let path = t.contains('/') || t.contains('\\');
    has_letters(&t) && (t.trim().contains(' ') && (!path || t.contains(' ') && !t.contains('.')) || t.trim_end().ends_with(['!', '?', ':', '…']))
}

const READY: [(&str, &str); 28] = [
    ("New game", "Novo jogo"),
    ("Continue", "Continuar"),
    ("Options", "Opções"),
    ("Credits", "Créditos"),
    ("Quit", "Sair"),
    ("Resume", "Voltar ao jogo"),
    ("Restart", "Reiniciar"),
    ("Main menu", "Menu inicial"),
    ("Back", "Voltar"),
    ("Controls", "Controles"),
    ("Loading…", "Carregando…"),
    ("Difficulty", "Dificuldade"),
    ("Easy", "Fácil"),
    ("Normal", "Normal"),
    ("Hard", "Difícil"),
    ("Subtitles", "Legendas"),
    ("Try again", "Tentar de novo"),
    ("Game over", "Fim de jogo"),
    ("Paused", "Pausado"),
    ("Health", "Vida"),
    ("Stamina", "Vigor"),
    ("Mana", "Mana"),
    ("Damage", "Dano"),
    ("Armor", "Armadura"),
    ("Weapon", "Arma"),
    ("Yes", "Sim"),
    ("No", "Não"),
    ("Score: {1}", "Pontos: {1}"),
];

/// The engine's own texts that players see, for the languages it does not have.
pub fn of_the_engine() -> Vec<Found> {
    ENGINE.iter().map(|t| Found { text: t.to_string(), place: "Cryo Engine".into() }).collect()
}

const ENGINE: &[&str] = &[
    // the menus
    "Are you sure?", "Yes", "No", "Back", "Options", "Credits", "Made with Cryo Engine.", "Language",
    "Graphics", "Low", "Medium", "High", "Ultra", "Sharpness", "Auto", "Smooth edges",
    "Frame rate limit", "No limit", "Restart to remove the screen's own limit too.",
    "Restart to sync with the screen again (no tearing).", "A 60 Hz screen still shows 60.",
    "Volume", "All", "Music", "Effects", "Voices", "Ambience", "Full screen",
    "Low turns off post-processing and the shadows of lamps; Medium turns off reflections. For slower computers. Ultra draws every pixel of dense screens (Retina, 4K).",
    "On Retina and 4K screens the 3D picture can be drawn smaller and enlarged (faster). 100% is the sharpest. Auto adjusts it while a game runs, for it to keep at 60 frames per second (or at your limit, if it is lower).",
    "TAA adds up what several pictures in a row see: fences, leaves and glints stop flickering, and the graphics card works less. MSAA only smooths the outline of objects, but what moves fast stays a little sharper. Automatic: TAA, or MSAA with graphics on Low.",
    "How many frames per second a running game draws at most. A lower limit keeps the computer cooler and quieter.",
    // the controls
    "Controls and gamepad…", "Controls", "Gamepad: {1}", "No gamepad connected.", "press…",
    "Jump / roll", "Run / guard", "Attack / fire", "Heavy attack / aim", "Attack", "Heavy attack", "Use",
    "Special", "Reload", "Skip / confirm", "Skill {1}",
    "Click a key, then press the new key or button (Esc cancels).", "Restore defaults",
    // the game screen
    "Enter: skip", "GOOD!", "MISSED", "Press repeatedly!", "Hold!", "⏸ PAUSED",
    // levels, items and talents
    "Level {1}  ·  {2} / {3} XP", "Level {1}   {2} / {3} XP", "Level {1} (max)", "Level {1}!", "New skill: {1}",
    "{1} talent point(s)", "Inventory", "Talents", "Bag — click to use or wear", "Wear: {1}",
    "Use (consumed)", "Item", "Weapon", "Armor", "Trinket", "Equipment — click to take off", "(nothing)",
    "Stats", "(nothing yet)", "per rank", "Skills — click a skill, then a slot of the bar", "Cooldown {1}s",
    "No skills yet: learn them in the talent tree.", "Points to spend: {1}", "Teaches the skill {1}.",
    "Click to learn.", "Rank {1} of {2}", "This game has no talents.", "maxed", "needs level {1}",
    "needs {1}", "no points",
];

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn tables_are_read_as_spreadsheets_write_them() {
        let t = Texts::parse("\u{feff}en,pt,es\r\nNew game,Novo jogo,Nueva partida\r\n\"Hello, \"\"you\"\"\",\"Olá, \"\"você\"\"\"\r\n\r\nQuit,Sair,\r\nQuit,Again,\r\n");
        assert_eq!((t.original.as_str(), &t.languages[..], t.separator), ("en", &["pt".to_string(), "es".to_string()][..], ','));
        assert_eq!(t.rows.len(), 3, "without the empty one and the one that is there twice");
        assert_eq!((t.rows[1].text.as_str(), t.rows[1].to[0].as_str(), t.rows[1].to[1].as_str()), ("Hello, \"you\"", "Olá, \"você\"", ""));
        assert_eq!((t.done(0), t.done(1)), (3, 1));
        assert_eq!(Texts::parse(&t.to_csv()), t);
        // as a spreadsheet in Portuguese writes it
        let s = Texts::parse("pt;en\nVida: {1};Health: {1}\nOlá; mundo;Hello\n");
        assert_eq!((s.separator, s.rows[0].to[0].as_str()), (';', "Health: {1}"));
        assert!(s.to_csv().contains("Vida: {1};Health: {1}\r\n"));
        let empty = Texts::parse("");
        assert!(empty.rows.is_empty() && empty.codes().is_empty());
        assert_eq!((t.nearest("pt-BR").as_deref(), t.nearest("EN_us").as_deref(), t.nearest("fr"), t.nearest("")), (Some("pt"), Some("en"), None, None));
    }

    #[test]
    fn what_scripts_put_together_is_translated_by_its_form() {
        let t = Texts::parse("en,pt\nCoins: {1},Moedas: {1}\nYou have {1} of {2} keys,\"Das {2} chaves, você tem {1}\"\nRusted Sword,Espada Enferrujada\nFound: {1},Você achou: {1}\nFound: {1} coins,Achou {1} moedas\nReach the gate,Chegue ao portão\nShard,\n");
        let pt = Table::new(&t, "pt");
        for (from, to) in [
            ("Coins: 12", "Moedas: 12"),
            ("You have 3 of 8 keys", "Das 8 chaves, você tem 3"),
            ("Found: Rusted Sword", "Você achou: Espada Enferrujada"),
            ("Found: 7 coins", "Achou 7 moedas"),
            ("Reach the gate\n  Coins: 3 ", "Chegue ao portão\n  Moedas: 3 "),
            ("12:30", "12:30"),
            ("Coins: {1}", "Moedas: {1}"),
            ("Shard", "Shard"),
        ] {
            assert_eq!(pt.of(from), to);
            assert_eq!(pt.of(from), to, "and the second time");
        }
        assert_eq!(pt.take_new(), Vec::<String>::new());
        assert_eq!(pt.of("Level 3 of 1,000.5!"), "Level 3 of 1,000.5!");
        assert_eq!(pt.take_new(), ["Level {1} of {2}!"]);
        // in its own language, everything stays
        let en = Table::new(&t, "en");
        assert_eq!((en.of("Coins: 12"), en.lang(), en.foreign()), ("Coins: 12".to_string(), Lang::En, false));
        assert_eq!(pt.lang(), Lang::Pt);
        assert!(Table::new(&t, "es").foreign());
        assert_eq!(fill("{2} de {1}", &["8".into(), "3".into()]), "3 de 8");
    }

    #[test]
    fn the_texts_of_scripts_are_found_and_names_are_not() {
        let src = "script T {\n prop hint: text = \"Press E to open\"\n prop state_name: text = \"idle\"\n var goal = \"\"\n on start() {\n goal = \"Find the key\"\n hud(goal + \"\\nAmmo: \" + global.ammo + \" / \" + 30)\n bar(\"!The Warden\", 1)\n log(\"only for me\")\n audio.play(\"sounds/a loud one.ogg\")\n let x = scene.find(\"Main Camera\")\n if goal == \"some state here\" { banner(global.won ? \"WON\" : \"LOST\", 2) }\n hud.message(f\"+{2} {goal}\")\n subtitle(f\"{goal} has {3} left\", 2)\n }\n}";
        let mut c = Collected::default();
        c.script(&cryo_lang::parser::parse(src).unwrap(), "scripts/T.cryo");
        let texts: Vec<&str> = c.list.iter().map(|f| f.text.as_str()).collect();
        assert_eq!(texts, ["Press E to open", "Find the key", "Ammo: {1} / {2}", "The Warden", "WON", "LOST", "{1} has {2} left"]);
        assert_eq!(c.list[2].place, "scripts/T.cryo:7");
    }

    #[test]
    fn the_system_says_its_language() {
        let code = of_the_system();
        assert!(code.len() < 20 && !code.contains('.') && !code.contains('_'), "{code}");
        assert_eq!(name_of("pt-BR", |_| true), "Português (BR)");
        assert_eq!((name_of("ja", |_| false), name_of("tlh", |_| true)), ("Japanese".to_string(), "tlh".to_string()));
    }
}
