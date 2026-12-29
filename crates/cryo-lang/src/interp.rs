//! Runs Cryo scripts.

use crate::ast::*;
use crate::builtins::{binary, compare, index, key_of, map_insert, math, method, out_of_range, push_text, Fun};
use crate::code::{self, At, Body, Do, Name, Program, Target, To, E, S, X};
use crate::value::{Map, Shared};
use crate::{CryoError, Value};
use std::collections::BTreeMap;
use std::rc::Rc;
use std::sync::atomic::{AtomicU64, Ordering};

static NEXT_RNG_SEED: AtomicU64 = AtomicU64::new(1);

fn next_rng_seed() -> u64 {
    let mut z = NEXT_RNG_SEED.fetch_add(1, Ordering::Relaxed).wrapping_mul(0x9E3779B97F4A7C15);
    z = (z ^ (z >> 30)).wrapping_mul(0xBF58476D1CE4E5B9);
    z = (z ^ (z >> 27)).wrapping_mul(0x94D049BB133111EB);
    let s = z ^ (z >> 31);
    if s == 0 { 0x9E3779B97F4A7C15 } else { s }
}

/// Bridge between the script and the engine. Everything Cryo does not know
/// (entities, `input`, `scene`, `log`...) is resolved here.
pub trait Host {
    /// Global names such as `self`, `input`, `scene`, `time`. The answer for an object is kept:
    /// it is asked for once.
    fn global(&mut self, name: &Rc<str>) -> Option<Value>;
    fn get_member(&mut self, target: &Value, name: &str) -> Result<Value, String>;
    fn set_member(&mut self, target: &Value, name: &str, value: Value) -> Result<(), String>;
    /// `target = None` for global functions (`log(...)`).
    fn call(&mut self, target: Option<&Value>, name: &str, args: &[Value])
        -> Result<Value, String>;
}

/// Empty host: useful for tests and for evaluating `prop` defaults.
pub struct NullHost {
    pub logs: Vec<String>,
}

impl NullHost {
    pub fn new() -> Self {
        NullHost { logs: vec![] }
    }
}

impl Default for NullHost {
    fn default() -> Self {
        Self::new()
    }
}

fn no_member(kind: &str, name: &str) -> String {
    tr!("`{kind}` has no member `{name}`", "`{kind}` não tem `{name}`")
}

impl Host for NullHost {
    fn global(&mut self, _name: &Rc<str>) -> Option<Value> {
        None
    }
    fn get_member(&mut self, target: &Value, name: &str) -> Result<Value, String> {
        Err(no_member(target.type_name(), name))
    }
    fn set_member(&mut self, target: &Value, name: &str, _v: Value) -> Result<(), String> {
        Err(no_member(target.type_name(), name))
    }
    fn call(&mut self, target: Option<&Value>, name: &str, args: &[Value]) -> Result<Value, String> {
        if target.is_none() && name == "log" {
            let parts: Vec<String> = args.iter().map(|a| a.to_string()).collect();
            self.logs.push(parts.join(" "));
            return Ok(Value::Nil);
        }
        Err(tr!("unknown function `{name}`", "função desconhecida: `{name}`"))
    }
}

/// Built-in functions (also used by the editor's syntax highlighting). `log` is the engine's.
pub fn builtins() -> impl Iterator<Item = &'static str> {
    Fun::ALL.iter().copied().chain(["log"])
}

/// The methods of texts, lists, maps and vectors, by the name of the type.
pub fn methods() -> impl Iterator<Item = (&'static str, &'static [&'static str])> {
    crate::builtins::METHODS.into_iter()
}

pub fn is_builtin(name: &str) -> bool {
    name == "log" || Fun::named(name).is_some()
}

/// Statement limit per event call: stops an infinite `while` from freezing the editor.
const BUDGET: u64 = 2_000_000;
const MAX_DEPTH: usize = 120;
/// How much of the stack a script may use, in bytes. (Programs have 8 MB, on Windows too: see
/// `.cargo/config.toml`; threads have 2 MB.)
const MAX_STACK: usize = 1_000_000;

/// One moment of a script recorded at a breakpoint: what the debugger shows.
#[derive(Clone, Debug, PartialEq)]
pub struct Snapshot {
    /// The file used by the script this is in (`None`: the script's own).
    pub file: Option<Rc<str>>,
    pub line: usize,
    /// The functions and handlers being run, outermost first.
    pub stack: Vec<String>,
    /// Local variables (innermost last), as text.
    pub locals: Vec<(String, String)>,
    /// The script's `prop` and `var` fields, as text.
    pub fields: Vec<(String, String)>,
    pub state: String,
}

/// Where a script stops for the debugger.
#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub struct Breakpoint {
    /// The file used by the script it is in (`None`: the script's own).
    pub file: Option<String>,
    pub line: usize,
    /// What must be true to stop there (`health < 10`). Empty: always.
    pub condition: String,
}

/// Breakpoints of one script instance and what was recorded when one was reached: every
/// statement from the breakpoint to the end of that event, so the debugger can step through
/// it while the game waits.
#[derive(Debug, Default)]
pub struct DebugHook {
    points: BTreeMap<At, Option<Rc<Result<Expr, String>>>>,
    pub trace: Vec<Snapshot>,
    /// A trace is complete and waiting for the debugger.
    pub hit: bool,
    /// Why the condition of the breakpoint could not be checked (it stops there all the same).
    pub note: Option<String>,
    tracing: bool,
    /// A condition is being checked: what it calls does not stop anywhere.
    asking: bool,
}

/// Most statements recorded after a breakpoint.
const TRACE_MAX: usize = 400;

fn describe(v: &Value) -> String {
    let mut t = match v {
        Value::Text(s) => format!("\"{s}\""),
        v => v.to_string(),
    };
    if t.chars().count() > 120 {
        t = t.chars().take(117).collect::<String>() + "...";
    }
    t
}

/// The state (`state idle { ... }`) a script is in, and its luck.
pub(crate) struct State {
    pub(crate) rng: u64,
    /// Seconds since the state began.
    pub(crate) time: f64,
    /// By number and name, once the script has started.
    current: Option<(u32, Rc<str>)>,
}

impl State {
    pub(crate) fn name(&self) -> &str {
        self.current.as_ref().map(|(_, name)| &**name).unwrap_or("")
    }
}

/// A script instance attached to an entity.
pub struct Instance {
    pub script: Rc<Script>,
    program: Rc<Program>,
    /// `None` until the field gets its first value.
    fields: Vec<Option<Value>>,
    /// The first value of each field; `nil` for lists and maps, which change inside.
    first: Vec<Value>,
    /// Where variables live while an event runs (kept to be used again).
    vars: Vec<Value>,
    /// Breakpoints and the recording of the last one reached (the editor's debugger).
    pub debug: Option<Box<DebugHook>>,
    state: State,
}

impl Instance {
    /// Creates the instance by evaluating the initial values of `prop` and `var`.
    pub fn new(script: Rc<Script>, host: &mut dyn Host) -> Result<Self, CryoError> {
        let program = script.program()?;
        let mut inst = Instance::blank(script, program.clone(), next_rng_seed());
        for (i, f) in program.fields.iter().enumerate() {
            let v = inst.run(host, |ex| ex.eval(&f.default)).map_err(|stop| match *stop {
                Stop::Error { at, message } => program.error(at, message),
                Stop::Goto => program.error(
                    f.at,
                    tr!(
                        "`goto` cannot be used to give a field its first value",
                        "`goto` não pode ser usado para dar o primeiro valor de um campo"
                    ),
                ),
            })?;
            check_field(f, &v, f.at).map_err(|e| inst.error(e))?;
            inst.first[i] = plain(&v);
            inst.fields[i] = Some(v);
        }
        Ok(inst)
    }

    fn blank(script: Rc<Script>, program: Rc<Program>, rng: u64) -> Instance {
        let n = program.fields.len();
        Instance {
            script,
            program,
            fields: vec![None; n],
            first: vec![Value::Nil; n],
            vars: vec![],
            debug: None,
            state: State { rng, time: 0.0, current: None },
        }
    }

    pub fn has_handler(&self, event: &str) -> bool {
        self.program.events.contains_key(event)
            || self.program.states.iter().any(|s| s.events.contains_key(event))
            || (event == "start" && !self.program.states.is_empty())
    }

    /// Name of the current `state` (empty when the script has none).
    pub fn state_name(&self) -> &str {
        self.state.name()
    }

    /// The value of a `prop` or `var`.
    pub fn field(&self, name: &str) -> Option<&Value> {
        let i = self.program.fields.iter().position(|f| *f.name == *name)?;
        self.fields[i].as_ref()
    }

    /// The files whose code this script runs, besides its own.
    pub fn uses(&self) -> impl Iterator<Item = &str> {
        self.program.files.iter().filter_map(|f| f.as_deref())
    }

    /// Sets the value of a `prop` (from the Inspector), respecting the declared type.
    pub fn set_prop(&mut self, name: &str, value: Value) -> Result<(), CryoError> {
        let Some(i) = self.program.fields.iter().position(|f| *f.name == *name) else {
            return Ok(()); // old prop that no longer exists in the script
        };
        let f = &self.program.fields[i];
        check_field(f, &value, f.at).map_err(|e| self.error(e))?;
        self.fields[i] = Some(value);
        Ok(())
    }

    /// Goes on with a new version of the script, as saved while the game plays. Fields keep
    /// their values, unless the new version gives them another first value and they still had the
    /// old one: that is how a number is tuned without stopping. `keep` says which ones were set
    /// from outside (the Inspector) and are not to follow the script.
    pub fn reload(&mut self, script: Rc<Script>, host: &mut dyn Host, keep: impl Fn(&str) -> bool) -> Result<(), CryoError> {
        let mut new = Instance::new(script, host)?;
        for (i, f) in new.program.fields.iter().enumerate() {
            let Some(old) = self.program.fields.iter().position(|o| o.name == f.name) else { continue };
            let Some(value) = self.fields[old].clone() else { continue };
            let untouched = plain(&value) == self.first[old] && !holds(&value) && !keep(&f.name);
            if (untouched && new.first[i] != self.first[old]) || check_field(f, &value, f.at).is_err() {
                continue;
            }
            new.fields[i] = Some(value);
        }
        new.state.rng = self.state.rng;
        if let Some((_, name)) = &self.state.current {
            match new.program.states.iter().position(|s| s.name == *name) {
                Some(i) => {
                    new.state.current = Some((i as u32, name.clone()));
                    new.state.time = self.state.time;
                }
                None => new.begin(host)?,
            }
        }
        *self = new;
        Ok(())
    }

    /// Runs something with this instance's fields, from outside of any function.
    fn run<T>(&mut self, host: &mut dyn Host, what: impl FnOnce(&mut Exec) -> R<T>) -> R<T> {
        let program = self.program.clone();
        let mut ex = Exec {
            program: &program,
            host,
            state: &mut self.state,
            fields: std::mem::take(&mut self.fields),
            vars: std::mem::take(&mut self.vars),
            debug: self.debug.take(),
            func: &program.blank,
            base: 0,
            other: Value::Nil,
            result: Value::Nil,
            budget: BUDGET,
            depth: 0,
            lowest: stack_here().saturating_sub(MAX_STACK),
            calls: vec![],
        };
        let r = what(&mut ex);
        let Exec { fields, mut vars, debug, .. } = ex;
        vars.clear();
        (self.fields, self.vars, self.debug) = (fields, vars, debug);
        r
    }

    fn error(&self, stop: Box<Stop>) -> CryoError {
        match *stop {
            Stop::Error { at, message } => self.program.error(at, message),
            // (it ends the event quietly, long before getting here)
            Stop::Goto => CryoError::new(0, "goto"),
        }
    }

    /// Fires an event (`start`, `update`, ...). Undeclared events are ignored.
    pub fn call_event(
        &mut self,
        event: &str,
        args: &[Value],
        host: &mut dyn Host,
    ) -> Result<Value, CryoError> {
        let result = self.run_event(event, args, host);
        // a breakpoint was reached: what was recorded is ready, up to the error if there was one
        if let Some(d) = &mut self.debug {
            if d.tracing {
                d.tracing = false;
                d.hit = true;
            }
        }
        result
    }

    /// Handlers may be declared with fewer parameters than the engine sends;
    /// the extra arguments are simply dropped.
    fn handle(&mut self, func: u32, args: &[Value], host: &mut dyn Host) -> Result<Value, CryoError> {
        let program = self.program.clone();
        let f = &program.funcs[func as usize];
        let r = self.run(host, |ex| {
            ex.vars.extend(args.iter().take(f.params.len()).cloned());
            // (parameters that nobody sent are `nil`, whatever their type)
            ex.enter(func, ex.vars.len(), f.at, true)
        });
        r.map_err(|e| self.error(e))
    }

    fn run_event(&mut self, event: &str, args: &[Value], host: &mut dyn Host) -> Result<Value, CryoError> {
        if event == "update" {
            if let Some(Value::Num(dt)) = args.first() {
                self.state.time += dt;
            }
        }
        let program = self.program.clone();
        let mut result = Value::Nil;
        for f in program.events.get(event).into_iter().flatten() {
            result = self.handle(*f, args, host)?;
        }
        if event == "start" && self.state.current.is_none() && !program.states.is_empty() {
            self.begin(host)?;
        } else if let (Some((st, _)), false) = (&self.state.current, matches!(event, "enter" | "exit")) {
            if let Some(f) = program.states[*st as usize].events.get(event) {
                result = self.handle(*f, args, host)?;
            }
        }
        Ok(result)
    }

    /// The first state declared is where the script begins.
    fn begin(&mut self, host: &mut dyn Host) -> Result<(), CryoError> {
        let program = self.program.clone();
        let Some(first) = program.states.first() else { return Ok(()) };
        self.state.current = Some((0, first.name.clone()));
        self.state.time = 0.0;
        if let Some(f) = first.events.get("enter") {
            self.handle(*f, &[], host)?;
        }
        Ok(())
    }

    /// Calls a script `fn` by name.
    pub fn call_fn(
        &mut self,
        name: &str,
        args: &[Value],
        host: &mut dyn Host,
    ) -> Result<Value, CryoError> {
        let Some(func) = self.program.named.get(name).copied() else {
            return Err(CryoError::new(0, tr!("function `{name}` does not exist in the script", "a função `{name}` não existe no script")));
        };
        let at = self.program.funcs[func as usize].at;
        let r = self.run(host, |ex| {
            ex.vars.extend(args.iter().cloned());
            ex.enter(func, args.len(), at, false)
        });
        match r {
            Err(e) if matches!(*e, Stop::Goto) => Ok(Value::Nil),
            r => r.map_err(|e| self.error(e)),
        }
    }

    /// Where the script stops from now on. (Points in files it does not use are ignored.)
    pub fn set_breakpoints<'b>(&mut self, points: impl IntoIterator<Item = &'b Breakpoint>) {
        let mut hook = self.debug.take().unwrap_or_default();
        hook.points.clear();
        for p in points {
            let Some(file) = self.program.files.iter().position(|f| f.as_deref() == p.file.as_deref()) else { continue };
            let condition = (!p.condition.trim().is_empty())
                .then(|| Rc::new(crate::parser::parse_expr(&p.condition).map_err(|e| e.message)));
            hook.points.insert(code::place_in(file, p.line), condition);
        }
        if !hook.points.is_empty() || hook.tracing || hook.hit {
            self.debug = Some(hook);
        }
    }
}

/// Lists and maps change inside: they are not compared with their first value.
fn plain(v: &Value) -> Value {
    if holds(v) { Value::Nil } else { v.clone() }
}

fn holds(v: &Value) -> bool {
    matches!(v, Value::List(_) | Value::Map(_))
}

/// Evaluates the default values of `prop` fields without needing the engine.
pub fn default_props(script: &Rc<Script>) -> Vec<(String, Option<Type>, Value)> {
    let Ok(program) = script.program() else { return vec![] };
    let mut host = NullHost::new();
    let mut inst = Instance::blank(script.clone(), program.clone(), 1);
    let mut out = vec![];
    for (i, f) in program.fields.iter().enumerate() {
        let v = inst.run(&mut host, |ex| ex.eval(&f.default)).unwrap_or(Value::Nil);
        inst.fields[i] = Some(v.clone());
        if f.is_prop {
            // (those of the script itself before those of the files it uses)
            out.push((code::file_of(f.at) != 0, (f.name.to_string(), f.ty, v)));
        }
    }
    out.sort_by_key(|(used, _)| *used);
    out.into_iter().map(|(_, p)| p).collect()
}

/// How a script stops before its end.
#[derive(Debug)]
pub(crate) enum Stop {
    Error { at: At, message: String },
    /// `goto` leaves the functions it was called from, up to the event.
    Goto,
}

/// (what is wrong is in a box: the answer of every step fits in two registers)
pub(crate) type R<T> = Result<T, Box<Stop>>;

#[cold]
pub(crate) fn stop<T>(at: At, message: String) -> R<T> {
    Err(Box::new(Stop::Error { at, message }))
}

/// `what` is only made when it goes wrong.
#[inline]
fn check_type(ty: Option<Type>, v: &Value, at: At, what: impl FnOnce() -> String) -> R<()> {
    match ty {
        Some(t) if !v.matches(t) => {
            let (what, t, v) = (what(), t.name(), v.type_name());
            stop(at, tr!("{what} expects `{t}`, but got `{v}`", "{what} espera `{t}`, mas recebeu `{v}`"))
        }
        _ => Ok(()),
    }
}

fn check_field(f: &code::Field, v: &Value, at: At) -> R<()> {
    check_type(f.ty, v, at, || {
        let name = &f.name;
        tr!("field `{name}`", "o campo `{name}`")
    })
}

/// How a block of statements ended.
#[derive(Clone, Copy, PartialEq)]
enum Flow {
    Next,
    Break,
    Continue,
    Goto,
    /// With the value left in `Exec::result`.
    Return,
}

/// About where the stack is now.
#[inline(always)]
fn stack_here() -> usize {
    let mark = 0u8;
    std::ptr::from_ref(std::hint::black_box(&mark)) as usize
}

/// What an assignment changes, once found.
enum Place {
    Var(u32),
    Field(u32),
    Global(u32),
    /// A member of an entity or of an engine object.
    Member(Value, Rc<str>),
    Key(Shared<Map>, Rc<str>),
    Slot(Shared<Vec<Value>>, usize),
    /// x, y or z of the vector in a place.
    Axis(Box<Place>, u8),
}

/// `Err(None)`: it is not a number, and was left in `Exec::other`.
type Number = Result<f64, Option<Box<Stop>>>;

struct Exec<'a> {
    program: &'a Program,
    host: &'a mut dyn Host,
    state: &'a mut State,
    fields: Vec<Option<Value>>,
    /// The variables of every function being run, one after the other.
    vars: Vec<Value>,
    debug: Option<Box<DebugHook>>,
    /// The function being run, and where its variables begin.
    func: &'a code::Func,
    base: usize,
    other: Value,
    result: Value,
    budget: u64,
    depth: usize,
    /// The stack does not go below this.
    lowest: usize,
    /// The functions being run (for the debugger).
    calls: Vec<&'a code::Func>,
}

impl<'a> Exec<'a> {
    // ---------- functions ----------

    /// Runs a function whose first `given` arguments are the last values in `vars`.
    fn enter(&mut self, func: u32, given: usize, at: At, event: bool) -> R<Value> {
        let f: &'a code::Func = &self.program.funcs[func as usize];
        let base = self.vars.len() - given;
        if !event && given != f.params.len() {
            return stop(at, code::wrong_count(&f.name, f.params.len(), given));
        }
        if self.depth >= MAX_DEPTH {
            return stop(at, tr!("recursion too deep", "função chamando a si mesma vezes demais"));
        }
        if f.typed {
            for (p, v) in f.params.iter().zip(&self.vars[base..]) {
                check_type(p.ty, v, at, || {
                    let (p, f) = (&p.name, &f.name);
                    tr!("parameter `{p}` of `{f}`", "o parâmetro `{p}` de `{f}`")
                })?;
            }
        }
        self.vars.resize(base + f.slots, Value::Nil);
        let before = (std::mem::replace(&mut self.func, f), std::mem::replace(&mut self.base, base));
        self.depth += 1;
        if self.debug.is_some() {
            self.calls.push(f);
        }
        let flow = self.block(&f.body);
        if self.debug.is_some() {
            self.calls.pop();
        }
        self.depth -= 1;
        (self.func, self.base) = before;
        self.vars.truncate(base);
        let flow = match flow {
            Err(e) if matches!(*e, Stop::Goto) => Flow::Goto,
            other => other?,
        };
        let v = match flow {
            // events end here; a function takes along the expression it was called from
            Flow::Goto if event => return Ok(Value::Nil),
            Flow::Goto => return Err(Box::new(Stop::Goto)),
            Flow::Return => std::mem::replace(&mut self.result, Value::Nil),
            _ => Value::Nil,
        };
        check_type(f.ret, &v, f.at, || {
            let f = &f.name;
            tr!("return value of `{f}`", "o que `{f}` devolve")
        })?;
        Ok(v)
    }

    /// Puts the arguments of a call after the variables, where the function finds them.
    /// Says where they begin.
    #[inline]
    fn push_args(&mut self, args: &[E]) -> R<usize> {
        let base = self.vars.len();
        for a in args {
            let v = self.eval(a)?;
            self.vars.push(v);
        }
        Ok(base)
    }

    // ---------- statements ----------

    /// Is there enough of the stack left for something that may contain itself?
    #[inline(always)]
    fn room(&self, at: At) -> R<()> {
        if stack_here() < self.lowest {
            return stop(at, tr!("calls and expressions nested too deep", "chamadas e expressões aninhadas demais"));
        }
        Ok(())
    }

    #[inline(always)]
    fn block(&mut self, body: &Body) -> R<Flow> {
        match body.first() {
            None => Ok(Flow::Next),
            Some(s) => {
                self.room(s.at)?;
                self.statements(body)
            }
        }
    }

    #[inline(always)]
    fn tick(&mut self, at: At) -> R<()> {
        if self.budget == 0 {
            return stop(
                at,
                tr!(
                    "execution took too long (infinite loop?) — the event was stopped",
                    "demorou demais (repetição sem fim?) — o evento foi interrompido"
                ),
            );
        }
        self.budget -= 1;
        Ok(())
    }

    fn statements(&mut self, body: &[S]) -> R<Flow> {
        for s in body {
            self.tick(s.at)?;
            if self.debug.is_some() {
                self.debug_point(s);
            }
            match &s.kind {
                Do::Expr(e) => {
                    self.eval(e)?;
                }
                Do::Declare { slot, var, ty, value } => {
                    let v = self.eval(value)?;
                    if ty.is_some() {
                        self.check_var(*ty, &v, *var, s.at)?;
                    }
                    *self.local(*slot) = v;
                }
                Do::SetLocal { slot, var, ty, op, value } => {
                    let v = match op {
                        None => self.eval(value)?,
                        Some(op) => {
                            if let Value::Num(a) = *self.local(*slot) {
                                match self.number(value) {
                                    Ok(b) => Value::Num(math(*op, a, b, s.at)?),
                                    Err(None) => binary(*op, &Value::Num(a), &self.take_other(), s.at)?,
                                    Err(Some(e)) => return Err(e),
                                }
                            } else {
                                let a = self.local(*slot).clone();
                                let b = self.eval(value)?;
                                binary(*op, &a, &b, s.at)?
                            }
                        }
                    };
                    if ty.is_some() {
                        self.check_var(*ty, &v, *var, s.at)?;
                    }
                    *self.local(*slot) = v;
                }
                Do::SetField { field, op, value } => {
                    let v = match (op, &self.fields[*field as usize]) {
                        (None, _) => self.eval(value)?,
                        (Some(op), Some(Value::Num(a))) => {
                            let a = *a;
                            match self.number(value) {
                                Ok(b) => Value::Num(math(*op, a, b, s.at)?),
                                Err(None) => binary(*op, &Value::Num(a), &self.take_other(), s.at)?,
                                Err(Some(e)) => return Err(e),
                            }
                        }
                        (Some(op), _) => {
                            let a = self.field(*field, s.at)?;
                            let b = self.eval(value)?;
                            binary(*op, &a, &b, s.at)?
                        }
                    };
                    self.set_field(*field, v, s.at)?;
                }
                Do::Set(set) => {
                    let (target, op, value) = &**set;
                    self.assign(target, *op, value, s.at)?;
                }
                Do::If(parts) => {
                    let (cond, then, otherwise) = &**parts;
                    let body = if self.cond(cond)? { then } else { otherwise };
                    match self.block(body)? {
                        Flow::Next => {}
                        other => return Ok(other),
                    }
                }
                Do::While(parts) => {
                    let (cond, body) = &**parts;
                    while self.cond(cond)? {
                        self.tick(s.at)?;
                        match self.block(body)? {
                            Flow::Next | Flow::Continue => {}
                            Flow::Break => break,
                            other => return Ok(other),
                        }
                    }
                }
                Do::ForRange { slot, run } => {
                    let (from, to, body) = &**run;
                    let a = self.num(from)?.round() as i64;
                    let b = self.num(to)?.round() as i64;
                    for i in a..b {
                        self.tick(s.at)?;
                        *self.local(*slot) = Value::Num(i as f64);
                        match self.block(body)? {
                            Flow::Next | Flow::Continue => {}
                            Flow::Break => break,
                            other => return Ok(other),
                        }
                    }
                }
                Do::ForEach { slot, run } => {
                    let (iter, body) = &**run;
                    for item in self.items(iter)? {
                        self.tick(s.at)?;
                        *self.local(*slot) = item;
                        match self.block(body)? {
                            Flow::Next | Flow::Continue => {}
                            Flow::Break => break,
                            other => return Ok(other),
                        }
                    }
                }
                Do::Match(m) => {
                    if let Some(body) = self.arm(m)? {
                        match self.block(body)? {
                            Flow::Next => {}
                            other => return Ok(other),
                        }
                    }
                }
                Do::Goto(state, name) => {
                    self.goto(*state, name, s.at)?;
                    return Ok(Flow::Goto);
                }
                Do::Return(e) => {
                    self.result = match e {
                        Some(e) => self.eval(e)?,
                        None => Value::Nil,
                    };
                    return Ok(Flow::Return);
                }
                Do::Break => return Ok(Flow::Break),
                Do::Continue => return Ok(Flow::Continue),
            }
        }
        Ok(Flow::Next)
    }

    /// What a `for` goes through: the list as it is now, whatever happens to it meanwhile.
    #[inline(never)]
    fn items(&mut self, e: &E) -> R<Vec<Value>> {
        match self.eval(e)? {
            Value::List(l) => Ok(l.borrow().clone()),
            Value::Map(m) => Ok(m.borrow().keys().map(|k| Value::Text(k.clone())).collect()),
            v => {
                let v = v.type_name();
                stop(
                    e.at,
                    tr!("`for ... in` expects a list or a map, but got `{v}`", "`for ... in` espera uma lista ou um mapa, mas recebeu `{v}`"),
                )
            }
        }
    }

    #[inline(never)]
    fn arm<'m>(&mut self, m: &'m code::Match) -> R<Option<&'m Body>> {
        let v = self.eval(&m.value)?;
        for (values, body) in &m.arms {
            for candidate in values {
                if self.eval(candidate)? == v {
                    return Ok(Some(body));
                }
            }
        }
        Ok(m.otherwise.as_ref())
    }

    /// Leaves the current state (`on exit`) and enters another (`on enter`).
    #[inline(never)]
    fn goto(&mut self, state: Option<u32>, name: &str, at: At) -> R<()> {
        let program = self.program;
        let Some(next) = state else { return stop(at, code::no_state(name)) };
        if let Some((cur, _)) = self.state.current {
            if let Some(f) = program.states[cur as usize].events.get("exit") {
                self.enter(*f, 0, at, true)?;
            }
        }
        let to = &program.states[next as usize];
        self.state.current = Some((next, to.name.clone()));
        self.state.time = 0.0;
        if let Some(f) = to.events.get("enter") {
            self.enter(*f, 0, at, true)?;
        }
        Ok(())
    }

    // ---------- variables and fields ----------

    #[inline(always)]
    fn local(&mut self, slot: u32) -> &mut Value {
        &mut self.vars[self.base + slot as usize]
    }

    #[inline]
    fn check_var(&self, ty: Option<Type>, v: &Value, var: u32, at: At) -> R<()> {
        check_type(ty, v, at, || {
            let name = &self.func.vars[var as usize].name;
            tr!("variable `{name}`", "a variável `{name}`")
        })
    }

    #[inline]
    fn field(&mut self, field: u32, at: At) -> R<Value> {
        match &self.fields[field as usize] {
            Some(v) => Ok(v.clone()),
            None => self.field_too_soon(field, at),
        }
    }

    /// A field read before it has its first value: its name is not of the script yet.
    #[cold]
    fn field_too_soon(&mut self, field: u32, at: At) -> R<Value> {
        let name = &self.program.fields[field as usize].name;
        match code::constant(name) {
            Some(n) => Ok(Value::Num(n)),
            None => self.named(name, at),
        }
    }

    #[inline]
    fn set_field(&mut self, field: u32, v: Value, at: At) -> R<()> {
        let f = &self.program.fields[field as usize];
        if f.ty.is_some() {
            check_field(f, &v, at)?;
        }
        self.fields[field as usize] = Some(v);
        Ok(())
    }

    /// A name that is not of the script: `self`, `input`...
    #[inline]
    fn global(&mut self, global: u32, at: At) -> R<Value> {
        let (name, known) = &self.program.globals[global as usize];
        match known.get() {
            Some(v) => Ok(v.clone()),
            None => {
                let v = self.named(name, at)?;
                if let Value::Object(_) = &v {
                    known.set(v.clone()).ok();
                }
                Ok(v)
            }
        }
    }

    fn named(&mut self, name: &Rc<str>, at: At) -> R<Value> {
        match self.host.global(name) {
            Some(v) => Ok(v),
            None => stop(at, tr!("`{name}` was not declared", "`{name}` não foi declarado")),
        }
    }

    // ---------- assignments ----------

    #[inline(never)]
    fn assign(&mut self, target: &Target, op: Option<BinOp>, value: &E, at: At) -> R<()> {
        self.room(at)?;
        match op {
            None => {
                let v = self.eval(value)?;
                let place = self.place(target)?;
                self.write(place, v, target.at)
            }
            Some(op) => {
                let place = self.place(target)?;
                let a = self.read(&place, target.at)?;
                let b = self.eval(value)?;
                let v = binary(op, &a, &b, at)?;
                self.write(place, v, target.at)
            }
        }
    }

    /// Finds what an assignment changes, evaluating the list, the index... of it just once.
    fn place(&mut self, target: &Target) -> R<Place> {
        let at = target.at;
        let (holder, base, name) = match &target.kind {
            To::Var(var) => return Ok(Place::Var(*var)),
            To::Field(field) => return Ok(Place::Field(*field)),
            To::Global(global) => return Ok(Place::Global(*global)),
            To::Index(oi) => {
                let (obj, idx) = &**oi;
                return match self.eval(obj)? {
                    Value::Map(m) => {
                        let k = self.eval(idx)?;
                        Ok(Place::Key(m, key_of(&k, at)?))
                    }
                    Value::List(l) => {
                        let i = self.num(idx)?;
                        let slot = index(i, l.borrow().len(), at)?;
                        Ok(Place::Slot(l, slot))
                    }
                    other => stop(at, not_indexed(&other)),
                };
            }
            To::Nothing => return stop(at, not_a_target()),
            To::MemberOf(holder, name) => {
                let place = self.place(holder)?;
                let base = self.read(&place, holder.at)?;
                (Some(place), base, name)
            }
            To::Member(obj, name) => (None, self.eval(obj)?, name),
        };
        match base {
            Value::Vec3(_) => match (name.axis, holder) {
                (None, _) => stop(at, no_axis(&name.text)),
                (Some(axis), Some(p)) => Ok(Place::Axis(Box::new(p), axis)),
                (Some(_), None) => stop(at, not_a_target()),
            },
            Value::Entity(_) | Value::Object(_) => Ok(Place::Member(base, name.text.clone())),
            Value::Map(m) => Ok(Place::Key(m, name.text.clone())),
            other => {
                let (name, kind) = (&name.text, other.type_name());
                stop(at, tr!("cannot set `{name}` on `{kind}`", "não dá para mudar `{name}` em `{kind}`"))
            }
        }
    }

    fn read(&mut self, place: &Place, at: At) -> R<Value> {
        match place {
            Place::Var(var) => {
                let slot = self.func.vars[*var as usize].slot;
                Ok(self.local(slot).clone())
            }
            Place::Field(field) => self.field(*field, at),
            Place::Global(global) => self.global(*global, at),
            Place::Member(base, name) => self.host.get_member(base, name).or_else(|m| stop(at, m)),
            Place::Key(m, key) => Ok(m.borrow().get(key).cloned().unwrap_or(Value::Nil)),
            Place::Slot(l, slot) => match l.borrow().get(*slot) {
                Some(v) => Ok(v.clone()),
                None => out_of_range(slot.to_string(), l.borrow().len(), at),
            },
            Place::Axis(p, axis) => match self.read(p, at)? {
                Value::Vec3(v) => Ok(Value::Num(v[*axis as usize])),
                other => stop(at, not_a("vec3", &other)),
            },
        }
    }

    fn write(&mut self, place: Place, v: Value, at: At) -> R<()> {
        match place {
            Place::Var(var) => {
                let info = &self.func.vars[var as usize];
                if !info.mutable {
                    return stop(at, code::immutable(&info.name));
                }
                self.check_var(info.ty, &v, var, at)?;
                *self.local(info.slot) = v;
                Ok(())
            }
            Place::Field(field) => self.set_field(field, v, at),
            Place::Global(global) => stop(at, code::not_declared(&self.program.globals[global as usize].0)),
            Place::Member(base, name) => self.host.set_member(&base, &name, v).or_else(|m| stop(at, m)),
            Place::Key(m, key) => map_insert(&m, key, v, at),
            Place::Slot(l, slot) => {
                let mut list = l.borrow_mut();
                let len = list.len();
                match list.get_mut(slot) {
                    Some(old) => {
                        let old = std::mem::replace(old, v);
                        // (dropped once the list is free again)
                        drop(list);
                        drop(old);
                        Ok(())
                    }
                    None => out_of_range(slot.to_string(), len, at),
                }
            }
            Place::Axis(p, axis) => {
                let Value::Num(n) = v else {
                    let axis = ["x", "y", "z"][axis as usize];
                    return stop(at, tr!("`{axis}` of a vec3 must be `num`", "`{axis}` de um vec3 deve ser `num`"));
                };
                // writes the modified vector back (e.g. self.position.y = 2)
                match self.read(&p, at)? {
                    Value::Vec3(mut a) => {
                        a[axis as usize] = n;
                        self.write(*p, Value::Vec3(a), at)
                    }
                    other => stop(at, not_a("vec3", &other)),
                }
            }
        }
    }

    // ---------- expressions ----------

    fn take_other(&mut self) -> Value {
        std::mem::replace(&mut self.other, Value::Nil)
    }

    fn num(&mut self, e: &E) -> R<f64> {
        match self.number(e) {
            Ok(n) => Ok(n),
            Err(None) => {
                let v = self.take_other();
                stop(e.at, not_a("num", &v))
            }
            Err(Some(s)) => Err(s),
        }
    }

    fn cond(&mut self, e: &E) -> R<bool> {
        match &e.kind {
            X::Compare(op, ab) => {
                let (x, y) = &**ab;
                let a = match self.number(x) {
                    Ok(a) => match self.number(y) {
                        Ok(b) => return Ok(compare(*op, a, b)),
                        Err(None) => return self.compare_any(*op, &Value::Num(a), None, e.at),
                        Err(Some(s)) => return Err(s),
                    },
                    Err(None) => self.take_other(),
                    Err(Some(s)) => return Err(s),
                };
                self.compare_any(*op, &a, Some(y), e.at)
            }
            X::And(ab) => Ok(self.cond(&ab.0)? && self.cond(&ab.1)?),
            X::Or(ab) => Ok(self.cond(&ab.0)? || self.cond(&ab.1)?),
            X::Not(a) => Ok(!self.cond(a)?),
            _ => match self.eval(e)? {
                Value::Bool(b) => Ok(b),
                v => {
                    let v = v.type_name();
                    stop(e.at, tr!("the condition must be `bool`, but it is `{v}`", "a condição deve ser `bool`, mas é `{v}`"))
                }
            },
        }
    }

    /// Compares values that are not two numbers. The second is still to be evaluated, or it is
    /// in `other`.
    fn compare_any(&mut self, op: BinOp, a: &Value, b: Option<&E>, at: At) -> R<bool> {
        let b = match b {
            Some(e) => self.eval(e)?,
            None => self.take_other(),
        };
        match op {
            BinOp::Eq => Ok(*a == b),
            BinOp::Ne => Ok(*a != b),
            _ => binary(op, a, &b, at).map(|v| matches!(v, Value::Bool(true))),
        }
    }

    /// The number an expression gives, without going through a [`Value`] as long as everything
    /// in it is a number.
    fn number(&mut self, e: &E) -> Number {
        match &e.kind {
            X::Num(n) => return Ok(*n),
            X::Local(slot) => {
                if let Value::Num(n) = self.local(*slot) {
                    return Ok(*n);
                }
            }
            X::Field(field) => {
                if let Some(Value::Num(n)) = &self.fields[*field as usize] {
                    return Ok(*n);
                }
            }
            X::Member(obj, Name { axis: Some(axis), .. }) => {
                if let X::Local(slot) = obj.kind {
                    if let Value::Vec3(v) = self.local(slot) {
                        return Ok(v[*axis as usize]);
                    }
                }
            }
            X::Math(op, ab) => {
                let (x, y) = &**ab;
                return match self.number(x) {
                    Ok(a) => match self.number(y) {
                        Ok(b) => math(*op, a, b, e.at).map_err(Some),
                        Err(None) => {
                            let b = self.take_other();
                            self.odd(binary(*op, &Value::Num(a), &b, e.at))
                        }
                        failed => failed,
                    },
                    Err(None) => {
                        let a = self.take_other();
                        let b = self.eval(y).map_err(Some)?;
                        self.odd(binary(*op, &a, &b, e.at))
                    }
                    failed => failed,
                };
            }
            X::Neg(a) => {
                return match self.number(a) {
                    Ok(n) => Ok(-n),
                    Err(None) => {
                        let v = match self.take_other() {
                            Value::Vec3(v) => Ok(Value::Vec3([-v[0], -v[1], -v[2]])),
                            v => {
                                let v = v.type_name();
                                stop(e.at, tr!("cannot negate `{v}`", "não dá para trocar o sinal de `{v}`"))
                            }
                        };
                        self.odd(v)
                    }
                    failed => failed,
                }
            }
            X::Of1(f, fun, a) => {
                return match self.number(a) {
                    Ok(n) => Ok(f(n)),
                    Err(None) => {
                        let v = self.take_other();
                        let v = crate::builtins::call(*fun, &[v], self.state, e.at);
                        self.odd(v)
                    }
                    failed => failed,
                }
            }
            X::Of2(f, fun, ab) => {
                let (x, y) = &**ab;
                let a = match self.number(x) {
                    Ok(a) => match self.number(y) {
                        Ok(b) => return Ok(f(a, b)),
                        Err(None) => [Value::Num(a), self.take_other()],
                        failed => return failed,
                    },
                    Err(None) => [self.take_other(), self.eval(y).map_err(Some)?],
                    failed => return failed,
                };
                let v = crate::builtins::call(*fun, &a, self.state, e.at);
                return self.odd(v);
            }
            X::Of3(f, fun, abc) => {
                return match self.three(abc).map_err(Some)? {
                    Ok([a, b, c]) => Ok(f(a, b, c)),
                    Err(args) => {
                        let v = crate::builtins::call(*fun, &*args, self.state, e.at);
                        self.odd(v)
                    }
                }
            }
            _ => {}
        }
        let v = self.eval(e);
        self.odd(v)
    }

    /// An answer that did not come from numbers alone, though it may be one.
    #[inline]
    fn odd(&mut self, v: R<Value>) -> Number {
        match v {
            Ok(Value::Num(n)) => Ok(n),
            Ok(v) => {
                self.other = v;
                Err(None)
            }
            Err(s) => Err(Some(s)),
        }
    }

    /// Three numbers, or the three values they turned out to be.
    #[inline]
    #[allow(clippy::type_complexity)]
    fn three(&mut self, e: &(E, E, E)) -> R<Result<[f64; 3], Box<[Value; 3]>>> {
        let list = [&e.0, &e.1, &e.2];
        let mut n = [0.0; 3];
        for i in 0..3 {
            match self.number(list[i]) {
                Ok(x) => n[i] = x,
                Err(Some(s)) => return Err(s),
                Err(None) => {
                    let mut all = Box::new(n.map(Value::Num));
                    all[i] = self.take_other();
                    for j in i + 1..3 {
                        all[j] = self.eval(list[j])?;
                    }
                    return Ok(Err(all));
                }
            }
        }
        Ok(Ok(n))
    }

    fn eval(&mut self, e: &E) -> R<Value> {
        match &e.kind {
            X::Num(n) => Ok(Value::Num(*n)),
            X::Const(v) => Ok(v.clone()),
            X::Local(slot) => Ok(self.local(*slot).clone()),
            X::Field(field) => self.field(*field, e.at),
            X::Global(global) => self.global(*global, e.at),
            X::Math(..) | X::Neg(_) | X::Of1(..) | X::Of2(..) | X::Of3(..) => match self.number(e) {
                Ok(n) => Ok(Value::Num(n)),
                Err(None) => Ok(self.take_other()),
                Err(Some(s)) => Err(s),
            },
            X::Compare(..) | X::And(_) | X::Or(_) | X::Not(_) => Ok(Value::Bool(self.cond(e)?)),
            _ => {
                self.room(e.at)?;
                self.compound(e)
            }
        }
    }

    #[inline(never)]
    fn compound(&mut self, e: &E) -> R<Value> {
        let at = e.at;
        match &e.kind {
            X::Member(obj, name) => match &obj.kind {
                // (looked into where it is, without a copy)
                X::Local(slot) => member(self.host, &self.vars[self.base + *slot as usize], name, at),
                X::Field(field) if self.fields[*field as usize].is_some() => match &self.fields[*field as usize] {
                    Some(v) => member(self.host, v, name, at),
                    None => Ok(Value::Nil),
                },
                _ => {
                    let base = self.eval(obj)?;
                    member(self.host, &base, name, at)
                }
            },
            X::CallMethod(call) => {
                // (what it is called on is evaluated before the arguments)
                let on = self.eval(&call.on)?;
                let base = self.push_args(&call.args)?;
                let args = &self.vars[base..];
                let v = match &on {
                    Value::Entity(_) | Value::Object(_) => self.host.call(Some(&on), &call.name, args).or_else(|m| stop(at, m)),
                    _ => method(&on, call.method, &call.name, args, at),
                }?;
                self.vars.truncate(base);
                Ok(v)
            }
            X::CallFn(f, args) => {
                self.push_args(args)?;
                self.enter(*f, args.len(), at, false)
            }
            X::CallFun(f, args) => {
                let base = self.push_args(args)?;
                let v = crate::builtins::call(*f, &self.vars[base..], self.state, at)?;
                self.vars.truncate(base);
                Ok(v)
            }
            X::CallEngine(name, args) => {
                let base = self.push_args(args)?;
                let v = self.host.call(None, name, &self.vars[base..]).or_else(|m| stop(at, m))?;
                self.vars.truncate(base);
                Ok(v)
            }
            X::Vec3(xyz) => match self.three(xyz)? {
                Ok(v) => Ok(Value::Vec3(v)),
                Err(args) => crate::builtins::call(Fun::Vec3, &*args, self.state, at),
            },
            X::Index(oi) => {
                let (obj, idx) = &**oi;
                match self.eval(obj)? {
                    // a missing key reads as nil, so `if m["k"] == nil` works
                    Value::Map(m) => {
                        let k = key_of(&self.eval(idx)?, at)?;
                        let v = m.borrow().get(&k).cloned();
                        Ok(v.unwrap_or(Value::Nil))
                    }
                    base => {
                        let i = self.num(idx)?;
                        match base {
                            Value::List(l) => {
                                let l = l.borrow();
                                Ok(l[index(i, l.len(), at)?].clone())
                            }
                            Value::Text(s) => {
                                let slot = index(i, s.chars().count(), at)?;
                                Ok(s.chars().nth(slot).map(|c| Value::text(c.encode_utf8(&mut [0u8; 4]))).unwrap_or(Value::Nil))
                            }
                            other => stop(at, not_indexed(&other)),
                        }
                    }
                }
            }
            X::Ternary(parts) => {
                let (cond, then, otherwise) = &**parts;
                if self.cond(cond)? {
                    self.eval(then)
                } else {
                    self.eval(otherwise)
                }
            }
            X::Coalesce(ab) => match self.eval(&ab.0)? {
                Value::Nil => self.eval(&ab.1),
                v => Ok(v),
            },
            X::Interp(parts) => {
                let mut out = String::new();
                for part in parts {
                    let v = self.eval(part)?;
                    push_text(&mut out, &v, at)?;
                }
                Ok(Value::text(out))
            }
            X::List(items) => {
                let mut out = Vec::with_capacity(items.len());
                for i in items {
                    out.push(self.eval(i)?);
                }
                Ok(Value::list(out))
            }
            X::Map(pairs) => {
                let mut out = Map::with_capacity(pairs.len());
                for (k, v) in pairs {
                    out.insert(k.clone(), self.eval(v)?);
                }
                Ok(Value::Map(Shared::new(out)))
            }
            X::Named(name) => self.named(name, at),
            X::NotAFunction => stop(at, tr!("this is not a function", "isto não é uma função")),
            // (what `eval` does by itself)
            X::Num(_) | X::Const(_) | X::Local(_) | X::Field(_) | X::Global(_) | X::Neg(_) | X::Math(..) => self.eval(e),
            X::Of1(..) | X::Of2(..) | X::Of3(..) | X::Compare(..) | X::Not(_) | X::And(_) | X::Or(_) => self.eval(e),
        }
    }

    // ---------- the debugger ----------

    /// Records this moment when a breakpoint was reached (or is being traced after one).
    #[cold]
    fn debug_point(&mut self, s: &S) {
        let Some(d) = &self.debug else { return };
        if d.hit || d.asking || d.trace.len() >= TRACE_MAX && d.tracing {
            return;
        }
        let mut note = None;
        if !d.tracing {
            match d.points.get(&s.at).cloned() {
                None => return,
                Some(None) => {}
                Some(Some(condition)) => match self.holds(&condition, s) {
                    Ok(false) => return,
                    Ok(true) => {}
                    Err(e) => note = Some(e),
                },
            }
        }
        // the variables of each block, outermost first, by name
        let mut seen: Vec<(u32, String, String)> = vec![];
        for var in self.func.seen_from(s.seen) {
            let v = &self.func.vars[var as usize];
            if !seen.iter().any(|(depth, name, _)| *depth == v.depth && **name == *v.name) {
                seen.push((v.depth, v.name.to_string(), describe(&self.vars[self.base + v.slot as usize])));
            }
        }
        seen.sort();
        let mut fields: Vec<(String, String)> = self
            .program
            .fields
            .iter()
            .zip(&self.fields)
            .filter_map(|(f, v)| Some((f.name.to_string(), describe(v.as_ref()?))))
            .collect();
        fields.sort();
        let snap = Snapshot {
            file: self.program.files.get(code::file_of(s.at)).cloned().flatten(),
            line: code::line_of(s.at),
            stack: self.calls.iter().map(|f| f.name.to_string()).collect(),
            locals: seen.into_iter().map(|(_, name, value)| (name, value)).collect(),
            fields,
            state: self.state.name().to_string(),
        };
        if let Some(d) = &mut self.debug {
            if !d.tracing {
                d.trace.clear();
                d.note = note;
            }
            d.tracing = true;
            d.trace.push(snap);
        }
    }

    /// Whether the condition of a breakpoint is true here.
    fn holds(&mut self, condition: &Result<Expr, String>, s: &S) -> Result<bool, String> {
        let e = code::condition(self.program, self.func, s.seen, condition.as_ref().map_err(|e| e.clone())?);
        let (budget, other) = (self.budget, self.take_other());
        let vars = self.vars.len();
        if let Some(d) = &mut self.debug {
            d.asking = true;
        }
        let r = self.cond(&e);
        if let Some(d) = &mut self.debug {
            d.asking = false;
        }
        self.vars.truncate(vars);
        (self.budget, self.other) = (budget, other);
        r.map_err(|e| match *e {
            Stop::Error { message, .. } => message,
            Stop::Goto => "goto".into(),
        })
    }
}

/// A member of a value.
fn member(host: &mut dyn Host, base: &Value, name: &Name, at: At) -> R<Value> {
    match base {
        Value::Vec3(v) => match name.axis {
            Some(axis) => Ok(Value::Num(v[axis as usize])),
            None => stop(at, no_axis(&name.text)),
        },
        Value::Entity(_) | Value::Object(_) => host.get_member(base, &name.text).or_else(|m| stop(at, m)),
        Value::Map(m) => Ok(m.borrow().get(&name.text).cloned().unwrap_or(Value::Nil)),
        Value::Nil => {
            let name = &name.text;
            stop(at, tr!("tried to read `{name}` of `nil` (does the entity exist?)", "`{name}` foi lido em `nil` (a entidade existe?)"))
        }
        other => stop(at, no_member(other.type_name(), &name.text)),
    }
}

fn no_axis(name: &str) -> String {
    tr!("`vec3` has no member `{name}` (use x, y or z)", "`vec3` não tem `{name}` (use x, y ou z)")
}

fn not_a_target() -> String {
    tr!("invalid assignment target", "não dá para mudar isto")
}

fn not_indexed(v: &Value) -> String {
    let v = v.type_name();
    tr!("`{v}` cannot be indexed", "`{v}` não aceita índice")
}

fn not_a(wanted: &str, v: &Value) -> String {
    let v = v.type_name();
    tr!("expected `{wanted}`, but got `{v}`", "era para ser `{wanted}`, mas veio `{v}`")
}
