//! Tree-walking interpreter for the Cryo language.

use crate::ast::*;
use crate::CryoError;
use std::cell::RefCell;
use std::collections::{BTreeMap, HashMap};
use std::fmt;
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

const MAX_STR_LEN: usize = 1_000_000;
const MAX_LIST_LEN: usize = 100_000;

/// Runtime value.
#[derive(Clone, Debug)]
pub enum Value {
    Nil,
    Num(f64),
    Bool(bool),
    Text(Rc<str>),
    Vec3([f64; 3]),
    /// Reference to a scene entity (id).
    Entity(u64),
    List(Shared<Vec<Value>>),
    /// Keys are texts (numbers are converted), kept in alphabetical order.
    Map(Shared<BTreeMap<String, Value>>),
    /// Object provided by the engine (`input`, `scene`, `time`...).
    Object(Rc<str>),
}

/// A list or a map, shared by every value that refers to it.
pub struct Shared<T: Holds>(Rc<RefCell<T>>);

impl<T: Holds> Shared<T> {
    pub fn new(v: T) -> Self {
        Shared(Rc::new(RefCell::new(v)))
    }
    /// The same for every reference to it.
    fn id(&self) -> usize {
        Rc::as_ptr(&self.0) as *const () as usize
    }
}
impl<T: Holds> Clone for Shared<T> {
    fn clone(&self) -> Self {
        Shared(self.0.clone())
    }
}
impl<T: Holds> std::ops::Deref for Shared<T> {
    type Target = RefCell<T>;
    fn deref(&self) -> &RefCell<T> {
        &self.0
    }
}
impl<T: Holds> fmt::Debug for Shared<T> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "#{:x}", self.id())
    }
}

/// What can hold lists and maps inside.
pub trait Holds {
    /// Moves the lists and maps inside out of it.
    fn take_inner(&mut self, out: &mut Vec<Value>);
}
impl Holds for Vec<Value> {
    fn take_inner(&mut self, out: &mut Vec<Value>) {
        if self.iter().any(Value::holds) {
            out.extend(std::mem::take(self).into_iter().filter(Value::holds));
        }
    }
}
impl Holds for BTreeMap<String, Value> {
    fn take_inner(&mut self, out: &mut Vec<Value>) {
        if self.values().any(Value::holds) {
            out.extend(std::mem::take(self).into_values().filter(Value::holds));
        }
    }
}

thread_local! {
    /// Lists and maps waiting to be dropped, while one is being dropped.
    static DROPPING: RefCell<Option<Vec<Value>>> = const { RefCell::new(None) };
}

/// One inside the other a hundred thousand deep (a history where each step keeps the one before
/// it), they are dropped one after the other: the plain way would use up the stack.
impl<T: Holds> Drop for Shared<T> {
    fn drop(&mut self) {
        let Some(cell) = Rc::get_mut(&mut self.0) else { return };
        let mut inner = vec![];
        cell.get_mut().take_inner(&mut inner);
        if inner.is_empty() {
            return;
        }
        let first = DROPPING.try_with(|d| match &mut *d.borrow_mut() {
            Some(waiting) => {
                waiting.append(&mut inner);
                false
            }
            none => {
                *none = Some(vec![]);
                true
            }
        });
        if first != Ok(true) {
            return;
        }
        while !inner.is_empty() {
            inner.clear();
            DROPPING.with(|d| {
                if let Some(waiting) = &mut *d.borrow_mut() {
                    std::mem::swap(waiting, &mut inner);
                }
            });
        }
        DROPPING.with(|d| *d.borrow_mut() = None);
    }
}

/// How deep lists and maps are looked into to compare or to write them.
const LOOK_DEPTH: usize = 64;

/// `seen`: pairs met before, equal as far as this one is concerned (if they were not, the whole
/// answer is already no). It also ends the comparison of values that contain themselves.
fn value_eq(a: &Value, b: &Value, seen: &mut std::collections::HashSet<(usize, usize)>, depth: usize) -> bool {
    match (a, b) {
        (Value::Nil, Value::Nil) => true,
        (Value::Num(x), Value::Num(y)) => x == y,
        (Value::Bool(x), Value::Bool(y)) => x == y,
        (Value::Text(x), Value::Text(y)) => x == y,
        (Value::Vec3(x), Value::Vec3(y)) => x == y,
        (Value::Entity(x), Value::Entity(y)) => x == y,
        (Value::Object(x), Value::Object(y)) => x == y,
        (Value::List(x), Value::List(y)) => {
            if x.id() == y.id() || !seen.insert((x.id(), y.id())) {
                return true;
            }
            let (xb, yb) = (x.borrow(), y.borrow());
            depth < LOOK_DEPTH && xb.len() == yb.len() && xb.iter().zip(yb.iter()).all(|(u, v)| value_eq(u, v, seen, depth + 1))
        }
        (Value::Map(x), Value::Map(y)) => {
            if x.id() == y.id() || !seen.insert((x.id(), y.id())) {
                return true;
            }
            let (xb, yb) = (x.borrow(), y.borrow());
            depth < LOOK_DEPTH
                && xb.len() == yb.len()
                && xb.iter().zip(yb.iter()).all(|((k1, v1), (k2, v2))| k1 == k2 && value_eq(v1, v2, seen, depth + 1))
        }
        _ => false,
    }
}

impl PartialEq for Value {
    fn eq(&self, other: &Self) -> bool {
        value_eq(self, other, &mut Default::default(), 0)
    }
}

impl Value {
    pub fn text(s: impl AsRef<str>) -> Value {
        Value::Text(Rc::from(s.as_ref()))
    }
    pub fn list(v: Vec<Value>) -> Value {
        Value::List(Shared::new(v))
    }
    pub fn map(m: BTreeMap<String, Value>) -> Value {
        Value::Map(Shared::new(m))
    }
    /// A list or a map.
    fn holds(&self) -> bool {
        matches!(self, Value::List(_) | Value::Map(_))
    }
    pub fn type_name(&self) -> &'static str {
        match self {
            Value::Nil => "nil",
            Value::Num(_) => "num",
            Value::Bool(_) => "bool",
            Value::Text(_) => "text",
            Value::Vec3(_) => "vec3",
            Value::Entity(_) => "entity",
            Value::List(_) => "list",
            Value::Map(_) => "map",
            Value::Object(_) => "object",
        }
    }
    pub fn matches(&self, ty: Type) -> bool {
        matches!(
            (ty, self),
            (Type::Any, _)
                | (Type::Num, Value::Num(_))
                | (Type::Bool, Value::Bool(_))
                | (Type::Text, Value::Text(_))
                | (Type::Vec3, Value::Vec3(_))
                | (Type::Entity, Value::Entity(_) | Value::Nil)
                | (Type::List, Value::List(_))
                | (Type::Map, Value::Map(_))
        )
    }
}

fn fmt_num(n: f64) -> String {
    let n = if n == 0.0 { 0.0 } else { n };
    if n.fract() == 0.0 && n.abs() < 1e15 {
        format!("{}", n as i64)
    } else {
        let s = format!("{n:.4}");
        let trimmed = s.trim_end_matches('0').trim_end_matches('.');
        if trimmed == "-0" || trimmed.is_empty() {
            "0".to_string()
        } else {
            trimmed.to_string()
        }
    }
}

/// `left`: how much may still be written. A small list that holds another twice, that holds
/// another twice... is a text longer than any memory.
fn fmt_value(v: &Value, f: &mut fmt::Formatter<'_>, seen: &mut Vec<usize>, left: &mut usize) -> fmt::Result {
    if *left == 0 {
        return Ok(());
    }
    *left = left.saturating_sub(match v {
        Value::Text(s) => s.len() + 2,
        _ => 2,
    });
    if *left == 0 {
        return write!(f, "...");
    }
    match v {
        Value::Nil => write!(f, "nil"),
        Value::Num(n) => write!(f, "{}", fmt_num(*n)),
        Value::Bool(b) => write!(f, "{b}"),
        Value::Text(s) => write!(f, "{s}"),
        Value::Vec3(v) => {
            write!(f, "({}, {}, {})", fmt_num(v[0]), fmt_num(v[1]), fmt_num(v[2]))
        }
        Value::Entity(id) => write!(f, "entity#{id}"),
        Value::List(l) => {
            if seen.contains(&l.id()) || seen.len() >= 32 {
                return write!(f, "[...]");
            }
            seen.push(l.id());
            write!(f, "[")?;
            for (i, item) in l.borrow().iter().enumerate() {
                if *left == 0 {
                    break;
                }
                if i > 0 {
                    write!(f, ", ")?;
                }
                fmt_value(item, f, seen, left)?;
            }
            write!(f, "]")?;
            seen.pop();
            Ok(())
        }
        Value::Map(m) => {
            if seen.contains(&m.id()) || seen.len() >= 32 {
                return write!(f, "{{...}}");
            }
            seen.push(m.id());
            write!(f, "{{")?;
            for (i, (k, val)) in m.borrow().iter().enumerate() {
                if *left == 0 {
                    break;
                }
                if i > 0 {
                    write!(f, ", ")?;
                }
                write!(f, "{k}: ")?;
                *left = left.saturating_sub(k.len());
                fmt_value(val, f, seen, left)?;
            }
            write!(f, "}}")?;
            seen.pop();
            Ok(())
        }
        Value::Object(name) => write!(f, "<{name}>"),
    }
}

impl fmt::Display for Value {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        // (over the longest text a script may have, so that a script asking for it gets an error)
        fmt_value(self, f, &mut Vec::new(), &mut (MAX_STR_LEN * 2 + 2))
    }
}

/// Bridge between the script and the engine. Everything Cryo does not know
/// (entities, `input`, `scene`, `log`...) is resolved here.
pub trait Host {
    /// Global names such as `self`, `input`, `scene`, `time`.
    fn global(&mut self, name: &str) -> Option<Value>;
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

impl Host for NullHost {
    fn global(&mut self, _name: &str) -> Option<Value> {
        None
    }
    fn get_member(&mut self, target: &Value, name: &str) -> Result<Value, String> {
        Err(format!("`{}` has no member `{name}`", target.type_name()))
    }
    fn set_member(&mut self, target: &Value, name: &str, _v: Value) -> Result<(), String> {
        Err(format!("`{}` has no member `{name}`", target.type_name()))
    }
    fn call(&mut self, target: Option<&Value>, name: &str, args: &[Value]) -> Result<Value, String> {
        if target.is_none() && name == "log" {
            let parts: Vec<String> = args.iter().map(|a| a.to_string()).collect();
            self.logs.push(parts.join(" "));
            return Ok(Value::Nil);
        }
        Err(format!("unknown function `{name}`"))
    }
}

/// Built-in functions (also used by the editor's syntax highlighting).
pub const BUILTINS: &[&str] = &[
    "vec3", "abs", "sign", "sin", "cos", "tan", "asin", "acos", "atan", "atan2", "sqrt", "pow",
    "exp", "ln", "fract", "floor", "ceil", "round", "min", "max", "clamp", "lerp", "lerp_angle",
    "damp", "remap", "random", "seed_random", "length", "normalize", "dot", "cross", "distance",
    "str", "num", "len", "log", "range", "format", "type", "move_toward", "smoothstep", "deg",
    "rad", "wrap", "choose", "random_int", "current_state", "state_time", "map",
];

/// Statement limit per event call: stops an infinite `while` from freezing the editor.
const BUDGET: u64 = 2_000_000;
const MAX_DEPTH: usize = 120;
/// How much of the stack a script may use, in bytes. (Programs have 8 MB, on Windows too: see
/// `.cargo/config.toml`; threads have 2 MB.)
const MAX_STACK: usize = 1_000_000;

/// One moment of a script recorded at a breakpoint: what the debugger shows.
#[derive(Clone, Debug, PartialEq)]
pub struct Snapshot {
    pub line: usize,
    /// The functions and handlers being run, outermost first.
    pub stack: Vec<String>,
    /// Local variables (innermost last), as text.
    pub locals: Vec<(String, String)>,
    /// The script's `prop` and `var` fields, as text.
    pub fields: Vec<(String, String)>,
    pub state: String,
}

/// Breakpoints of one script instance and what was recorded when one was reached: every
/// statement from the breakpoint to the end of that event, so the debugger can step through
/// it while the game waits.
#[derive(Clone, Debug, Default)]
pub struct DebugHook {
    pub breakpoints: std::collections::BTreeSet<usize>,
    pub trace: Vec<Snapshot>,
    /// A trace is complete and waiting for the debugger.
    pub hit: bool,
    tracing: bool,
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

/// A script instance attached to an entity.
pub struct Instance {
    pub script: Rc<Script>,
    pub fields: HashMap<String, Value>,
    /// Breakpoints and the recording of the last one reached (the editor's debugger).
    pub debug: Option<Box<DebugHook>>,
    rng: u64,
    /// Index of the current `state`, once the script has started.
    state: Option<usize>,
    state_time: f64,
}

impl Instance {
    /// Creates the instance by evaluating the initial values of `prop` and `var`.
    pub fn new(script: Rc<Script>, host: &mut dyn Host) -> Result<Self, CryoError> {
        let mut inst = Instance {
            script: script.clone(),
            fields: HashMap::new(),
            debug: None,
            rng: next_rng_seed(),
            state: None,
            state_time: 0.0,
        };
        for f in &script.fields {
            let v = {
                let mut ex = Exec::new(&mut inst, host);
                ex.eval(&f.default).map_err(|e| match e.line {
                    GOTO => CryoError::new(f.line, "`goto` cannot be used to give a field its first value"),
                    _ => e,
                })?
            };
            check_type(f.ty, &v, f.line, || format!("field `{}`", f.name))?;
            inst.fields.insert(f.name.clone(), v);
        }
        Ok(inst)
    }

    pub fn has_handler(&self, event: &str) -> bool {
        self.script.handlers.contains_key(event)
            || self.script.states.iter().any(|s| s.handlers.contains_key(event))
            || (event == "start" && !self.script.states.is_empty())
    }

    /// Name of the current `state` (empty when the script has none).
    pub fn state_name(&self) -> &str {
        self.state.map(|i| self.script.states[i].name.as_str()).unwrap_or("")
    }

    /// Sets the value of a `prop` (from the Inspector), respecting the declared type.
    pub fn set_prop(&mut self, name: &str, value: Value) -> Result<(), CryoError> {
        let Some(f) = self.script.fields.iter().find(|f| f.name == name) else {
            return Ok(()); // old prop that no longer exists in the script
        };
        check_type(f.ty, &value, f.line, || format!("field `{}`", f.name))?;
        self.fields.insert(name.to_string(), value);
        Ok(())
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

    fn run_event(&mut self, event: &str, args: &[Value], host: &mut dyn Host) -> Result<Value, CryoError> {
        let script = self.script.clone();
        if event == "update" {
            if let Some(Value::Num(dt)) = args.first() {
                self.state_time += dt;
            }
        }
        let mut result = Value::Nil;
        // Handlers may be declared with fewer parameters than the engine sends;
        // the extra arguments are simply dropped.
        if let Some(func) = script.handlers.get(event) {
            let n = func.params.len().min(args.len());
            let mut ex = Exec::new(self, host);
            result = ex.call_func(func, &args[..n], func.line, true)?;
        }
        if event == "start" && self.state.is_none() && !script.states.is_empty() {
            // the first state declared is where the script begins
            self.state = Some(0);
            self.state_time = 0.0;
            if let Some(func) = script.states[0].handlers.get("enter") {
                let mut ex = Exec::new(self, host);
                ex.call_func(func, &[], func.line, true)?;
            }
        } else if let (Some(st), false) = (self.state, matches!(event, "enter" | "exit")) {
            if let Some(func) = script.states[st].handlers.get(event) {
                let n = func.params.len().min(args.len());
                let mut ex = Exec::new(self, host);
                result = ex.call_func(func, &args[..n], func.line, true)?;
            }
        }
        Ok(result)
    }

    /// Calls a script `fn` by name.
    pub fn call_fn(
        &mut self,
        name: &str,
        args: &[Value],
        host: &mut dyn Host,
    ) -> Result<Value, CryoError> {
        let script = self.script.clone();
        let Some(func) = script.funcs.get(name) else {
            return Err(CryoError::new(0, format!("function `{name}` does not exist in the script")));
        };
        let mut ex = Exec::new(self, host);
        match ex.call_func(func, args, func.line, false) {
            Err(e) if e.line == GOTO => Ok(Value::Nil),
            r => r,
        }
    }
}

/// Evaluates the default values of `prop` fields without needing the engine.
pub fn default_props(script: &Rc<Script>) -> Vec<(String, Option<Type>, Value)> {
    let mut host = NullHost::new();
    let mut inst = Instance { script: script.clone(), fields: HashMap::new(), debug: None, rng: 1, state: None, state_time: 0.0 };
    let mut out = vec![];
    for f in &script.fields {
        let v = {
            let mut ex = Exec::new(&mut inst, &mut host);
            ex.eval(&f.default).unwrap_or(Value::Nil)
        };
        inst.fields.insert(f.name.clone(), v.clone());
        if f.is_prop {
            out.push((f.name.clone(), f.ty, v));
        }
    }
    out
}

fn check_type(ty: Option<Type>, v: &Value, line: usize, what: impl Fn() -> String) -> Result<(), CryoError> {
    match ty {
        Some(t) if !v.matches(t) => Err(CryoError::new(
            line,
            format!("{} expects `{}`, but got `{}`", what(), t.name(), v.type_name()),
        )),
        _ => Ok(()),
    }
}

enum Flow {
    Next,
    Break,
    Continue,
    Goto,
    Return(Value),
}

struct Local {
    value: Value,
    mutable: bool,
    ty: Option<Type>,
}

/// The variables of a block. There are few of them: going through a list beats a hash table.
#[derive(Default)]
struct Scope(Vec<(String, Local)>);

impl Scope {
    fn get(&self, name: &str) -> Option<&Local> {
        self.0.iter().find(|(n, _)| n == name).map(|(_, l)| l)
    }
    fn get_mut(&mut self, name: &str) -> Option<&mut Local> {
        self.0.iter_mut().find(|(n, _)| n == name).map(|(_, l)| l)
    }
    fn insert(&mut self, name: String, local: Local) {
        match self.get_mut(&name) {
            Some(l) => *l = local,
            None => self.0.push((name, local)),
        }
    }
}

/// About where the stack is now.
#[inline(never)]
fn stack_here() -> usize {
    let mark = 0u8;
    std::hint::black_box(&mark as *const u8) as usize
}

/// What an assignment changes.
enum Place {
    /// A variable or a field of the script.
    Name(String),
    /// A member of an entity or of an engine object.
    Member(Value, String),
    Key(Shared<BTreeMap<String, Value>>, String),
    Slot(Shared<Vec<Value>>, usize),
    /// x, y or z of the vector in a place.
    Axis(Box<Place>, usize),
}

/// How `goto` leaves the functions it was called from: as an error that no one sees, up to the
/// event.
const GOTO: usize = usize::MAX;

struct Exec<'a> {
    inst: &'a mut Instance,
    host: &'a mut dyn Host,
    scopes: Vec<Scope>,
    budget: u64,
    depth: usize,
    /// Names of the functions being run (for the debugger).
    stack: Vec<String>,
    /// Where the stack was when the event began.
    stack_base: usize,
}

type R<T> = Result<T, CryoError>;

impl<'a> Exec<'a> {
    fn new(inst: &'a mut Instance, host: &'a mut dyn Host) -> Self {
        Exec {
            inst,
            host,
            scopes: vec![Scope::default()],
            budget: BUDGET,
            depth: 0,
            stack: vec![],
            stack_base: stack_here(),
        }
    }

    fn call_func(&mut self, f: &Func, args: &[Value], line: usize, lenient: bool) -> R<Value> {
        if !lenient && args.len() != f.params.len() {
            return Err(CryoError::new(
                line,
                format!(
                    "`{}` expects {} argument(s), but got {}",
                    f.name,
                    f.params.len(),
                    args.len()
                ),
            ));
        }
        if self.depth >= MAX_DEPTH {
            return Err(CryoError::new(line, "recursion too deep"));
        }
        let mut scope = Scope::default();
        // (an event may name more than the engine sends: `nil`, whatever their type)
        for p in f.params.iter().skip(args.len()) {
            scope.insert(p.name.clone(), Local { value: Value::Nil, mutable: false, ty: None });
        }
        for (p, a) in f.params.iter().zip(args) {
            check_type(p.ty, a, line, || format!("parameter `{}` of `{}`", p.name, f.name))?;
            scope.insert(p.name.clone(), Local { value: a.clone(), mutable: false, ty: p.ty });
        }
        let saved = std::mem::replace(&mut self.scopes, vec![scope]);
        self.depth += 1;
        let has_debug = self.inst.debug.is_some();
        if has_debug {
            self.stack.push(f.name.clone());
        }
        let result = self.block_inner(&f.body);
        if has_debug {
            self.stack.pop();
        }
        self.depth -= 1;
        self.scopes = saved;
        let flow = match result {
            Err(e) if e.line == GOTO => Flow::Goto,
            other => other?,
        };
        match flow {
            // events end here; a function takes along the expression it was called from
            Flow::Goto if lenient => Ok(Value::Nil),
            Flow::Goto => Err(CryoError::new(GOTO, "goto")),
            Flow::Return(v) => {
                if f.ret.is_some() {
                    check_type(f.ret, &v, f.line, || format!("return value of `{}`", f.name))?;
                }
                Ok(v)
            }
            _ => {
                if f.ret.is_some() {
                    check_type(f.ret, &Value::Nil, f.line, || format!("return value of `{}`", f.name))?;
                }
                Ok(Value::Nil)
            }
        }
    }

    fn block(&mut self, stmts: &[Stmt]) -> R<Flow> {
        self.scopes.push(Scope::default());
        let r = self.deeper(stmts.first().map(|s| s.line).unwrap_or(0), |ex| ex.block_inner(stmts));
        self.scopes.pop();
        r
    }

    /// Runs something that may contain itself, as far as the stack surely goes.
    fn deeper<T>(&mut self, line: usize, run: impl FnOnce(&mut Self) -> R<T>) -> R<T> {
        if self.stack_base.abs_diff(stack_here()) > MAX_STACK {
            return Err(CryoError::new(line, "calls and expressions nested too deep"));
        }
        run(self)
    }

    fn block_inner(&mut self, stmts: &[Stmt]) -> R<Flow> {
        for s in stmts {
            match self.stmt(s)? {
                Flow::Next => {}
                other => return Ok(other),
            }
        }
        Ok(Flow::Next)
    }

    fn tick(&mut self, line: usize) -> R<()> {
        if self.budget == 0 {
            return Err(CryoError::new(
                line,
                "execution took too long (infinite loop?) — the event was stopped",
            ));
        }
        self.budget -= 1;
        Ok(())
    }

    fn cond(&mut self, e: &Expr) -> R<bool> {
        match self.eval(e)? {
            Value::Bool(b) => Ok(b),
            v => Err(CryoError::new(
                e.line,
                format!("the condition must be `bool`, but it is `{}`", v.type_name()),
            )),
        }
    }

    /// Records this moment when a breakpoint was reached (or is being traced after one).
    fn debug_point(&mut self, line: usize) {
        let record = match &self.inst.debug {
            Some(d) => !d.hit && (d.tracing || d.breakpoints.contains(&line)) && d.trace.len() < TRACE_MAX,
            None => false,
        };
        if !record {
            return;
        }
        let mut locals = vec![];
        for scope in &self.scopes {
            let mut names: Vec<(String, String)> = scope.0.iter().map(|(n, l)| (n.clone(), describe(&l.value))).collect();
            names.sort();
            locals.append(&mut names);
        }
        let mut fields: Vec<(String, String)> = self.inst.fields.iter().map(|(k, v)| (k.clone(), describe(v))).collect();
        fields.sort();
        let snap = Snapshot { line, stack: self.stack.clone(), locals, fields, state: self.inst.state_name().to_string() };
        if let Some(d) = &mut self.inst.debug {
            if d.trace.is_empty() || !d.tracing {
                d.trace.clear();
            }
            d.tracing = true;
            d.trace.push(snap);
        }
    }

    fn stmt(&mut self, s: &Stmt) -> R<Flow> {
        self.tick(s.line)?;
        if self.inst.debug.is_some() {
            self.debug_point(s.line);
        }
        match &s.kind {
            StmtKind::Decl { name, ty, value, mutable } => {
                let v = self.eval(value)?;
                check_type(*ty, &v, s.line, || format!("variable `{name}`"))?;
                self.scopes
                    .last_mut()
                    .unwrap()
                    .insert(name.clone(), Local { value: v, mutable: *mutable, ty: *ty });
            }
            StmtKind::Assign { target, op, value } => {
                if let Some(op) = op {
                    let place = self.place(target)?;
                    let cur = self.read(&place, target.line)?;
                    let rhs = self.eval(value)?;
                    let v = binary(*op, cur, rhs, s.line)?;
                    self.write(place, v, target.line)?;
                } else {
                    let v = self.eval(value)?;
                    let place = self.place(target)?;
                    self.write(place, v, target.line)?;
                }
            }
            StmtKind::If { cond, then, otherwise } => {
                if self.cond(cond)? {
                    return self.block(then);
                } else if let Some(o) = otherwise {
                    return self.block(o);
                }
            }
            StmtKind::While { cond, body } => {
                while self.cond(cond)? {
                    self.tick(s.line)?;
                    match self.block(body)? {
                        Flow::Break => break,
                        Flow::Goto => return Ok(Flow::Goto),
                        Flow::Return(v) => return Ok(Flow::Return(v)),
                        _ => {}
                    }
                }
            }
            StmtKind::ForRange { var, from, to, body } => {
                let a = self.num(from)?.round() as i64;
                let b = self.num(to)?.round() as i64;
                if a < b {
                    let mut scope = Scope::default();
                    scope.insert(var.clone(), Local { value: Value::Num(0.0), mutable: false, ty: None });
                    self.scopes.push(scope);
                    let mut out = Flow::Next;
                    for i in a..b {
                        if let Err(e) = self.tick(s.line) {
                            self.scopes.pop();
                            return Err(e);
                        }
                        {
                            let s_map = self.scopes.last_mut().unwrap();
                            s_map.0.clear();
                            s_map.insert(var.clone(), Local { value: Value::Num(i as f64), mutable: false, ty: None });
                        }
                        match self.block_inner(body) {
                            Ok(Flow::Break) => break,
                            Ok(Flow::Goto) => {
                                out = Flow::Goto;
                                break;
                            }
                            Ok(Flow::Return(v)) => {
                                out = Flow::Return(v);
                                break;
                            }
                            Ok(_) => {}
                            Err(e) => {
                                self.scopes.pop();
                                return Err(e);
                            }
                        }
                    }
                    self.scopes.pop();
                    if !matches!(out, Flow::Next) {
                        return Ok(out);
                    }
                }
            }
            StmtKind::ForEach { var, iter, body } => {
                let items = match self.eval(iter)? {
                    Value::List(l) => l.borrow().clone(),
                    Value::Map(m) => m.borrow().keys().map(Value::text).collect(),
                    v => {
                        return Err(CryoError::new(
                            iter.line,
                            format!("`for ... in` expects a list or a map, but got `{}`", v.type_name()),
                        ))
                    }
                };
                if !items.is_empty() {
                    self.scopes.push(Scope::default());
                    let mut out = Flow::Next;
                    for item in items {
                        if let Err(e) = self.tick(s.line) {
                            self.scopes.pop();
                            return Err(e);
                        }
                        {
                            let s_map = self.scopes.last_mut().unwrap();
                            s_map.0.clear();
                            s_map.insert(var.clone(), Local { value: item, mutable: false, ty: None });
                        }
                        match self.block_inner(body) {
                            Ok(Flow::Break) => break,
                            Ok(Flow::Goto) => {
                                out = Flow::Goto;
                                break;
                            }
                            Ok(Flow::Return(v)) => {
                                out = Flow::Return(v);
                                break;
                            }
                            Ok(_) => {}
                            Err(e) => {
                                self.scopes.pop();
                                return Err(e);
                            }
                        }
                    }
                    self.scopes.pop();
                    if !matches!(out, Flow::Next) {
                        return Ok(out);
                    }
                }
            }
            StmtKind::Match { value, arms, otherwise } => {
                let v = self.eval(value)?;
                for (values, body) in arms {
                    for candidate in values {
                        if self.eval(candidate)? == v {
                            return self.block(body);
                        }
                    }
                }
                if let Some(o) = otherwise {
                    return self.block(o);
                }
            }
            StmtKind::Goto(name) => {
                self.goto(name, s.line)?;
                return Ok(Flow::Goto);
            }
            StmtKind::Return(e) => {
                let v = match e {
                    Some(e) => self.eval(e)?,
                    None => Value::Nil,
                };
                return Ok(Flow::Return(v));
            }
            StmtKind::Break => return Ok(Flow::Break),
            StmtKind::Continue => return Ok(Flow::Continue),
            StmtKind::Expr(e) => {
                self.eval(e)?;
            }
        }
        Ok(Flow::Next)
    }

    /// Leaves the current state (`on exit`) and enters another (`on enter`).
    fn goto(&mut self, name: &str, line: usize) -> R<()> {
        let script = self.inst.script.clone();
        let Some(next) = script.states.iter().position(|s| s.name == name) else {
            return Err(CryoError::new(line, format!("there is no state `{name}` in this script")));
        };
        if let Some(cur) = self.inst.state {
            if let Some(f) = script.states[cur].handlers.get("exit") {
                self.call_func(f, &[], line, true)?;
            }
        }
        self.inst.state = Some(next);
        self.inst.state_time = 0.0;
        if let Some(f) = script.states[next].handlers.get("enter") {
            self.call_func(f, &[], line, true)?;
        }
        Ok(())
    }

    fn num(&mut self, e: &Expr) -> R<f64> {
        match self.eval(e)? {
            Value::Num(n) => Ok(n),
            v => Err(CryoError::new(
                e.line,
                format!("expected `num`, but got `{}`", v.type_name()),
            )),
        }
    }

    /// Finds what an assignment changes, evaluating the list, the index... of it just once.
    fn place(&mut self, target: &Expr) -> R<Place> {
        let line = target.line;
        match &target.kind {
            ExprKind::Ident(name) => Ok(Place::Name(name.clone())),
            ExprKind::Member(obj, name) => {
                // a coordinate of a vector is changed in the place the vector is in
                let holder = match &obj.kind {
                    ExprKind::Ident(_) | ExprKind::Member(..) | ExprKind::Index(..) => Some(self.place(obj)?),
                    _ => None,
                };
                let base = match &holder {
                    Some(p) => self.read(p, obj.line)?,
                    None => self.eval(obj)?,
                };
                match base {
                    Value::Vec3(_) => {
                        let axis = match name.as_str() {
                            "x" => 0,
                            "y" => 1,
                            "z" => 2,
                            _ => return Err(CryoError::new(line, format!("`vec3` has no member `{name}` (use x, y or z)"))),
                        };
                        match holder {
                            Some(p) => Ok(Place::Axis(Box::new(p), axis)),
                            None => Err(CryoError::new(line, "invalid assignment target")),
                        }
                    }
                    Value::Entity(_) | Value::Object(_) => Ok(Place::Member(base, name.clone())),
                    Value::Map(m) => Ok(Place::Key(m, name.clone())),
                    other => Err(CryoError::new(line, format!("cannot set `{name}` on `{}`", other.type_name()))),
                }
            }
            ExprKind::Index(obj, idx) => match self.eval(obj)? {
                Value::Map(m) => {
                    let k = self.eval(idx)?;
                    Ok(Place::Key(m, key_of(&k, line)?))
                }
                Value::List(l) => {
                    let i = self.num(idx)?;
                    let slot = index(i, l.borrow().len(), line)?;
                    Ok(Place::Slot(l, slot))
                }
                other => Err(CryoError::new(line, format!("`{}` cannot be indexed", other.type_name()))),
            },
            _ => Err(CryoError::new(line, "invalid assignment target")),
        }
    }

    fn read(&mut self, place: &Place, line: usize) -> R<Value> {
        match place {
            Place::Name(name) => self.lookup(name, line),
            Place::Member(base, name) => self.host.get_member(base, name).map_err(|m| CryoError::new(line, m)),
            Place::Key(m, key) => Ok(m.borrow().get(key).cloned().unwrap_or(Value::Nil)),
            Place::Slot(l, slot) => match l.borrow().get(*slot) {
                Some(v) => Ok(v.clone()),
                None => Err(out_of_range(*slot, l.borrow().len(), line)),
            },
            Place::Axis(p, axis) => match self.read(p, line)? {
                Value::Vec3(v) => Ok(Value::Num(v[*axis])),
                other => Err(CryoError::new(line, format!("expected `vec3`, but got `{}`", other.type_name()))),
            },
        }
    }

    fn write(&mut self, place: Place, v: Value, line: usize) -> R<()> {
        match place {
            Place::Name(name) => {
                for scope in self.scopes.iter_mut().rev() {
                    if let Some(l) = scope.get_mut(&name) {
                        if !l.mutable {
                            return Err(CryoError::new(
                                line,
                                format!("`{name}` is immutable (`let`); declare it with `var` to change it"),
                            ));
                        }
                        check_type(l.ty, &v, line, || format!("variable `{name}`"))?;
                        l.value = v;
                        return Ok(());
                    }
                }
                if let Some(f) = self.inst.script.fields.iter().find(|f| f.name == name) {
                    check_type(f.ty, &v, line, || format!("field `{name}`"))?;
                    self.inst.fields.insert(name, v);
                    return Ok(());
                }
                Err(CryoError::new(line, format!("variable `{name}` was not declared")))
            }
            Place::Member(base, name) => self.host.set_member(&base, &name, v).map_err(|m| CryoError::new(line, m)),
            Place::Key(m, key) => map_insert(&m, key, v, line),
            Place::Slot(l, slot) => {
                let mut l = l.borrow_mut();
                let len = l.len();
                match l.get_mut(slot) {
                    Some(at) => {
                        *at = v;
                        Ok(())
                    }
                    None => Err(out_of_range(slot, len, line)),
                }
            }
            Place::Axis(p, axis) => {
                let Value::Num(n) = v else {
                    return Err(CryoError::new(line, format!("`{}` of a vec3 must be `num`", ["x", "y", "z"][axis])));
                };
                // writes the modified vector back (e.g. self.position.y = 2)
                match self.read(&p, line)? {
                    Value::Vec3(mut a) => {
                        a[axis] = n;
                        self.write(*p, Value::Vec3(a), line)
                    }
                    other => Err(CryoError::new(line, format!("expected `vec3`, but got `{}`", other.type_name()))),
                }
            }
        }
    }

    fn lookup(&mut self, name: &str, line: usize) -> R<Value> {
        for scope in self.scopes.iter().rev() {
            if let Some(l) = scope.get(name) {
                return Ok(l.value.clone());
            }
        }
        if let Some(v) = self.inst.fields.get(name) {
            return Ok(v.clone());
        }
        match name {
            "PI" => return Ok(Value::Num(std::f64::consts::PI)),
            "TAU" => return Ok(Value::Num(std::f64::consts::TAU)),
            "E" => return Ok(Value::Num(std::f64::consts::E)),
            _ => {}
        }
        if let Some(v) = self.host.global(name) {
            return Ok(v);
        }
        Err(CryoError::new(line, format!("`{name}` was not declared")))
    }

    fn eval(&mut self, e: &Expr) -> R<Value> {
        match &e.kind {
            ExprKind::Num(n) => Ok(Value::Num(*n)),
            ExprKind::Str(s) => Ok(Value::Text(s.clone())),
            ExprKind::Bool(b) => Ok(Value::Bool(*b)),
            ExprKind::Nil => Ok(Value::Nil),
            ExprKind::Ident(name) => self.lookup(name, e.line),
            _ => self.deeper(e.line, |ex| ex.eval_inner(e)),
        }
    }

    fn eval_inner(&mut self, e: &Expr) -> R<Value> {
        let line = e.line;
        Ok(match &e.kind {
            ExprKind::Num(_) | ExprKind::Str(_) | ExprKind::Bool(_) | ExprKind::Nil | ExprKind::Ident(_) => self.eval(e)?,
            ExprKind::Interp(parts) => {
                let mut out = String::new();
                for part in parts {
                    let v = self.eval(part)?;
                    push_text(&mut out, &v, line)?;
                }
                Value::text(out)
            }
            ExprKind::List(items) => {
                let mut out = Vec::with_capacity(items.len());
                for i in items {
                    out.push(self.eval(i)?);
                }
                Value::list(out)
            }
            ExprKind::Map(pairs) => {
                let mut out = BTreeMap::new();
                for (k, v) in pairs {
                    let k = self.eval(k)?;
                    out.insert(key_of(&k, line)?, self.eval(v)?);
                }
                Value::Map(Shared::new(out))
            }
            ExprKind::Neg(inner) => match self.eval(inner)? {
                Value::Num(n) => Value::Num(-n),
                Value::Vec3(v) => Value::Vec3([-v[0], -v[1], -v[2]]),
                v => {
                    return Err(CryoError::new(
                        line,
                        format!("cannot negate `{}`", v.type_name()),
                    ))
                }
            },
            ExprKind::Not(inner) => Value::Bool(!self.cond(inner)?),
            ExprKind::Ternary(cond, then_e, else_e) => {
                if self.cond(cond)? {
                    self.eval(then_e)?
                } else {
                    self.eval(else_e)?
                }
            }
            ExprKind::Binary(BinOp::Coalesce, a, b) => {
                let lhs = self.eval(a)?;
                if matches!(lhs, Value::Nil) {
                    self.eval(b)?
                } else {
                    lhs
                }
            }
            ExprKind::Binary(BinOp::And, a, b) => Value::Bool(self.cond(a)? && self.cond(b)?),
            ExprKind::Binary(BinOp::Or, a, b) => Value::Bool(self.cond(a)? || self.cond(b)?),
            ExprKind::Binary(op, a, b) => {
                let a = self.eval(a)?;
                let b = self.eval(b)?;
                binary(*op, a, b, line)?
            }
            ExprKind::Member(obj, name) => {
                let base = self.eval(obj)?;
                self.member(&base, name, line)?
            }
            ExprKind::Index(obj, idx) => {
                let base = self.eval(obj)?;
                if let Value::Map(m) = &base {
                    // a missing key reads as nil, so `if m["k"] == nil` works
                    let k = self.eval(idx)?;
                    return Ok(match &k {
                        Value::Text(s) => m.borrow().get(&**s).cloned().unwrap_or(Value::Nil),
                        _ => m.borrow().get(&key_of(&k, line)?).cloned().unwrap_or(Value::Nil),
                    });
                }
                let i = self.num(idx)?;
                match base {
                    Value::List(l) => {
                        let l = l.borrow();
                        l[index(i, l.len(), line)?].clone()
                    }
                    Value::Text(s) => {
                        let len = s.chars().count();
                        let slot = index(i, len, line)?;
                        let ch = s.chars().nth(slot).unwrap();
                        let mut buf = [0u8; 4];
                        Value::text(ch.encode_utf8(&mut buf))
                    }
                    other => {
                        return Err(CryoError::new(
                            line,
                            format!("`{}` cannot be indexed", other.type_name()),
                        ))
                    }
                }
            }
            ExprKind::Call(callee, args) => match &callee.kind {
                ExprKind::Ident(name) => {
                    let mut argv = Vec::with_capacity(args.len());
                    for a in args {
                        argv.push(self.eval(a)?);
                    }
                    self.call_global(name, &argv, line)?
                }
                ExprKind::Member(obj, name) => {
                    // Evaluate receiver before arguments
                    let base = self.eval(obj)?;
                    let mut argv = Vec::with_capacity(args.len());
                    for a in args {
                        argv.push(self.eval(a)?);
                    }
                    self.call_method(&base, name, &argv, line)?
                }
                _ => return Err(CryoError::new(line, "this is not a function")),
            },
        })
    }

    fn member(&mut self, base: &Value, name: &str, line: usize) -> R<Value> {
        match (base, name) {
            (Value::Vec3(v), "x") => Ok(Value::Num(v[0])),
            (Value::Vec3(v), "y") => Ok(Value::Num(v[1])),
            (Value::Vec3(v), "z") => Ok(Value::Num(v[2])),
            (Value::Vec3(_), _) => Err(CryoError::new(
                line,
                format!("`vec3` has no member `{name}` (use x, y or z)"),
            )),
            (Value::Entity(_) | Value::Object(_), _) => {
                self.host.get_member(base, name).map_err(|m| CryoError::new(line, m))
            }
            (Value::Map(m), _) => Ok(m.borrow().get(name).cloned().unwrap_or(Value::Nil)),
            (Value::Nil, _) => Err(CryoError::new(
                line,
                format!("tried to read `{name}` of `nil` (does the entity exist?)"),
            )),
            (other, _) => Err(CryoError::new(
                line,
                format!("`{}` has no member `{name}`", other.type_name()),
            )),
        }
    }

    fn call_method(&mut self, base: &Value, name: &str, args: &[Value], line: usize) -> R<Value> {
        let err = |m: String| CryoError::new(line, m);
        match base {
            Value::List(l) => match (name, args) {
                ("push", [v]) => {
                    let mut lb = l.borrow_mut();
                    if lb.len() >= MAX_LIST_LEN {
                        return Err(err(format!("list is too large ({MAX_LIST_LEN} items)")));
                    }
                    lb.push(v.clone());
                    Ok(Value::Nil)
                }
                ("extend", [Value::List(other)]) => {
                    let extra = other.borrow().clone();
                    let mut lb = l.borrow_mut();
                    if lb.len() + extra.len() > MAX_LIST_LEN {
                        return Err(err(format!("list is too large ({MAX_LIST_LEN} items)")));
                    }
                    lb.extend(extra);
                    Ok(Value::Nil)
                }
                ("pop", []) => Ok(l.borrow_mut().pop().unwrap_or(Value::Nil)),
                ("len", []) => Ok(Value::Num(l.borrow().len() as f64)),
                ("is_empty", []) => Ok(Value::Bool(l.borrow().is_empty())),
                ("clear", []) => {
                    l.borrow_mut().clear();
                    Ok(Value::Nil)
                }
                ("contains", [v]) => Ok(Value::Bool(l.borrow().contains(v))),
                ("remove", [Value::Num(i)]) => {
                    let mut l = l.borrow_mut();
                    let n = l.len();
                    Ok(l.remove(index(*i, n, line)?))
                }
                ("insert", [Value::Num(i), v]) => {
                    let mut l = l.borrow_mut();
                    if l.len() >= MAX_LIST_LEN {
                        return Err(err(format!("list is too large ({MAX_LIST_LEN} items)")));
                    }
                    let n = l.len();
                    let at = if *i == n as f64 { n } else { index(*i, n, line)? };
                    l.insert(at, v.clone());
                    Ok(Value::Nil)
                }
                ("slice", [Value::Num(from), Value::Num(to)]) if *from >= 0.0 && *to >= 0.0 => {
                    let lb = l.borrow();
                    let a = (*from as usize).min(lb.len());
                    let b = (*to as usize).min(lb.len());
                    Ok(Value::list(if a <= b { lb[a..b].to_vec() } else { vec![] }))
                }
                ("index_of", [v]) => Ok(Value::Num(
                    l.borrow().iter().position(|x| x == v).map(|i| i as f64).unwrap_or(-1.0),
                )),
                ("first", []) => Ok(l.borrow().first().cloned().unwrap_or(Value::Nil)),
                ("last", []) => Ok(l.borrow().last().cloned().unwrap_or(Value::Nil)),
                ("reverse", []) => {
                    l.borrow_mut().reverse();
                    Ok(Value::Nil)
                }
                ("sort", []) => {
                    let mut l = l.borrow_mut();
                    if l.iter().all(|v| matches!(v, Value::Num(_))) {
                        l.sort_by(|a, b| match (a, b) {
                            (Value::Num(a), Value::Num(b)) => a.total_cmp(b),
                            _ => std::cmp::Ordering::Equal,
                        });
                    } else if l.iter().all(|v| matches!(v, Value::Text(_))) {
                        l.sort_by(|a, b| match (a, b) {
                            (Value::Text(a), Value::Text(b)) => a.cmp(b),
                            _ => std::cmp::Ordering::Equal,
                        });
                    } else {
                        return Err(err("`sort` needs a list of only numbers or only texts".into()));
                    }
                    Ok(Value::Nil)
                }
                ("join", [Value::Text(sep)]) => {
                    let mut out = String::new();
                    for (i, v) in l.borrow().iter().enumerate() {
                        if i > 0 {
                            out.push_str(sep);
                        }
                        push_text(&mut out, v, line)?;
                    }
                    limited(out, line)
                }
                ("copy", []) => Ok(Value::list(l.borrow().clone())),
                _ => Err(err(format!("`list` has no method `{name}` with these arguments"))),
            },
            Value::Map(m) => match (name, args) {
                ("len", []) => Ok(Value::Num(m.borrow().len() as f64)),
                ("is_empty", []) => Ok(Value::Bool(m.borrow().is_empty())),
                ("has", [Value::Text(s)]) => Ok(Value::Bool(m.borrow().contains_key(&**s))),
                ("has", [k]) => Ok(Value::Bool(m.borrow().contains_key(&key_of(k, line)?))),
                ("get", [Value::Text(s), default]) => {
                    Ok(m.borrow().get(&**s).cloned().unwrap_or_else(|| default.clone()))
                }
                ("get", [k, default]) => {
                    Ok(m.borrow().get(&key_of(k, line)?).cloned().unwrap_or_else(|| default.clone()))
                }
                ("remove", [Value::Text(s)]) => Ok(m.borrow_mut().remove(&**s).unwrap_or(Value::Nil)),
                ("remove", [k]) => Ok(m.borrow_mut().remove(&key_of(k, line)?).unwrap_or(Value::Nil)),
                ("merge", [Value::Map(other)]) => {
                    let pairs: Vec<(String, Value)> =
                        other.borrow().iter().map(|(k, v)| (k.clone(), v.clone())).collect();
                    for (k, v) in pairs {
                        map_insert(m, k, v, line)?;
                    }
                    Ok(Value::Nil)
                }
                ("keys", []) => Ok(Value::list(m.borrow().keys().map(Value::text).collect())),
                ("values", []) => Ok(Value::list(m.borrow().values().cloned().collect())),
                ("clear", []) => {
                    m.borrow_mut().clear();
                    Ok(Value::Nil)
                }
                ("copy", []) => Ok(Value::Map(Shared::new(m.borrow().clone()))),
                _ => Err(err(format!("`map` has no method `{name}` with these arguments"))),
            },
            Value::Text(s) => match (name, args) {
                ("len", []) => Ok(Value::Num(s.chars().count() as f64)),
                ("upper", []) => limited(s.to_uppercase(), line),
                ("lower", []) => limited(s.to_lowercase(), line),
                ("contains", [Value::Text(t)]) => Ok(Value::Bool(s.contains(&**t))),
                ("starts_with", [Value::Text(t)]) => Ok(Value::Bool(s.starts_with(&**t))),
                ("ends_with", [Value::Text(t)]) => Ok(Value::Bool(s.ends_with(&**t))),
                ("trim", []) => Ok(Value::text(s.trim())),
                ("replace", [Value::Text(a), Value::Text(b)]) => {
                    let grows = s.matches(&**a).count().saturating_mul(b.len().saturating_sub(a.len()));
                    if s.len().saturating_add(grows) > MAX_STR_LEN {
                        return Err(err("text is too long".into()));
                    }
                    Ok(Value::text(s.replace(&**a, b)))
                }
                ("split", [Value::Text(sep)]) if !sep.is_empty() => {
                    if s.matches(&**sep).count() >= MAX_LIST_LEN {
                        return Err(err(format!("list is too large ({MAX_LIST_LEN} items)")));
                    }
                    Ok(Value::list(s.split(&**sep).map(Value::text).collect()))
                }
                ("find", [Value::Text(t)]) => Ok(Value::Num(match s.find(&**t) {
                    Some(byte) => s[..byte].chars().count() as f64,
                    None => -1.0,
                })),
                ("sub", [Value::Num(from), Value::Num(count)]) if *from >= 0.0 && *count >= 0.0 => {
                    Ok(Value::text(s.chars().skip(*from as usize).take(*count as usize).collect::<String>()))
                }
                _ => Err(err(format!("`text` has no method `{name}` with these arguments"))),
            },
            Value::Vec3(v) => match (name, args) {
                ("length", []) => Ok(Value::Num(vlen(*v))),
                ("length_sq", []) => Ok(Value::Num(v[0] * v[0] + v[1] * v[1] + v[2] * v[2])),
                ("normalized", []) => Ok(Value::Vec3(vnorm(*v))),
                ("distance", [Value::Vec3(b)]) => {
                    Ok(Value::Num(vlen([v[0] - b[0], v[1] - b[1], v[2] - b[2]])))
                }
                ("dot", [Value::Vec3(b)]) => {
                    Ok(Value::Num(v[0] * b[0] + v[1] * b[1] + v[2] * b[2]))
                }
                ("cross", [Value::Vec3(b)]) => Ok(Value::Vec3([
                    v[1] * b[2] - v[2] * b[1],
                    v[2] * b[0] - v[0] * b[2],
                    v[0] * b[1] - v[1] * b[0],
                ])),
                ("lerp", [Value::Vec3(b), Value::Num(t)]) => Ok(Value::Vec3([
                    v[0] + (b[0] - v[0]) * t,
                    v[1] + (b[1] - v[1]) * t,
                    v[2] + (b[2] - v[2]) * t,
                ])),
                ("reflect", [Value::Vec3(n)]) => {
                    let n = vnorm(*n);
                    let d = 2.0 * (v[0] * n[0] + v[1] * n[1] + v[2] * n[2]);
                    Ok(Value::Vec3([v[0] - d * n[0], v[1] - d * n[1], v[2] - d * n[2]]))
                }
                ("project", [Value::Vec3(onto)]) => {
                    let denom = onto[0] * onto[0] + onto[1] * onto[1] + onto[2] * onto[2];
                    if denom < 1e-12 {
                        Ok(Value::Vec3([0.0; 3]))
                    } else {
                        let k = (v[0] * onto[0] + v[1] * onto[1] + v[2] * onto[2]) / denom;
                        Ok(Value::Vec3([onto[0] * k, onto[1] * k, onto[2] * k]))
                    }
                }
                ("abs", []) => Ok(Value::Vec3([v[0].abs(), v[1].abs(), v[2].abs()])),
                ("xz", []) => Ok(Value::Vec3([v[0], 0.0, v[2]])),
                ("clamp_length", [Value::Num(max)]) => {
                    let l = vlen(*v);
                    if l > *max && l > 1e-12 {
                        let k = max.max(0.0) / l;
                        Ok(Value::Vec3([v[0] * k, v[1] * k, v[2] * k]))
                    } else {
                        Ok(Value::Vec3(*v))
                    }
                }
                _ => Err(err(format!("`vec3` has no method `{name}` with these arguments"))),
            },
            Value::Entity(_) | Value::Object(_) => {
                self.host.call(Some(base), name, args).map_err(err)
            }
            Value::Nil => Err(err(format!("tried to call `{name}` on `nil` (does the entity exist?)"))),
            other => Err(err(format!("`{}` has no method `{name}`", other.type_name()))),
        }
    }

    fn random(&mut self) -> f64 {
        // xorshift64*
        let mut x = self.inst.rng;
        x ^= x >> 12;
        x ^= x << 25;
        x ^= x >> 27;
        self.inst.rng = x;
        (x.wrapping_mul(0x2545F4914F6CDD1D) >> 11) as f64 / (1u64 << 53) as f64
    }

    fn call_global(&mut self, name: &str, args: &[Value], line: usize) -> R<Value> {
        // 1) the script's own functions
        let script = self.inst.script.clone();
        if let Some(f) = script.funcs.get(name) {
            return self.call_func(f, args, line, false);
        }
        // 2) built-in functions
        use Value::*;
        let bad = || {
            let tys: Vec<&str> = args.iter().map(|a| a.type_name()).collect();
            CryoError::new(line, format!("`{name}` does not accept the arguments ({})", tys.join(", ")))
        };
        let v = match (name, args) {
            ("vec3", [Num(x), Num(y), Num(z)]) => Vec3([*x, *y, *z]),
            ("vec3", [Num(x)]) => Vec3([*x, *x, *x]),
            ("vec3", []) => Vec3([0.0; 3]),
            ("abs", [Num(x)]) => Num(x.abs()),
            ("sign", [Num(x)]) => Num(if *x > 0.0 {
                1.0
            } else if *x < 0.0 {
                -1.0
            } else {
                0.0
            }),
            ("sin", [Num(x)]) => Num(x.sin()),
            ("cos", [Num(x)]) => Num(x.cos()),
            ("tan", [Num(x)]) => Num(x.tan()),
            ("asin", [Num(x)]) => Num(x.clamp(-1.0, 1.0).asin()),
            ("acos", [Num(x)]) => Num(x.clamp(-1.0, 1.0).acos()),
            ("atan", [Num(x)]) => Num(x.atan()),
            ("atan2", [Num(y), Num(x)]) => Num(y.atan2(*x)),
            ("sqrt", [Num(x)]) if *x >= 0.0 => Num(x.sqrt()),
            ("sqrt", [Num(_)]) => {
                return Err(CryoError::new(line, "square root of a negative number"))
            }
            ("pow", [Num(a), Num(b)]) => Num(a.powf(*b)),
            ("exp", [Num(x)]) => Num(x.exp()),
            ("ln", [Num(x)]) if *x > 0.0 => Num(x.ln()),
            ("ln", [Num(_)]) => {
                return Err(CryoError::new(line, "logarithm of a non-positive number"))
            }
            ("fract", [Num(x)]) => Num(x.fract()),
            ("floor", [Num(x)]) => Num(x.floor()),
            ("ceil", [Num(x)]) => Num(x.ceil()),
            ("round", [Num(x)]) => Num(x.round()),
            ("min", [Num(a), Num(b)]) => Num(a.min(*b)),
            ("max", [Num(a), Num(b)]) => Num(a.max(*b)),
            ("clamp", [Num(x), Num(lo), Num(hi)]) => Num(x.max(*lo).min(*hi)),
            ("lerp", [Num(a), Num(b), Num(t)]) => Num(a + (b - a) * t),
            ("lerp", [Vec3(a), Vec3(b), Num(t)]) => Vec3([
                a[0] + (b[0] - a[0]) * t,
                a[1] + (b[1] - a[1]) * t,
                a[2] + (b[2] - a[2]) * t,
            ]),
            ("lerp_angle", [Num(a), Num(b), Num(t)]) => {
                let diff = ((b - a + 180.0).rem_euclid(360.0)) - 180.0;
                Num(a + diff * t)
            }
            ("damp", [Num(a), Num(b), Num(lambda), Num(dt)]) => {
                let t = 1.0 - (-lambda.max(0.0) * dt.max(0.0)).exp();
                Num(a + (b - a) * t)
            }
            ("damp", [Vec3(a), Vec3(b), Num(lambda), Num(dt)]) => {
                let t = 1.0 - (-lambda.max(0.0) * dt.max(0.0)).exp();
                Vec3([
                    a[0] + (b[0] - a[0]) * t,
                    a[1] + (b[1] - a[1]) * t,
                    a[2] + (b[2] - a[2]) * t,
                ])
            }
            ("remap", [Num(v), Num(a1), Num(b1), Num(a2), Num(b2)]) => {
                let t = if (b1 - a1).abs() < 1e-12 { 0.0 } else { (v - a1) / (b1 - a1) };
                Num(a2 + (b2 - a2) * t)
            }
            ("random", []) => Num(self.random()),
            ("random", [Num(a), Num(b)]) => Num(a + (b - a) * self.random()),
            ("seed_random", [Num(seed)]) => {
                let s = seed.to_bits() ^ 0x9E3779B97F4A7C15;
                self.inst.rng = if s == 0 { 1 } else { s };
                Nil
            }
            ("length", [Vec3(v)]) => Num(vlen(*v)),
            ("normalize", [Vec3(v)]) => Vec3(vnorm(*v)),
            ("dot", [Vec3(a), Vec3(b)]) => Num(a[0] * b[0] + a[1] * b[1] + a[2] * b[2]),
            ("cross", [Vec3(a), Vec3(b)]) => Vec3([
                a[1] * b[2] - a[2] * b[1],
                a[2] * b[0] - a[0] * b[2],
                a[0] * b[1] - a[1] * b[0],
            ]),
            ("distance", [Vec3(a), Vec3(b)]) => Num(vlen([a[0] - b[0], a[1] - b[1], a[2] - b[2]])),
            ("str", [v]) => limited(v.to_string(), line)?,
            ("num", [Text(s)]) => match s.trim().parse::<f64>() {
                Ok(n) => Num(n),
                Err(_) => Nil,
            },
            ("num", [Num(n)]) => Num(*n),
            ("len", [List(l)]) => Num(l.borrow().len() as f64),
            ("len", [Map(m)]) => Num(m.borrow().len() as f64),
            ("map", []) => Map(Shared::new(BTreeMap::new())),
            ("range", [Num(n)]) if *n >= 0.0 && *n <= 100_000.0 => {
                Value::list((0..n.round() as i64).map(|i| Num(i as f64)).collect())
            }
            ("format", [Text(pattern), rest @ ..]) => {
                // each `{}` is replaced by the next argument
                let mut out = String::new();
                let mut next = rest.iter();
                let mut parts = pattern.split("{}").peekable();
                while let Some(part) = parts.next() {
                    out.push_str(part);
                    if parts.peek().is_some() {
                        match next.next() {
                            Some(v) => push_text(&mut out, v, line)?,
                            None => {
                                return Err(CryoError::new(
                                    line,
                                    "`format` has more `{}` than values",
                                ))
                            }
                        }
                    }
                }
                Value::text(out)
            }
            ("type", [v]) => Value::text(v.type_name()),
            ("move_toward", [Num(a), Num(b), Num(step)]) => {
                Num(if (b - a).abs() <= step.abs() { *b } else { a + (b - a).signum() * step.abs() })
            }
            ("move_toward", [Vec3(a), Vec3(b), Num(step)]) => {
                let d = [b[0] - a[0], b[1] - a[1], b[2] - a[2]];
                let l = vlen(d);
                if l <= step.abs() || l == 0.0 {
                    Vec3(*b)
                } else {
                    let k = step.abs() / l;
                    Vec3([a[0] + d[0] * k, a[1] + d[1] * k, a[2] + d[2] * k])
                }
            }
            ("smoothstep", [Num(t)]) => {
                let t = t.clamp(0.0, 1.0);
                Num(t * t * (3.0 - 2.0 * t))
            }
            ("smoothstep", [Num(e0), Num(e1), Num(x)]) => {
                let t = if (e1 - e0).abs() < 1e-12 { 0.0 } else { ((x - e0) / (e1 - e0)).clamp(0.0, 1.0) };
                Num(t * t * (3.0 - 2.0 * t))
            }
            ("deg", [Num(r)]) => Num(r.to_degrees()),
            ("rad", [Num(d)]) => Num(d.to_radians()),
            ("wrap", [Num(x), Num(lo), Num(hi)]) if hi > lo => Num(lo + (x - lo).rem_euclid(hi - lo)),
            ("random_int", [Num(a), Num(b)]) if b.floor() >= a.ceil() => {
                let lo = a.ceil();
                let hi = b.floor();
                let span = (hi - lo + 1.0).max(1.0);
                Num(lo + (self.random() * span).floor().min(span - 1.0))
            }
            ("choose", [List(l)]) => {
                let l = l.borrow();
                if l.is_empty() {
                    Nil
                } else {
                    let i = ((self.random() * l.len() as f64) as usize).min(l.len() - 1);
                    l[i].clone()
                }
            }
            ("current_state", []) => Value::text(self.inst.state_name()),
            ("state_time", []) => Num(self.inst.state_time),
            ("len", [Text(s)]) => Num(s.chars().count() as f64),
            _ if BUILTINS.contains(&name) && name != "log" => return Err(bad()),
            // 3) engine functions
            _ => return self.host.call(None, name, args).map_err(|m| CryoError::new(line, m)),
        };
        Ok(v)
    }
}

/// Map keys are texts; numbers are accepted and converted.
fn key_of(v: &Value, line: usize) -> R<String> {
    match v {
        Value::Text(s) => Ok(s.to_string()),
        Value::Num(n) => Ok(fmt_num(*n)),
        other => Err(CryoError::new(
            line,
            format!("a map key must be `text` or `num`, but got `{}`", other.type_name()),
        )),
    }
}

fn map_insert(m: &Shared<BTreeMap<String, Value>>, key: String, v: Value, line: usize) -> R<()> {
    let mut m = m.borrow_mut();
    if m.len() >= 100_000 && !m.contains_key(&key) {
        return Err(CryoError::new(line, "map is too large (100000 entries)"));
    }
    m.insert(key, v);
    Ok(())
}

/// Adds a value to a text being built, if it stays within what a text may have.
fn push_text(out: &mut String, v: &Value, line: usize) -> R<()> {
    use fmt::Write;
    write!(out, "{v}").ok();
    if out.len() > MAX_STR_LEN {
        return Err(CryoError::new(line, "text is too long"));
    }
    Ok(())
}

fn limited(s: String, line: usize) -> R<Value> {
    if s.len() > MAX_STR_LEN {
        return Err(CryoError::new(line, "text is too long"));
    }
    Ok(Value::text(s))
}

fn out_of_range(i: usize, len: usize, line: usize) -> CryoError {
    CryoError::new(line, format!("index {i} out of range (list length {len})"))
}

fn index(i: f64, len: usize, line: usize) -> R<usize> {
    if i.fract() != 0.0 || i < 0.0 || i as usize >= len {
        return Err(CryoError::new(
            line,
            format!("index {} out of range (list length {len})", fmt_num(i)),
        ));
    }
    Ok(i as usize)
}

fn vlen(v: [f64; 3]) -> f64 {
    (v[0] * v[0] + v[1] * v[1] + v[2] * v[2]).sqrt()
}

fn vnorm(v: [f64; 3]) -> [f64; 3] {
    let l = vlen(v);
    if l < 1e-12 {
        [0.0; 3]
    } else {
        [v[0] / l, v[1] / l, v[2] / l]
    }
}

fn binary(op: BinOp, a: Value, b: Value, line: usize) -> R<Value> {
    use BinOp::*;
    use Value::*;
    let v = match (op, &a, &b) {
        (Eq, _, _) => Bool(a == b),
        (Ne, _, _) => Bool(a != b),
        (Add, Num(x), Num(y)) => Num(x + y),
        (Sub, Num(x), Num(y)) => Num(x - y),
        (Mul, Num(x), Num(y)) => Num(x * y),
        (Div | Mod, Num(_), Num(y)) if *y == 0.0 => {
            return Err(CryoError::new(line, "division by zero"))
        }
        (Div, Num(x), Num(y)) => Num(x / y),
        (Mod, Num(x), Num(y)) => Num(x.rem_euclid(*y)),
        (Pow, Num(x), Num(y)) => Num(x.powf(*y)),
        (BitAnd, Num(x), Num(y)) => Num(((*x as i64) & (*y as i64)) as f64),
        (BitOr, Num(x), Num(y)) => Num(((*x as i64) | (*y as i64)) as f64),
        (BitXor, Num(x), Num(y)) => Num(((*x as i64) ^ (*y as i64)) as f64),
        (Shl, Num(x), Num(y)) => Num(((*x as i64).wrapping_shl((*y as u32) & 63)) as f64),
        (Shr, Num(x), Num(y)) => Num(((*x as i64).wrapping_shr((*y as u32) & 63)) as f64),
        (Lt, Num(x), Num(y)) => Bool(x < y),
        (Le, Num(x), Num(y)) => Bool(x <= y),
        (Gt, Num(x), Num(y)) => Bool(x > y),
        (Ge, Num(x), Num(y)) => Bool(x >= y),
        (Add, Text(_), _) | (Add, _, Text(_)) => {
            limited(format!("{a}{b}"), line)?
        }
        (Add, Vec3(x), Vec3(y)) => Vec3([x[0] + y[0], x[1] + y[1], x[2] + y[2]]),
        (Sub, Vec3(x), Vec3(y)) => Vec3([x[0] - y[0], x[1] - y[1], x[2] - y[2]]),
        (Mul, Vec3(x), Vec3(y)) => Vec3([x[0] * y[0], x[1] * y[1], x[2] * y[2]]),
        (Mul, Vec3(x), Num(s)) | (Mul, Num(s), Vec3(x)) => Vec3([x[0] * s, x[1] * s, x[2] * s]),
        (Div, Vec3(_), Num(s)) if *s == 0.0 => {
            return Err(CryoError::new(line, "division by zero"))
        }
        (Div, Vec3(x), Num(s)) => Vec3([x[0] / s, x[1] / s, x[2] / s]),
        _ => {
            let sym = match op {
                Add => "+",
                Sub => "-",
                Mul => "*",
                Div => "/",
                Mod => "%",
                Pow => "**",
                BitAnd => "&",
                BitOr => "|",
                BitXor => "^",
                Shl => "<<",
                Shr => ">>",
                Lt => "<",
                Le => "<=",
                Gt => ">",
                Ge => ">=",
                _ => "?",
            };
            return Err(CryoError::new(
                line,
                format!("operator `{sym}` does not work between `{}` and `{}`", a.type_name(), b.type_name()),
            ));
        }
    };
    Ok(v)
}
