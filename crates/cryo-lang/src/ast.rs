//! Syntax tree of the Cryo language.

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

#[derive(Debug, Clone)]
pub struct Script {
    pub name: String,
    pub fields: Vec<FieldDecl>,
    /// Events: `on start()`, `on update(dt)`, `on collide(other)`, ...
    pub handlers: HashMap<String, Func>,
    pub funcs: HashMap<String, Func>,
    /// State machine; the first state declared is the initial one.
    pub states: Vec<StateDecl>,
}
