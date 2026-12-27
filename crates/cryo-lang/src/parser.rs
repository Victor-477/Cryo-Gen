//! Recursive-descent parser for the Cryo language.

use crate::ast::*;
use crate::lexer::{lex, Tok, Token};
use crate::CryoError;
use std::collections::HashMap;
use std::rc::Rc;

/// How deep blocks and expressions may be nested, and how many operators may follow one another
/// in one expression. More than anyone writes by hand, and little enough for the stack.
const MAX_NESTED: usize = 200;
const MAX_HEIGHT: u32 = 400;

pub fn parse(src: &str) -> Result<Script, CryoError> {
    let toks = lex(src)?;
    let mut p = Parser { toks, pos: 0, loop_depth: 0, nested: 0 };
    let script = p.script()?;
    if p.peek() != &Tok::Eof {
        return Err(p.err("expected end of file after the `script` block"));
    }
    Ok(script)
}

/// Static validation pass that can run before execution (e.g. in the editor):
/// checks `goto` state targets and other script-level invariants.
pub fn validate(script: &Script) -> Vec<CryoError> {
    let mut errors = Vec::new();
    let check_body = |stmts: &[Stmt], errors: &mut Vec<CryoError>| {
        fn walk(stmts: &[Stmt], script: &Script, errors: &mut Vec<CryoError>) {
            for s in stmts {
                match &s.kind {
                    StmtKind::Goto(name) => {
                        if !script.states.iter().any(|st| st.name == *name) {
                            errors.push(CryoError::new(
                                s.line,
                                format!("there is no state `{name}` in this script"),
                            ));
                        }
                    }
                    StmtKind::If { then, otherwise, .. } => {
                        walk(then, script, errors);
                        if let Some(o) = otherwise {
                            walk(o, script, errors);
                        }
                    }
                    StmtKind::While { body, .. }
                    | StmtKind::ForRange { body, .. }
                    | StmtKind::ForEach { body, .. } => walk(body, script, errors),
                    StmtKind::Match { arms, otherwise, .. } => {
                        for (_, body) in arms {
                            walk(body, script, errors);
                        }
                        if let Some(o) = otherwise {
                            walk(o, script, errors);
                        }
                    }
                    _ => {}
                }
            }
        }
        walk(stmts, script, errors);
    };
    for f in script.handlers.values() {
        check_body(&f.body, &mut errors);
    }
    for f in script.funcs.values() {
        check_body(&f.body, &mut errors);
    }
    for st in &script.states {
        for f in st.handlers.values() {
            check_body(&f.body, &mut errors);
        }
    }
    errors.sort_by_key(|e| e.line);
    errors
}

struct Parser {
    toks: Vec<Token>,
    pos: usize,
    loop_depth: usize,
    nested: usize,
}

impl Parser {
    fn peek(&self) -> &Tok {
        &self.toks[self.pos].tok
    }
    fn line(&self) -> usize {
        self.toks[self.pos].line
    }
    fn newline_before(&self) -> bool {
        self.toks[self.pos].newline_before
    }
    fn next(&mut self) -> Tok {
        let t = self.toks[self.pos].tok.clone();
        if self.pos < self.toks.len() - 1 {
            self.pos += 1;
        }
        t
    }
    fn err(&self, msg: impl Into<String>) -> CryoError {
        CryoError::new(self.line(), msg)
    }
    /// Runs a rule that may contain itself, up to a limit.
    fn deeper<T>(&mut self, rule: impl FnOnce(&mut Self) -> Result<T, CryoError>) -> Result<T, CryoError> {
        if self.nested >= MAX_NESTED {
            return Err(self.err("nested too deeply"));
        }
        self.nested += 1;
        let r = rule(self);
        self.nested -= 1;
        r
    }
    fn node(&self, kind: ExprKind, line: usize) -> Result<Expr, CryoError> {
        let e = Expr::new(kind, line);
        if e.height > MAX_HEIGHT {
            return Err(CryoError::new(line, "this expression is too long; use variables for its parts"));
        }
        Ok(e)
    }
    fn eat(&mut self, t: &Tok) -> bool {
        if self.peek() == t {
            self.next();
            true
        } else {
            false
        }
    }
    fn expect(&mut self, t: Tok, what: &str) -> Result<(), CryoError> {
        if self.peek() == &t {
            self.next();
            Ok(())
        } else {
            Err(self.err(format!("expected {what}, found {}", describe(self.peek()))))
        }
    }
    fn ident(&mut self, what: &str) -> Result<String, CryoError> {
        match self.peek().clone() {
            Tok::Ident(s) => {
                self.next();
                Ok(s)
            }
            t => Err(self.err(format!("expected {what}, found {}", describe(&t)))),
        }
    }

    fn ty(&mut self) -> Result<Type, CryoError> {
        let line = self.line();
        let name = self.ident("a type")?;
        Ok(match name.as_str() {
            "num" => Type::Num,
            "bool" => Type::Bool,
            "text" => Type::Text,
            "vec3" => Type::Vec3,
            "entity" => Type::Entity,
            "list" => Type::List,
            "map" => Type::Map,
            "any" => Type::Any,
            _ => {
                return Err(CryoError::new(
                    line,
                    format!(
                        "unknown type `{name}` (use num, bool, text, vec3, entity, list, map or any)"
                    ),
                ))
            }
        })
    }

    fn opt_ty(&mut self) -> Result<Option<Type>, CryoError> {
        if self.eat(&Tok::Colon) {
            Ok(Some(self.ty()?))
        } else {
            Ok(None)
        }
    }

    fn script(&mut self) -> Result<Script, CryoError> {
        self.expect(Tok::Script, "`script`")?;
        let name = self.ident("the script name")?;
        self.expect(Tok::LBrace, "`{`")?;
        let mut s =
            Script {
            name,
            fields: vec![],
            handlers: HashMap::new(),
            funcs: HashMap::new(),
            states: vec![],
        };
        loop {
            let line = self.line();
            match self.peek().clone() {
                Tok::RBrace => {
                    self.next();
                    break;
                }
                Tok::Prop | Tok::Var => {
                    let is_prop = self.next() == Tok::Prop;
                    let name = self.ident("the field name")?;
                    if s.fields.iter().any(|f| f.name == name) {
                        return Err(CryoError::new(line, format!("field `{name}` declared twice")));
                    }
                    let ty = self.opt_ty()?;
                    self.expect(Tok::Assign, "`=` with the initial value")?;
                    let default = self.expr()?;
                    self.eat(&Tok::Semi);
                    s.fields.push(FieldDecl { name, ty, default, is_prop, line });
                }
                Tok::On => {
                    self.next();
                    let f = self.func()?;
                    if s.handlers.contains_key(&f.name) {
                        return Err(CryoError::new(
                            line,
                            format!("event `{}` declared twice", f.name),
                        ));
                    }
                    s.handlers.insert(f.name.clone(), f);
                }
                Tok::Fn => {
                    self.next();
                    let f = self.func()?;
                    if s.funcs.contains_key(&f.name) {
                        return Err(CryoError::new(
                            line,
                            format!("function `{}` declared twice", f.name),
                        ));
                    }
                    s.funcs.insert(f.name.clone(), f);
                }
                // `state` is only a keyword here, so scripts may still use it as a name
                Tok::Ident(w) if w == "state" => {
                    self.next();
                    let name = self.ident("the state name")?;
                    if s.states.iter().any(|st| st.name == name) {
                        return Err(CryoError::new(line, format!("state `{name}` declared twice")));
                    }
                    self.expect(Tok::LBrace, "`{`")?;
                    let mut handlers = HashMap::new();
                    while !self.eat(&Tok::RBrace) {
                        let l = self.line();
                        if !self.eat(&Tok::On) {
                            return Err(self.err(format!(
                                "only `on` events are allowed inside a state; found {}",
                                describe(self.peek())
                            )));
                        }
                        let f = self.func()?;
                        if handlers.contains_key(&f.name) {
                            return Err(CryoError::new(
                                l,
                                format!("event `{}` declared twice in state `{name}`", f.name),
                            ));
                        }
                        handlers.insert(f.name.clone(), f);
                    }
                    s.states.push(StateDecl { name, handlers, line });
                }
                Tok::Eof => return Err(self.err("missing `}` to close the script")),
                t => {
                    return Err(self.err(format!(
                        "only `prop`, `var`, `on`, `fn` and `state` are allowed inside a script; found {}",
                        describe(&t)
                    )))
                }
            }
        }
        Ok(s)
    }

    fn func(&mut self) -> Result<Func, CryoError> {
        let line = self.line();
        let name = self.ident("a name")?;
        self.expect(Tok::LParen, "`(`")?;
        let mut params = vec![];
        while self.peek() != &Tok::RParen {
            let pline = self.line();
            let name = self.ident("the parameter name")?;
            if params.iter().any(|p: &Param| p.name == name) {
                return Err(CryoError::new(
                    pline,
                    format!("parameter `{name}` declared twice"),
                ));
            }
            let ty = self.opt_ty()?;
            params.push(Param { name, ty });
            if !self.eat(&Tok::Comma) {
                break;
            }
        }
        self.expect(Tok::RParen, "`)`")?;
        let ret = if self.eat(&Tok::Arrow) { Some(self.ty()?) } else { None };
        let body = self.block()?;
        Ok(Func { name, params, ret, body, line })
    }

    fn block(&mut self) -> Result<Vec<Stmt>, CryoError> {
        self.expect(Tok::LBrace, "`{`")?;
        let mut out = vec![];
        while self.peek() != &Tok::RBrace {
            if self.peek() == &Tok::Eof {
                return Err(self.err("missing `}` to close the block"));
            }
            out.push(self.stmt()?);
            while self.eat(&Tok::Semi) {}
        }
        self.next();
        Ok(out)
    }

    fn stmt(&mut self) -> Result<Stmt, CryoError> {
        self.deeper(Self::stmt_rule)
    }

    fn stmt_rule(&mut self) -> Result<Stmt, CryoError> {
        let line = self.line();
        let kind = match self.peek().clone() {
            Tok::Let | Tok::Var => {
                let mutable = self.next() == Tok::Var;
                let name = self.ident("the variable name")?;
                let ty = self.opt_ty()?;
                self.expect(Tok::Assign, "`=`")?;
                let value = self.expr()?;
                StmtKind::Decl { name, ty, value, mutable }
            }
            Tok::If => {
                self.next();
                return self.if_rest(line);
            }
            Tok::While => {
                self.next();
                let cond = self.expr()?;
                self.loop_depth += 1;
                let body = self.block();
                self.loop_depth -= 1;
                StmtKind::While { cond, body: body? }
            }
            Tok::For => {
                self.next();
                let var = self.ident("the `for` variable")?;
                self.expect(Tok::In, "`in`")?;
                let first = self.expr()?;
                if self.eat(&Tok::DotDot) {
                    let to = self.expr()?;
                    self.loop_depth += 1;
                    let body = self.block();
                    self.loop_depth -= 1;
                    StmtKind::ForRange { var, from: first, to, body: body? }
                } else {
                    self.loop_depth += 1;
                    let body = self.block();
                    self.loop_depth -= 1;
                    StmtKind::ForEach { var, iter: first, body: body? }
                }
            }
            Tok::Match => {
                self.next();
                let value = self.expr()?;
                self.expect(Tok::LBrace, "`{`")?;
                let mut arms = vec![];
                let mut otherwise = None;
                while !self.eat(&Tok::RBrace) {
                    let arm_line = self.line();
                    if self.peek() == &Tok::Eof {
                        return Err(self.err("missing `}` to close the `match`"));
                    }
                    if self.eat(&Tok::Else) {
                        if otherwise.is_some() {
                            return Err(CryoError::new(
                                arm_line,
                                "`match` already has an `else` arm",
                            ));
                        }
                        self.expect(Tok::FatArrow, "`=>`")?;
                        otherwise = Some(self.arm_body()?);
                    } else {
                        if otherwise.is_some() {
                            return Err(CryoError::new(
                                arm_line,
                                "`else` must be the last arm of a `match`",
                            ));
                        }
                        let mut values = vec![self.expr()?];
                        while self.eat(&Tok::Comma) {
                            values.push(self.expr()?);
                        }
                        self.expect(Tok::FatArrow, "`=>`")?;
                        arms.push((values, self.arm_body()?));
                    }
                    while self.eat(&Tok::Semi) || self.eat(&Tok::Comma) {}
                }
                StmtKind::Match { value, arms, otherwise }
            }
            Tok::Goto => {
                self.next();
                StmtKind::Goto(self.ident("the state name")?)
            }
            Tok::Return => {
                self.next();
                let has_value = !self.newline_before()
                    && !matches!(self.peek(), Tok::RBrace | Tok::Semi | Tok::Eof);
                StmtKind::Return(if has_value { Some(self.expr()?) } else { None })
            }
            Tok::Break => {
                if self.loop_depth == 0 {
                    return Err(CryoError::new(line, "`break` can only be used inside a loop"));
                }
                self.next();
                StmtKind::Break
            }
            Tok::Continue => {
                if self.loop_depth == 0 {
                    return Err(CryoError::new(line, "`continue` can only be used inside a loop"));
                }
                self.next();
                StmtKind::Continue
            }
            _ => {
                let target = self.expr()?;
                let op = match self.peek() {
                    Tok::Assign => Some(None),
                    Tok::PlusEq => Some(Some(BinOp::Add)),
                    Tok::MinusEq => Some(Some(BinOp::Sub)),
                    Tok::StarEq => Some(Some(BinOp::Mul)),
                    Tok::SlashEq => Some(Some(BinOp::Div)),
                    Tok::PercentEq => Some(Some(BinOp::Mod)),
                    _ => None,
                };
                match op {
                    Some(op) => {
                        if !matches!(
                            target.kind,
                            ExprKind::Ident(_) | ExprKind::Member(..) | ExprKind::Index(..)
                        ) {
                            return Err(self.err("the left-hand side of `=` cannot be assigned to"));
                        }
                        self.next();
                        let value = self.expr()?;
                        StmtKind::Assign { target, op, value }
                    }
                    None => StmtKind::Expr(target),
                }
            }
        };
        Ok(Stmt { kind, line })
    }

    /// The body of a `match` arm: a block, or a single statement.
    fn arm_body(&mut self) -> Result<Vec<Stmt>, CryoError> {
        if self.peek() == &Tok::LBrace {
            self.block()
        } else {
            Ok(vec![self.stmt()?])
        }
    }

    fn if_rest(&mut self, line: usize) -> Result<Stmt, CryoError> {
        let cond = self.expr()?;
        let then = self.block()?;
        let otherwise = if self.eat(&Tok::Else) {
            if self.peek() == &Tok::If {
                let l = self.line();
                self.next();
                Some(vec![self.deeper(|p| p.if_rest(l))?])
            } else {
                Some(self.block()?)
            }
        } else {
            None
        };
        Ok(Stmt { kind: StmtKind::If { cond, then, otherwise }, line })
    }

    // ---------- expressions ----------

    fn expr(&mut self) -> Result<Expr, CryoError> {
        self.deeper(Self::ternary)
    }

    fn ternary(&mut self) -> Result<Expr, CryoError> {
        let cond = self.binary(0)?;
        if self.peek() == &Tok::Question && !self.newline_before() {
            let line = self.line();
            self.next();
            let then_e = self.expr()?;
            self.expect(Tok::Colon, "`:` in conditional expression")?;
            let else_e = self.expr()?;
            return self.node(ExprKind::Ternary(Box::new(cond), Box::new(then_e), Box::new(else_e)), line);
        }
        Ok(cond)
    }

    fn binop(&self) -> Option<(BinOp, u8, bool)> {
        // (op, precedence, right_associative)
        // A `-` at the start of a new line begins another statement.
        Some(match self.peek() {
            Tok::QuestionQuestion => (BinOp::Coalesce, 1, false),
            Tok::Or => (BinOp::Or, 2, false),
            Tok::And => (BinOp::And, 3, false),
            Tok::Pipe => (BinOp::BitOr, 4, false),
            Tok::Caret => (BinOp::BitXor, 5, false),
            Tok::Amp => (BinOp::BitAnd, 6, false),
            Tok::Eq => (BinOp::Eq, 7, false),
            Tok::Ne => (BinOp::Ne, 7, false),
            Tok::Lt => (BinOp::Lt, 8, false),
            Tok::Le => (BinOp::Le, 8, false),
            Tok::Gt => (BinOp::Gt, 8, false),
            Tok::Ge => (BinOp::Ge, 8, false),
            Tok::Shl => (BinOp::Shl, 9, false),
            Tok::Shr => (BinOp::Shr, 9, false),
            Tok::Plus => (BinOp::Add, 10, false),
            Tok::Minus if !self.newline_before() => (BinOp::Sub, 10, false),
            Tok::Star => (BinOp::Mul, 11, false),
            Tok::Slash => (BinOp::Div, 11, false),
            Tok::Percent => (BinOp::Mod, 11, false),
            Tok::StarStar => (BinOp::Pow, 12, true),
            _ => return None,
        })
    }

    fn binary(&mut self, min_prec: u8) -> Result<Expr, CryoError> {
        let mut lhs = self.unary()?;
        while let Some((op, prec, right_assoc)) = self.binop() {
            if prec < min_prec {
                break;
            }
            let line = self.line();
            self.next();
            let next_min = if right_assoc { prec } else { prec + 1 };
            let rhs = self.deeper(|p| p.binary(next_min))?;
            lhs = self.node(ExprKind::Binary(op, Box::new(lhs), Box::new(rhs)), line)?;
        }
        Ok(lhs)
    }

    fn unary(&mut self) -> Result<Expr, CryoError> {
        let line = self.line();
        match self.peek() {
            Tok::Minus => {
                self.next();
                // `-2 ** 2` is -(2 ** 2)
                let e = self.deeper(|p| p.binary(POWER))?;
                Ok(Expr::new(ExprKind::Neg(Box::new(e)), line))
            }
            Tok::Not => {
                self.next();
                // `not a == b` is not (a == b); `not a and b` is (not a) and b
                let e = self.deeper(|p| p.binary(AFTER_NOT))?;
                Ok(Expr::new(ExprKind::Not(Box::new(e)), line))
            }
            _ => self.postfix(),
        }
    }

    fn postfix(&mut self) -> Result<Expr, CryoError> {
        let mut e = self.primary()?;
        loop {
            let line = self.line();
            match self.peek() {
                Tok::Dot => {
                    self.next();
                    // a keyword is a fine name here: `doors.in`
                    let name = match self.peek() {
                        t if keyword_name(t).is_some() => {
                            let t = self.next();
                            keyword_name(&t).unwrap_or_default().to_string()
                        }
                        _ => self.ident("the member name after `.`")?,
                    };
                    e = self.node(ExprKind::Member(Box::new(e), name), line)?;
                }
                Tok::LParen if !self.newline_before() => {
                    self.next();
                    let args = self.args(Tok::RParen)?;
                    e = self.node(ExprKind::Call(Box::new(e), args), line)?;
                }
                Tok::LBracket if !self.newline_before() => {
                    self.next();
                    let idx = self.expr()?;
                    self.expect(Tok::RBracket, "`]`")?;
                    e = self.node(ExprKind::Index(Box::new(e), Box::new(idx)), line)?;
                }
                _ => break,
            }
        }
        Ok(e)
    }

    fn args(&mut self, close: Tok) -> Result<Vec<Expr>, CryoError> {
        let mut args = vec![];
        while self.peek() != &close {
            args.push(self.expr()?);
            if !self.eat(&Tok::Comma) {
                break;
            }
        }
        let what = if close == Tok::RParen { "`)`" } else { "`]`" };
        self.expect(close, what)?;
        Ok(args)
    }

    fn primary(&mut self) -> Result<Expr, CryoError> {
        let line = self.line();
        let kind = match self.next() {
            Tok::Num(n) => ExprKind::Num(n),
            Tok::Str(s) => ExprKind::Str(Rc::from(s)),
            Tok::FStr(s) => parse_fstring(&s, line, self.nested)?,
            Tok::True => ExprKind::Bool(true),
            Tok::False => ExprKind::Bool(false),
            Tok::Nil => ExprKind::Nil,
            Tok::Ident(s) => ExprKind::Ident(s),
            Tok::LParen => {
                let e = self.expr()?;
                self.expect(Tok::RParen, "`)`")?;
                return Ok(e);
            }
            Tok::LBracket => ExprKind::List(self.args(Tok::RBracket)?),
            Tok::LBrace => {
                let mut pairs = vec![];
                while self.peek() != &Tok::RBrace {
                    let kline = self.line();
                    let key = match self.next() {
                        Tok::Ident(s) | Tok::Str(s) => {
                            Expr::new(ExprKind::Str(Rc::from(s)), kline)
                        }
                        Tok::Num(n) => Expr::new(ExprKind::Num(n), kline),
                        t if keyword_name(&t).is_some() => {
                            Expr::new(ExprKind::Str(Rc::from(keyword_name(&t).unwrap_or_default())), kline)
                        }
                        t => {
                            return Err(CryoError::new(
                                kline,
                                format!("expected a map key (a name or a text), found {}", describe(&t)),
                            ))
                        }
                    };
                    self.expect(Tok::Colon, "`:` after the map key")?;
                    pairs.push((key, self.expr()?));
                    if !self.eat(&Tok::Comma) {
                        break;
                    }
                }
                self.expect(Tok::RBrace, "`}` to close the map")?;
                ExprKind::Map(pairs)
            }
            t => {
                return Err(CryoError::new(
                    line,
                    format!("expected an expression, found {}", describe(&t)),
                ))
            }
        };
        self.node(kind, line)
    }
}

/// What binds tighter than a minus sign (`**`), and than `not` (everything but `and`, `or`, `??`).
const POWER: u8 = 12;
const AFTER_NOT: u8 = 4;

/// Parses an `f"..."` interpolated string into `ExprKind::Interp`.
fn parse_fstring(src: &str, line: usize, nested: usize) -> Result<ExprKind, CryoError> {
    let chars: Vec<char> = src.chars().collect();
    let mut parts: Vec<Expr> = vec![];
    let mut lit = String::new();
    let mut i = 0;
    while i < chars.len() {
        match chars[i] {
            '\\' if matches!(chars.get(i + 1), Some('{') | Some('}') | Some('\\')) => {
                lit.push(chars[i + 1]);
                i += 2;
            }
            '{' => {
                if !lit.is_empty() {
                    parts.push(Expr::new(ExprKind::Str(Rc::from(std::mem::take(&mut lit))), line));
                }
                i += 1;
                let start = i;
                let mut depth = 1usize;
                let mut in_str = false;
                while i < chars.len() && depth > 0 {
                    let c = chars[i];
                    if in_str {
                        if c == '\\' {
                            i += 2;
                            continue;
                        }
                        if c == '"' {
                            in_str = false;
                        }
                    } else {
                        match c {
                            '"' => in_str = true,
                            '{' => depth += 1,
                            '}' => depth -= 1,
                            _ => {}
                        }
                    }
                    if depth > 0 {
                        i += 1;
                    }
                }
                if depth != 0 {
                    return Err(CryoError::new(line, "interpolated string has unclosed `{`"));
                }
                let inner: String = chars[start..i].iter().collect();
                i += 1; // skip `}`
                if inner.trim().is_empty() {
                    return Err(CryoError::new(line, "empty `{}` inside interpolated string"));
                }
                let mut toks = lex(&inner).map_err(|e| CryoError::new(line, e.message))?;
                for t in &mut toks {
                    t.line = line;
                }
                let mut sub = Parser { toks, pos: 0, loop_depth: 0, nested };
                let e = sub.expr()?;
                if sub.peek() != &Tok::Eof {
                    return Err(CryoError::new(
                        line,
                        "unexpected token inside interpolated string `{...}`",
                    ));
                }
                parts.push(e);
            }
            '}' => {
                return Err(CryoError::new(line, "unmatched `}` in interpolated string (use `\\}` for a literal brace)"));
            }
            c => {
                lit.push(c);
                i += 1;
            }
        }
    }
    if !lit.is_empty() || parts.is_empty() {
        parts.push(Expr::new(ExprKind::Str(Rc::from(lit)), line));
    }
    if parts.len() == 1 {
        if let ExprKind::Str(s) = &parts[0].kind {
            return Ok(ExprKind::Str(s.clone()));
        }
    }
    Ok(ExprKind::Interp(parts))
}

/// The name of a keyword (`state` is not one for the lexer).
fn keyword_name(t: &Tok) -> Option<&'static str> {
    crate::lexer::KEYWORDS.iter().copied().find(|k| crate::lexer::keyword(k).as_ref() == Some(t))
}

fn describe(t: &Tok) -> String {
    if let Some(k) = keyword_name(t) {
        return format!("the word `{k}`, which has a meaning in the language");
    }
    match t {
        Tok::Num(n) => format!("the number {n}"),
        Tok::Str(_) | Tok::FStr(_) => "a text".into(),
        Tok::Ident(s) => format!("`{s}`"),
        Tok::Eof => "the end of the file".into(),
        Tok::LBrace => "`{`".into(),
        Tok::RBrace => "`}`".into(),
        Tok::LParen => "`(`".into(),
        Tok::RParen => "`)`".into(),
        Tok::LBracket => "`[`".into(),
        Tok::RBracket => "`]`".into(),
        Tok::Assign => "`=`".into(),
        Tok::PlusEq => "`+=`".into(),
        Tok::MinusEq => "`-=`".into(),
        Tok::StarEq => "`*=`".into(),
        Tok::SlashEq => "`/=`".into(),
        Tok::PercentEq => "`%=`".into(),
        Tok::FatArrow => "`=>`".into(),
        Tok::Arrow => "`->`".into(),
        Tok::DotDot => "`..`".into(),
        Tok::Question => "`?`".into(),
        Tok::QuestionQuestion => "`??`".into(),
        Tok::StarStar => "`**`".into(),
        other => format!("{other:?}").to_lowercase(),
    }
}
