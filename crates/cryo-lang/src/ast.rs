//! Syntax tree of the Cryo language.

use crate::code::Program;
use crate::CryoError;
use std::cell::OnceCell;
use std::collections::HashMap;
use std::rc::Rc;

#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Type {
    Num,
    Bool,
    Text,
    Vec3,
    Entity,
    List,
    Map,
    Any,
}

impl Type {
    pub fn name(self) -> &'static str {
        match self {
            Type::Num => "num",
            Type::Bool => "bool",
            Type::Text => "text",
            Type::Vec3 => "vec3",
            Type::Entity => "entity",
            Type::List => "list",
            Type::Map => "map",
            Type::Any => "any",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub enum BinOp {
    Add,
    Sub,
    Mul,
    Div,
    Mod,
    Pow,
    BitAnd,
    BitOr,
    BitXor,
    Shl,
    Shr,
    Eq,
    Ne,
    Lt,
    Le,
    Gt,
    Ge,
    And,
    Or,
    Coalesce,
}

impl BinOp {
    pub fn symbol(self) -> &'static str {
        match self {
            BinOp::Add => "+",
            BinOp::Sub => "-",
            BinOp::Mul => "*",
            BinOp::Div => "/",
            BinOp::Mod => "%",
            BinOp::Pow => "**",
            BinOp::BitAnd => "&",
            BinOp::BitOr => "|",
            BinOp::BitXor => "^",
            BinOp::Shl => "<<",
            BinOp::Shr => ">>",
            BinOp::Eq => "==",
            BinOp::Ne => "!=",
            BinOp::Lt => "<",
            BinOp::Le => "<=",
            BinOp::Gt => ">",
            BinOp::Ge => ">=",
            BinOp::And => "and",
            BinOp::Or => "or",
            BinOp::Coalesce => "??",
        }
    }
}

#[derive(Debug, Clone)]
pub struct Expr {
    pub kind: ExprKind,
    pub line: usize,
    /// How many expressions are one inside the other, this one included.
    pub height: u32,
}

impl Expr {
    pub fn new(kind: ExprKind, line: usize) -> Expr {
        let of = |list: &[Expr]| list.iter().map(|e| e.height).max().unwrap_or(0);
        let inner = match &kind {
            ExprKind::Num(_) | ExprKind::Str(_) | ExprKind::Bool(_) | ExprKind::Nil | ExprKind::Ident(_) => 0,
            ExprKind::Interp(l) | ExprKind::List(l) => of(l),
            ExprKind::Map(l) => l.iter().map(|(k, v)| k.height.max(v.height)).max().unwrap_or(0),
            ExprKind::Neg(a) | ExprKind::Not(a) | ExprKind::Member(a, _) => a.height,
            ExprKind::Ternary(a, b, c) => a.height.max(b.height).max(c.height),
            ExprKind::Binary(_, a, b) | ExprKind::Index(a, b) => a.height.max(b.height),
            ExprKind::Call(a, l) => a.height.max(of(l)),
        };
        Expr { kind, line, height: inner + 1 }
    }
}

#[derive(Debug, Clone)]
pub enum ExprKind {
    Num(f64),
    Str(Rc<str>),
    /// Interpolated string: `f"HP: {hp}/{max_hp}"`
    Interp(Vec<Expr>),
    Bool(bool),
    Nil,
    Ident(String),
    List(Vec<Expr>),
    /// `{ key: value, "other key": value }`
    Map(Vec<(Expr, Expr)>),
    Neg(Box<Expr>),
    Not(Box<Expr>),
    /// `cond ? then_expr : else_expr`
    Ternary(Box<Expr>, Box<Expr>, Box<Expr>),
    Binary(BinOp, Box<Expr>, Box<Expr>),
    Member(Box<Expr>, String),
    Index(Box<Expr>, Box<Expr>),
    Call(Box<Expr>, Vec<Expr>),
}

#[derive(Debug, Clone)]
pub struct Stmt {
    pub kind: StmtKind,
    pub line: usize,
}

#[derive(Debug, Clone)]
pub enum StmtKind {
    /// `let` (immutable) or `var` (mutable)
    Decl { name: String, ty: Option<Type>, value: Expr, mutable: bool },
    Assign { target: Expr, op: Option<BinOp>, value: Expr },
    If { cond: Expr, then: Vec<Stmt>, otherwise: Option<Vec<Stmt>> },
    While { cond: Expr, body: Vec<Stmt> },
    /// `for i in a..b`
    ForRange { var: String, from: Expr, to: Expr, body: Vec<Stmt> },
    /// `for item in list`
    ForEach { var: String, iter: Expr, body: Vec<Stmt> },
    /// `match value { a, b => { ... } else => { ... } }`
    Match { value: Expr, arms: Vec<(Vec<Expr>, Vec<Stmt>)>, otherwise: Option<Vec<Stmt>> },
    /// `goto name`: switch the script to another `state`
    Goto(String),
    Return(Option<Expr>),
    Break,
    Continue,
    Expr(Expr),
}

#[derive(Debug, Clone)]
pub struct Param {
    pub name: String,
    pub ty: Option<Type>,
}

#[derive(Debug, Clone)]
pub struct Func {
    pub name: String,
    pub params: Vec<Param>,
    pub ret: Option<Type>,
    pub body: Vec<Stmt>,
    pub line: usize,
}

impl Func {
    /// Goes through everything that is done in it, what is inside an `if` or a loop too.
    pub fn each(&self, visit: &mut dyn FnMut(&Stmt)) {
        each(&self.body, visit);
    }
}

fn each(body: &[Stmt], visit: &mut dyn FnMut(&Stmt)) {
    for s in body {
        visit(s);
        match &s.kind {
            StmtKind::If { then, otherwise, .. } => {
                each(then, visit);
                otherwise.iter().for_each(|b| each(b, visit));
            }
            StmtKind::While { body, .. } | StmtKind::ForRange { body, .. } | StmtKind::ForEach { body, .. } => each(body, visit),
            StmtKind::Match { arms, otherwise, .. } => {
                arms.iter().for_each(|(_, b)| each(b, visit));
                otherwise.iter().for_each(|b| each(b, visit));
            }
            _ => {}
        }
    }
}

#[derive(Debug, Clone)]
pub struct FieldDecl {
    pub name: String,
    pub ty: Option<Type>,
    pub default: Expr,
    /// `prop` shows up in the editor's Inspector; `var` is internal state.
    pub is_prop: bool,
    pub line: usize,
}

/// `state name { on enter() {} on update(dt) {} on exit() {} }`
#[derive(Debug, Clone)]
pub struct StateDecl {
    pub name: String,
    pub handlers: HashMap<String, Func>,
    pub line: usize,
}

/// `use "scripts/util.cryo"`: the functions, fields and events of another file, as if they were
/// written in this one.
#[derive(Debug, Clone)]
pub struct Use {
    /// From the project's folder.
    pub path: String,
    pub line: usize,
    /// Read by [`crate::load`].
    pub script: Option<Rc<Script>>,
}

#[derive(Debug, Clone)]
pub struct Script {
    pub name: String,
    pub uses: Vec<Use>,
    pub fields: Vec<FieldDecl>,
    /// Events: `on start()`, `on update(dt)`, `on collide(other)`, ...
    pub handlers: HashMap<String, Func>,
    pub funcs: HashMap<String, Func>,
    /// State machine; the first state declared is the initial one.
    pub states: Vec<StateDecl>,
    /// The script prepared to run, and what is wrong in it (see [`crate::validate`]).
    pub(crate) program: OnceCell<Result<Ready, CryoError>>,
}

pub(crate) type Ready = (Rc<Program>, Vec<CryoError>);

impl Script {
    /// The lines of this file, in order, where the debugger can stop: where something is done.
    pub fn stops(&self) -> Vec<usize> {
        let mut lines = vec![];
        let states = self.states.iter().flat_map(|s| s.handlers.values());
        self.funcs.values().chain(self.handlers.values()).chain(states).for_each(|f| f.each(&mut |s| lines.push(s.line)));
        lines.sort();
        lines.dedup();
        lines
    }

    /// Prepared the first time it is needed.
    pub(crate) fn ready(&self) -> &Result<Ready, CryoError> {
        self.program.get_or_init(|| crate::code::compile(self).map(|(p, errors)| (Rc::new(p), errors)))
    }
    pub(crate) fn program(&self) -> Result<Rc<Program>, CryoError> {
        match self.ready() {
            Ok((p, _)) => Ok(p.clone()),
            Err(e) => Err(e.clone()),
        }
    }
}
