//! A script ready to run: when it is loaded, every name is turned into the place of what it
//! refers to (a variable, a field, a function), so that nothing is looked up by name while the
//! game plays.

use crate::ast::*;
use crate::builtins::{of_one, of_three, of_two, Fun, Method};
use crate::value::fmt_num;
use crate::{CryoError, Value};
use std::cell::OnceCell;
use std::collections::HashMap;
use std::rc::Rc;

/// A line of one of the files of a program: the file in the top byte, the line in the others.
pub(crate) type At = u32;

const LINE_BITS: u32 = 24;
pub(crate) const MAX_FILES: usize = 255;

pub(crate) fn place_in(file: usize, line: usize) -> At {
    ((file as u32) << LINE_BITS) | (line as u32).min((1 << LINE_BITS) - 1)
}
pub(crate) fn line_of(at: At) -> usize {
    (at & ((1 << LINE_BITS) - 1)) as usize
}
pub(crate) fn file_of(at: At) -> usize {
    (at >> LINE_BITS) as usize
}

#[derive(Debug)]
pub(crate) struct Program {
    /// Where the code comes from: the script's own file (without a name) and the ones it uses.
    pub files: Vec<Option<Rc<str>>>,
    /// Of the used files first: the order in which they get their first values.
    pub fields: Vec<Field>,
    /// Functions and events, of every file.
    pub funcs: Vec<Func>,
    /// The `fn`s, by name.
    pub named: HashMap<Rc<str>, u32>,
    /// What runs in each event: the used files' first.
    pub events: HashMap<Rc<str>, Vec<u32>>,
    pub states: Vec<State>,
    /// Names that are not of the script: they are asked from the engine, once for the objects
    /// (`input`, `scene`...), which are always the same.
    pub globals: Vec<(Rc<str>, OnceCell<Value>)>,
    /// Where nothing is declared: what gives fields their first values runs here.
    pub blank: Func,
}

#[derive(Debug)]
pub(crate) struct Field {
    pub name: Rc<str>,
    pub ty: Option<Type>,
    pub default: E,
    pub is_prop: bool,
    pub at: At,
}

#[derive(Debug)]
pub(crate) struct State {
    pub name: Rc<str>,
    pub events: HashMap<Rc<str>, u32>,
}

#[derive(Debug, Default)]
pub(crate) struct Func {
    pub name: Rc<str>,
    pub params: Vec<Param>,
    /// Some parameter says its type.
    pub typed: bool,
    pub ret: Option<Type>,
    pub body: Body,
    pub at: At,
    /// How many variables it holds at the same time, at most.
    pub slots: usize,
    /// Every variable it declares, parameters included, in the order of the text.
    pub vars: Vec<Var>,
}

#[derive(Clone, Debug)]
pub(crate) struct Var {
    pub name: Rc<str>,
    pub slot: u32,
    pub ty: Option<Type>,
    pub mutable: bool,
    /// How many blocks it is inside of.
    pub depth: u32,
    /// The variable declared before it that is still visible (`NONE`: it is the first).
    pub before: u32,
}

pub(crate) const NONE: u32 = u32::MAX;

pub(crate) type Body = Box<[S]>;

/// A statement.
#[derive(Debug)]
pub(crate) struct S {
    pub kind: Do,
    pub at: At,
    /// The last variable declared before it (see [`Var::before`]).
    pub seen: u32,
}

#[derive(Debug)]
pub(crate) enum Do {
    Expr(E),
    Declare { slot: u32, var: u32, ty: Option<Type>, value: E },
    /// `x = ...` or `x += ...`, of a variable that can change
    SetLocal { slot: u32, var: u32, ty: Option<Type>, op: Option<BinOp>, value: E },
    SetField { field: u32, op: Option<BinOp>, value: E },
    Set(Box<(Target, Option<BinOp>, E)>),
    If(Box<(E, Body, Body)>),
    While(Box<(E, Body)>),
    ForRange { slot: u32, run: Box<(E, E, Body)> },
    ForEach { slot: u32, run: Box<(E, Body)> },
    Match(Box<Match>),
    Goto(Option<u32>, Rc<str>),
    Return(Option<E>),
    Break,
    Continue,
}

#[derive(Debug)]
pub(crate) struct Match {
    pub value: E,
    pub arms: Vec<(Vec<E>, Body)>,
    pub otherwise: Option<Body>,
}

/// What an assignment changes, in general.
#[derive(Debug)]
pub(crate) struct Target {
    pub kind: To,
    pub at: At,
}

#[derive(Debug)]
pub(crate) enum To {
    /// (by its number among the variables of the function)
    Var(u32),
    Field(u32),
    /// Not a name of the script: it can be read, perhaps, but not changed.
    Global(u32),
    /// A member of what is in another place, or of what an expression gives.
    MemberOf(Box<Target>, Name),
    Member(E, Name),
    Index(Box<(E, E)>),
    Nothing,
}

/// The name of a member.
#[derive(Debug)]
pub(crate) struct Name {
    pub text: Rc<str>,
    /// For vectors: 0, 1 or 2 for x, y or z.
    pub axis: Option<u8>,
}

impl Name {
    fn new(name: &str) -> Name {
        let axis = match name {
            "x" => Some(0),
            "y" => Some(1),
            "z" => Some(2),
            _ => None,
        };
        Name { text: Rc::from(name), axis }
    }
}

/// An expression.
#[derive(Debug)]
pub(crate) struct E {
    pub kind: X,
    pub at: At,
}

#[derive(Debug)]
pub(crate) enum X {
    Num(f64),
    Const(Value),
    Local(u32),
    Field(u32),
    Global(u32),
    Named(Rc<str>),
    Interp(Box<[E]>),
    List(Box<[E]>),
    Map(Box<[(Rc<str>, E)]>),
    Neg(Box<E>),
    Not(Box<E>),
    And(Box<(E, E)>),
    Or(Box<(E, E)>),
    Coalesce(Box<(E, E)>),
    Ternary(Box<(E, E, E)>),
    /// `+ - * / % ** & | ^ << >>`
    Math(BinOp, Box<(E, E)>),
    /// `== != < <= > >=`
    Compare(BinOp, Box<(E, E)>),
    Member(Box<E>, Name),
    Index(Box<(E, E)>),
    /// Functions of numbers alone, as long as they are given numbers.
    Of1(fn(f64) -> f64, Fun, Box<E>),
    Of2(fn(f64, f64) -> f64, Fun, Box<(E, E)>),
    Of3(fn(f64, f64, f64) -> f64, Fun, Box<(E, E, E)>),
    Vec3(Box<(E, E, E)>),
    CallFn(u32, Box<[E]>),
    CallFun(Fun, Box<[E]>),
    CallEngine(Rc<str>, Box<[E]>),
    CallMethod(Box<Call>),
    /// `(1 + 2)(3)`
    NotAFunction,
}

#[derive(Debug)]
pub(crate) struct Call {
    pub on: E,
    pub name: Rc<str>,
    pub method: Option<Method>,
    pub args: Box<[E]>,
}

impl Program {
    pub fn error(&self, at: At, message: String) -> CryoError {
        CryoError { line: line_of(at), message, file: self.files.get(file_of(at)).cloned().flatten() }
    }
}

/// A file of a program, and what can be seen from it.
struct File<'a> {
    script: &'a Script,
    /// (`None`: the script's own)
    name: Option<Rc<str>>,
    /// The other files it uses, itself included, by number.
    sees: Vec<usize>,
}

/// Lists a script and every file it uses, once each: the used ones come before the ones using
/// them, and the script itself is number 0.
fn collect<'a>(script: &'a Script) -> Result<(Vec<File<'a>>, Vec<usize>), CryoError> {
    fn visit<'a>(script: &'a Script, number: usize, files: &mut Vec<File<'a>>, order: &mut Vec<usize>, known: &mut HashMap<&'a str, usize>) -> Result<(), CryoError> {
        let mut sees = vec![number];
        for u in &script.uses {
            let n = match known.get(u.path.as_str()) {
                Some(n) => *n,
                None => {
                    let Some(used) = &u.script else {
                        let path = &u.path;
                        return Err(CryoError::new(u.line, tr!("`{path}` was not loaded", "`{path}` não foi carregado")));
                    };
                    let n = files.len();
                    if n >= MAX_FILES {
                        return Err(CryoError::new(u.line, tr!("too many files are used", "arquivos demais em uso")));
                    }
                    files.push(File { script: used, name: Some(Rc::from(u.path.as_str())), sees: vec![] });
                    known.insert(&u.path, n);
                    visit(used, n, files, order, known)?;
                    n
                }
            };
            for other in files[n].sees.clone() {
                if !sees.contains(&other) {
                    sees.push(other);
                }
            }
        }
        files[number].sees = sees;
        order.push(number);
        Ok(())
    }
    let mut files = vec![File { script, name: None, sees: vec![] }];
    let mut order = vec![];
    visit(script, 0, &mut files, &mut order, &mut HashMap::new())?;
    Ok((files, order))
}

/// A name that is not of the script: whoever knows the engine can tell whether it has it.
#[derive(Clone, Debug, PartialEq)]
pub struct Asked {
    pub name: Rc<str>,
    pub what: Ask,
    pub line: usize,
    /// The file used by the script this is in (`None`: the script's own).
    pub file: Option<Rc<str>>,
}

/// What is asked of an engine's name.
#[derive(Clone, Debug, PartialEq)]
pub enum Ask {
    /// `name`
    Value,
    /// `name(...)`, with this many values
    Call(usize),
    /// `name.member`
    Member(Rc<str>),
    /// `name.member = ...`
    Change(Rc<str>),
    /// `name.member(...)`, with this many values
    Method(Rc<str>, usize),
}

/// Everything a script asks of the engine, in the order of the lines.
pub fn asked(script: &Script) -> Vec<Asked> {
    let mut asked = vec![];
    if compile_and(script, Some(&mut asked)).is_err() {
        asked.clear();
    }
    asked.sort_by_key(|a| (a.file.clone(), a.line));
    asked
}

/// Prepares a script to run. Also gives what is certainly wrong in it, though it only matters
/// if the game gets there.
pub(crate) fn compile(script: &Script) -> Result<(Program, Vec<CryoError>), CryoError> {
    compile_and(script, None)
}

fn compile_and(script: &Script, asked: Option<&mut Vec<Asked>>) -> Result<(Program, Vec<CryoError>), CryoError> {
    let (files, order) = collect(script)?;
    let mut p = Program {
        files: files.iter().map(|f| f.name.clone()).collect(),
        fields: vec![],
        funcs: vec![],
        named: HashMap::new(),
        events: HashMap::new(),
        states: vec![],
        globals: vec![],
        blank: Func::default(),
    };

    // where everything will be
    let mut fields: Vec<HashMap<&str, u32>> = files.iter().map(|_| HashMap::new()).collect();
    let mut funcs = fields.clone();
    let mut owner: HashMap<&str, usize> = HashMap::new();
    let mut count = 0;
    let twice = |name: &str, line: usize, file: usize, other: usize| {
        let (a, b) = (p.files[file].clone(), p.files[other].clone());
        // (told where the person can see it: in the script, or in the file that uses the other)
        let there = b.as_deref().or(a.as_deref()).unwrap_or_default().to_string();
        CryoError {
            line: if a.is_some() && b.is_none() { 1 } else { line },
            message: tr!("`{name}` is also declared in `{there}`", "`{name}` também está em `{there}`"),
            file: if b.is_none() { None } else { a },
        }
    };
    for &n in &order {
        for f in &files[n].script.fields {
            if let Some(other) = owner.insert(&f.name, n) {
                return Err(twice(&f.name, f.line, n, other));
            }
            fields[n].insert(&f.name, count);
            count += 1;
        }
    }
    // functions in the order of the text, whatever the table they come from
    let mut list: Vec<(usize, &Func_)> = vec![];
    for &n in &order {
        let mut own: Vec<&Func_> = files[n].script.funcs.values().collect();
        own.sort_by(|a, b| (a.line, &a.name).cmp(&(b.line, &b.name)));
        for f in own {
            if let Some(other) = owner.insert(&f.name, n) {
                if other != n {
                    return Err(twice(&f.name, f.line, n, other));
                }
            }
            funcs[n].insert(&f.name, list.len() as u32);
            p.named.insert(Rc::from(f.name.as_str()), list.len() as u32);
            list.push((n, f));
        }
    }
    for &n in &order {
        let mut own: Vec<&Func_> = files[n].script.handlers.values().collect();
        own.sort_by(|a, b| (a.line, &a.name).cmp(&(b.line, &b.name)));
        for f in own {
            p.events.entry(Rc::from(f.name.as_str())).or_default().push(list.len() as u32);
            list.push((n, f));
        }
        if let (Some(st), true) = (files[n].script.states.first(), n != 0) {
            return Err(CryoError {
                line: st.line,
                message: tr!(
                    "a file used by others cannot have states: they belong to the script itself",
                    "um arquivo usado por outros não pode ter estados: eles são do próprio script"
                ),
                file: p.files[n].clone(),
            });
        }
    }
    for st in &script.states {
        let mut own: Vec<&Func_> = st.handlers.values().collect();
        own.sort_by(|a, b| (a.line, &a.name).cmp(&(b.line, &b.name)));
        let events = own.iter().enumerate().map(|(i, f)| (Rc::from(f.name.as_str()), (list.len() + i) as u32)).collect();
        list.extend(own.into_iter().map(|f| (0, f)));
        p.states.push(State { name: Rc::from(st.name.as_str()), events });
    }

    let mut r = Resolver::new(&p.files);
    r.asked = asked;
    r.params = list.iter().map(|(_, f)| f.params.len()).collect();
    r.states = script.states.iter().map(|s| s.name.as_str()).collect();
    let mut out_fields = vec![];
    for &n in &order {
        r.look_from(n, &files[n].sees, &fields, &funcs);
        for f in &files[n].script.fields {
            out_fields.push(Field {
                name: Rc::from(f.name.as_str()),
                ty: f.ty,
                default: r.expr(&f.default),
                is_prop: f.is_prop,
                at: place_in(n, f.line),
            });
        }
    }
    let mut out_funcs = vec![];
    let mut now = usize::MAX;
    for (n, f) in &list {
        if now != *n {
            r.look_from(*n, &files[*n].sees, &fields, &funcs);
            now = *n;
        }
        out_funcs.push(r.func(f));
    }
    let Resolver { globals, mut errors, .. } = r;
    let mut globals: Vec<(Rc<str>, u32)> = globals.into_iter().collect();
    globals.sort_by_key(|(_, i)| *i);
    p.globals = globals.into_iter().map(|(name, _)| (name, OnceCell::new())).collect();
    p.fields = out_fields;
    p.funcs = out_funcs;
    errors.sort_by_key(|e| (e.file.clone(), e.line));
    Ok((p, errors))
}

/// Prepares an expression that sees what a statement sees: the condition of a breakpoint.
pub(crate) fn condition(p: &Program, func: &Func, seen: u32, e: &Expr) -> E {
    let mut r = Resolver::new(&p.files);
    r.fields = p.fields.iter().enumerate().map(|(i, f)| (&*f.name, i as u32)).collect();
    r.funcs = p.named.iter().map(|(k, v)| (&**k, *v)).collect();
    r.params = p.funcs.iter().map(|f| f.params.len()).collect();
    r.by_name = true;
    r.vars = func.vars.clone();
    let mut scope: Vec<Visible> = vec![];
    for var in func.seen_from(seen) {
        let name = &func.vars[var as usize].name;
        if !scope.iter().any(|v| v.name == *name) {
            scope.push(Visible { name: name.clone(), var });
        }
    }
    r.scopes = vec![scope];
    r.expr(e)
}

impl Func {
    /// The variables that a statement sees, the last declared first.
    pub fn seen_from(&self, seen: u32) -> impl Iterator<Item = u32> + '_ {
        let known = |i: u32| (i != NONE).then_some(i);
        std::iter::successors(known(seen), move |i| known(self.vars[*i as usize].before))
    }
}

type Func_ = crate::ast::Func;

struct Visible {
    name: Rc<str>,
    var: u32,
}

struct Resolver<'a> {
    fields: HashMap<&'a str, u32>,
    funcs: HashMap<&'a str, u32>,
    /// How many parameters each function has.
    params: Vec<usize>,
    states: Vec<&'a str>,
    file: usize,
    globals: HashMap<Rc<str>, u32>,
    // of the function being prepared
    scopes: Vec<Vec<Visible>>,
    vars: Vec<Var>,
    seen: u32,
    live: u32,
    most: u32,
    errors: Vec<CryoError>,
    names: &'a [Option<Rc<str>>],
    /// What is not of the script is asked by its name, instead of by its number in the program.
    by_name: bool,
    /// Where to write down what is asked of the engine.
    asked: Option<&'a mut Vec<Asked>>,
}

impl<'a> Resolver<'a> {
    fn new(names: &'a [Option<Rc<str>>]) -> Self {
        Resolver {
            fields: HashMap::new(),
            funcs: HashMap::new(),
            params: vec![],
            states: vec![],
            file: 0,
            globals: HashMap::new(),
            scopes: vec![],
            vars: vec![],
            seen: NONE,
            live: 0,
            most: 0,
            errors: vec![],
            names,
            by_name: false,
            asked: None,
        }
    }

    fn ask(&mut self, name: &str, what: impl FnOnce() -> Ask, line: usize) {
        if let Some(list) = &mut self.asked {
            list.push(Asked { name: Rc::from(name), what: what(), line, file: self.names[self.file].clone() });
        }
    }

    /// The name of an engine's object: `input` in `input.down("w")`.
    fn engine_name<'e>(&self, e: &'e Expr) -> Option<&'e str> {
        match &e.kind {
            ExprKind::Ident(name) if self.asked.is_some() => {
                let own = self.find(name).is_some() || self.fields.contains_key(name.as_str()) || constant(name).is_some();
                (!own).then_some(name)
            }
            _ => None,
        }
    }

    /// What a file sees: its own names, and those of the files it uses.
    fn look_from(&mut self, file: usize, sees: &[usize], fields: &[HashMap<&'a str, u32>], funcs: &[HashMap<&'a str, u32>]) {
        self.file = file;
        let all = |names: &[HashMap<&'a str, u32>]| sees.iter().flat_map(|n| names[*n].iter().map(|(k, v)| (*k, *v))).collect();
        self.fields = all(fields);
        self.funcs = all(funcs);
    }

    fn at(&self, line: usize) -> At {
        place_in(self.file, line)
    }

    fn wrong(&mut self, line: usize, message: String) {
        self.errors.push(CryoError { line, message, file: self.names[self.file].clone() });
    }

    fn func(&mut self, f: &Func_) -> Func {
        self.scopes = vec![vec![]];
        self.vars = vec![];
        self.seen = NONE;
        (self.live, self.most) = (0, 0);
        for p in &f.params {
            self.declare(&p.name, p.ty, false);
        }
        let body = self.statements(&f.body);
        self.scopes.clear();
        Func {
            name: Rc::from(f.name.as_str()),
            params: f.params.clone(),
            typed: f.params.iter().any(|p| p.ty.is_some()),
            ret: f.ret,
            body,
            at: self.at(f.line),
            slots: self.most as usize,
            vars: std::mem::take(&mut self.vars),
        }
    }

    /// A new variable in the block being read; one with the same name there gives it its place.
    fn declare(&mut self, name: &str, ty: Option<Type>, mutable: bool) -> (u32, u32) {
        let depth = self.scopes.len() as u32;
        let var = self.vars.len() as u32;
        let scope = self.scopes.last_mut().expect("variables are declared inside a function");
        let slot = match scope.iter_mut().find(|v| *v.name == *name) {
            Some(v) => {
                let slot = self.vars[v.var as usize].slot;
                v.var = var;
                slot
            }
            None => {
                scope.push(Visible { name: Rc::from(name), var });
                self.live += 1;
                self.most = self.most.max(self.live);
                self.live - 1
            }
        };
        self.vars.push(Var { name: Rc::from(name), slot, ty, mutable, depth, before: self.seen });
        self.seen = var;
        (slot, var)
    }

    fn find(&self, name: &str) -> Option<u32> {
        self.scopes.iter().rev().find_map(|s| s.iter().find(|v| *v.name == *name).map(|v| v.var))
    }

    fn global(&mut self, name: &str) -> u32 {
        if let Some(i) = self.globals.get(name) {
            return *i;
        }
        let i = self.globals.len() as u32;
        self.globals.insert(Rc::from(name), i);
        i
    }

    /// The statements of a block that has its own variables. `first`: what it begins with.
    fn block<T>(&mut self, stmts: &[Stmt], first: impl FnOnce(&mut Self) -> T) -> (T, Body) {
        let (seen, live) = (self.seen, self.live);
        self.scopes.push(vec![]);
        let given = first(self);
        let body = self.statements(stmts);
        self.scopes.pop();
        (self.seen, self.live) = (seen, live);
        (given, body)
    }

    fn body(&mut self, stmts: &[Stmt]) -> Body {
        self.block(stmts, |_| ()).1
    }

    fn statements(&mut self, stmts: &[Stmt]) -> Body {
        stmts
            .iter()
            .map(|s| {
                let seen = self.seen;
                S { kind: self.statement(s), at: self.at(s.line), seen }
            })
            .collect()
    }

    fn statement(&mut self, s: &Stmt) -> Do {
        match &s.kind {
            StmtKind::Decl { name, ty, value, mutable } => {
                let value = self.expr(value);
                let (slot, var) = self.declare(name, *ty, *mutable);
                Do::Declare { slot, var, ty: *ty, value }
            }
            StmtKind::Assign { target, op, value } => {
                let value = self.expr(value);
                if let ExprKind::Ident(name) = &target.kind {
                    match (self.find(name), self.fields.get(name.as_str())) {
                        (Some(var), _) => {
                            let v = &self.vars[var as usize];
                            if v.mutable {
                                return Do::SetLocal { slot: v.slot, var, ty: v.ty, op: *op, value };
                            }
                            self.wrong(target.line, immutable(name));
                        }
                        (None, Some(field)) => return Do::SetField { field: *field, op: *op, value },
                        _ => self.wrong(target.line, not_declared(name)),
                    }
                }
                Do::Set(Box::new((self.target(target), *op, value)))
            }
            StmtKind::If { cond, then, otherwise } => {
                let cond = self.expr(cond);
                let then = self.body(then);
                let otherwise = otherwise.as_ref().map(|o| self.body(o)).unwrap_or_default();
                Do::If(Box::new((cond, then, otherwise)))
            }
            StmtKind::While { cond, body } => Do::While(Box::new((self.expr(cond), self.body(body)))),
            StmtKind::ForRange { var, from, to, body } => {
                let (from, to) = (self.expr(from), self.expr(to));
                let ((slot, _), body) = self.block(body, |r| r.declare(var, None, false));
                Do::ForRange { slot, run: Box::new((from, to, body)) }
            }
            StmtKind::ForEach { var, iter, body } => {
                let iter = self.expr(iter);
                let ((slot, _), body) = self.block(body, |r| r.declare(var, None, false));
                Do::ForEach { slot, run: Box::new((iter, body)) }
            }
            StmtKind::Match { value, arms, otherwise } => Do::Match(Box::new(Match {
                value: self.expr(value),
                arms: arms.iter().map(|(values, body)| (values.iter().map(|v| self.expr(v)).collect(), self.body(body))).collect(),
                otherwise: otherwise.as_ref().map(|o| self.body(o)),
            })),
            StmtKind::Goto(name) => {
                let state = self.states.iter().position(|s| s == name).map(|i| i as u32);
                if state.is_none() {
                    self.wrong(s.line, no_state(name));
                }
                Do::Goto(state, Rc::from(name.as_str()))
            }
            StmtKind::Return(e) => Do::Return(e.as_ref().map(|e| self.expr(e))),
            StmtKind::Break => Do::Break,
            StmtKind::Continue => Do::Continue,
            StmtKind::Expr(e) => Do::Expr(self.expr(e)),
        }
    }

    fn target(&mut self, e: &Expr) -> Target {
        let kind = match &e.kind {
            ExprKind::Ident(name) => match (self.find(name), self.fields.get(name.as_str())) {
                (Some(var), _) => To::Var(var),
                (None, Some(field)) => To::Field(*field),
                _ => To::Global(self.global(name)),
            },
            ExprKind::Member(obj, name) => match &obj.kind {
                // a coordinate of a vector is changed in the place the vector is in
                ExprKind::Ident(_) | ExprKind::Member(..) | ExprKind::Index(..) => {
                    if let Some(object) = self.engine_name(obj) {
                        self.ask(object, || Ask::Change(Rc::from(name.as_str())), e.line);
                    }
                    To::MemberOf(Box::new(self.target(obj)), Name::new(name))
                }
                _ => To::Member(self.expr(obj), Name::new(name)),
            },
            ExprKind::Index(obj, index) => To::Index(Box::new((self.expr(obj), self.expr(index)))),
            _ => To::Nothing,
        };
        Target { kind, at: self.at(e.line) }
    }

    fn exprs(&mut self, list: &[Expr]) -> Box<[E]> {
        list.iter().map(|e| self.expr(e)).collect()
    }

    fn two(&mut self, a: &Expr, b: &Expr) -> Box<(E, E)> {
        Box::new((self.expr(a), self.expr(b)))
    }

    fn expr(&mut self, e: &Expr) -> E {
        let kind = match &e.kind {
            ExprKind::Num(n) => X::Num(*n),
            ExprKind::Str(s) => X::Const(Value::Text(s.clone())),
            ExprKind::Bool(b) => X::Const(Value::Bool(*b)),
            ExprKind::Nil => X::Const(Value::Nil),
            ExprKind::Ident(name) => match (self.find(name), self.fields.get(name.as_str())) {
                (Some(var), _) => X::Local(self.vars[var as usize].slot),
                (None, Some(field)) => X::Field(*field),
                _ => match constant(name) {
                    Some(n) => X::Num(n),
                    None if self.by_name => X::Named(Rc::from(name.as_str())),
                    None => {
                        self.ask(name, || Ask::Value, e.line);
                        X::Global(self.global(name))
                    }
                },
            },
            ExprKind::Interp(parts) => X::Interp(self.exprs(parts)),
            ExprKind::List(items) => X::List(self.exprs(items)),
            ExprKind::Map(pairs) => X::Map(
                pairs
                    .iter()
                    .map(|(k, v)| {
                        let key = match &k.kind {
                            ExprKind::Str(s) => s.clone(),
                            ExprKind::Num(n) => Rc::from(fmt_num(*n)),
                            // (the reader only makes the two above)
                            _ => Rc::from(""),
                        };
                        (key, self.expr(v))
                    })
                    .collect(),
            ),
            ExprKind::Neg(a) => match self.expr(a) {
                E { kind: X::Num(n), .. } => X::Num(-n),
                a => X::Neg(Box::new(a)),
            },
            ExprKind::Not(a) => X::Not(Box::new(self.expr(a))),
            ExprKind::Ternary(c, a, b) => X::Ternary(Box::new((self.expr(c), self.expr(a), self.expr(b)))),
            ExprKind::Binary(op, a, b) => {
                let ab = self.two(a, b);
                match op {
                    BinOp::And => X::And(ab),
                    BinOp::Or => X::Or(ab),
                    BinOp::Coalesce => X::Coalesce(ab),
                    BinOp::Eq | BinOp::Ne | BinOp::Lt | BinOp::Le | BinOp::Gt | BinOp::Ge => X::Compare(*op, ab),
                    _ => match (&ab.0.kind, &ab.1.kind) {
                        (X::Num(x), X::Num(y)) => match crate::builtins::math(*op, *x, *y, 0) {
                            Ok(n) => X::Num(n),
                            Err(_) => X::Math(*op, ab),
                        },
                        _ => X::Math(*op, ab),
                    },
                }
            }
            ExprKind::Member(obj, name) => {
                if let Some(object) = self.engine_name(obj) {
                    self.ask(object, || Ask::Member(Rc::from(name.as_str())), e.line);
                }
                X::Member(Box::new(self.expr(obj)), Name::new(name))
            }
            ExprKind::Index(obj, index) => X::Index(self.two(obj, index)),
            ExprKind::Call(callee, args) => match &callee.kind {
                ExprKind::Ident(name) => self.call(name, args, e.line),
                ExprKind::Member(obj, name) => {
                    if let Some(object) = self.engine_name(obj) {
                        self.ask(object, || Ask::Method(Rc::from(name.as_str()), args.len()), e.line);
                    }
                    X::CallMethod(Box::new(Call {
                        on: self.expr(obj),
                        name: Rc::from(name.as_str()),
                        method: Method::named(name),
                        args: self.exprs(args),
                    }))
                }
                _ => X::NotAFunction,
            },
        };
        E { kind, at: self.at(e.line) }
    }

    fn call(&mut self, name: &str, args: &[Expr], line: usize) -> X {
        let given = self.exprs(args);
        // the script's own functions come first
        if let Some(f) = self.funcs.get(name).copied() {
            let wanted = self.params[f as usize];
            if wanted != given.len() {
                self.wrong(line, wrong_count(name, wanted, given.len()));
            }
            return X::CallFn(f, given);
        }
        self.ask(name, || Ask::Call(given.len()), line);
        let Some(fun) = Fun::named(name) else { return X::CallEngine(Rc::from(name), given) };
        let pair = |list: Box<[E]>| {
            let mut l = list.into_vec().into_iter();
            l.next().zip(l.next())
        };
        let triple = |list: Box<[E]>| {
            let mut l = list.into_vec().into_iter();
            l.next().zip(l.next()).zip(l.next()).map(|((a, b), c)| Box::new((a, b, c)))
        };
        match (given.len(), of_one(fun), of_two(fun), of_three(fun)) {
            (1, Some(g), ..) => {
                if let Some(a) = given.into_vec().pop() {
                    return X::Of1(g, fun, Box::new(a));
                }
            }
            (2, _, Some(g), _) => {
                if let Some(ab) = pair(given) {
                    return X::Of2(g, fun, Box::new(ab));
                }
            }
            (3, _, _, Some(g)) => {
                if let Some(abc) = triple(given) {
                    return X::Of3(g, fun, abc);
                }
            }
            (3, ..) if fun == Fun::Vec3 => {
                if let Some(abc) = triple(given) {
                    return X::Vec3(abc);
                }
            }
            _ => return X::CallFun(fun, given),
        }
        X::NotAFunction
    }
}

pub(crate) fn constant(name: &str) -> Option<f64> {
    Some(match name {
        "PI" => std::f64::consts::PI,
        "TAU" => std::f64::consts::TAU,
        "E" => std::f64::consts::E,
        _ => return None,
    })
}

pub(crate) fn immutable(name: &str) -> String {
    tr!(
        "`{name}` is immutable (`let`); declare it with `var` to change it",
        "`{name}` não muda (`let`); declare com `var` para poder mudar"
    )
}

/// (of an assignment)
pub(crate) fn not_declared(name: &str) -> String {
    tr!("variable `{name}` was not declared", "a variável `{name}` não foi declarada")
}

pub(crate) fn no_state(name: &str) -> String {
    tr!("there is no state `{name}` in this script", "não há o estado `{name}` neste script")
}

pub(crate) fn wrong_count(name: &str, wanted: usize, given: usize) -> String {
    tr!("`{name}` expects {wanted} argument(s), but got {given}", "`{name}` espera {wanted} argumento(s), mas recebeu {given}")
}
