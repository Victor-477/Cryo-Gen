//! The functions of the language, and the methods of lists, maps, texts and vectors.

use crate::ast::BinOp;
use crate::interp::{stop, State, Stop, R};
use crate::value::{fmt_num, Map, Shared, MAX_LIST_LEN, MAX_STR_LEN};
use crate::Value;
use std::rc::Rc;

/// Names known when a script is loaded: finding one while it runs costs nothing.
macro_rules! names {
    ($(#[$doc:meta])* $kind:ident { $($variant:ident = $name:literal),* $(,)? }) => {
        $(#[$doc])*
        #[derive(Clone, Copy, PartialEq, Eq, Debug)]
        pub(crate) enum $kind { $($variant),* }
        #[allow(dead_code)] // (not every table needs its list of names)
        impl $kind {
            pub(crate) const ALL: &'static [&'static str] = &[$($name),*];
            pub(crate) fn named(name: &str) -> Option<$kind> {
                match name { $($name => Some($kind::$variant),)* _ => None }
            }
            pub(crate) fn name(self) -> &'static str {
                Self::ALL[self as usize]
            }
        }
    };
}

names!(
    /// Built-in functions. (`log` belongs to the engine.)
    Fun {
        Vec3 = "vec3", Abs = "abs", Sign = "sign", Sin = "sin", Cos = "cos", Tan = "tan", Asin = "asin", Acos = "acos",
        Atan = "atan", Atan2 = "atan2", Sqrt = "sqrt", Pow = "pow", Exp = "exp", Ln = "ln", Fract = "fract",
        Floor = "floor", Ceil = "ceil", Round = "round", Min = "min", Max = "max", Clamp = "clamp", Lerp = "lerp",
        LerpAngle = "lerp_angle", Damp = "damp", Remap = "remap", Random = "random", SeedRandom = "seed_random",
        Length = "length", Normalize = "normalize", Dot = "dot", Cross = "cross", Distance = "distance", Str = "str",
        Num = "num", Len = "len", Range = "range", Format = "format", Type = "type", MoveToward = "move_toward",
        Smoothstep = "smoothstep", Deg = "deg", Rad = "rad", Wrap = "wrap", Choose = "choose", RandomInt = "random_int",
        CurrentState = "current_state", StateTime = "state_time", NewMap = "map",
    }
);

names!(
    /// Methods of lists, maps, texts and vectors.
    Method {
        Push = "push", Extend = "extend", Pop = "pop", Len = "len", IsEmpty = "is_empty", Clear = "clear",
        Contains = "contains", Remove = "remove", Insert = "insert", Slice = "slice", IndexOf = "index_of",
        First = "first", Last = "last", Reverse = "reverse", Sort = "sort", Join = "join", Copy = "copy",
        Has = "has", Get = "get", Merge = "merge", Keys = "keys", Values = "values",
        Upper = "upper", Lower = "lower", StartsWith = "starts_with", EndsWith = "ends_with", Trim = "trim",
        Replace = "replace", Split = "split", Find = "find", Sub = "sub",
        Length = "length", LengthSq = "length_sq", Normalized = "normalized", Distance = "distance", Dot = "dot",
        Cross = "cross", Lerp = "lerp", Reflect = "reflect", Project = "project", Abs = "abs", Xz = "xz",
        ClampLength = "clamp_length",
    }
);

/// The methods each kind of value has.
pub(crate) const METHODS: [(&str, &[&str]); 4] = [
    (
        "text",
        &[
            "len", "is_empty", "upper", "lower", "contains", "starts_with", "ends_with", "trim", "replace", "split", "find",
            "sub",
        ],
    ),
    (
        "list",
        &[
            "push", "extend", "pop", "len", "is_empty", "clear", "contains", "remove", "insert", "slice", "index_of", "first",
            "last", "reverse", "sort", "join", "copy",
        ],
    ),
    ("map", &["len", "is_empty", "has", "get", "remove", "merge", "keys", "values", "clear", "copy"]),
    (
        "vec3",
        &[
            "length", "length_sq", "normalized", "distance", "dot", "cross", "lerp", "reflect", "project", "abs", "xz",
            "clamp_length",
        ],
    ),
];

/// Functions of numbers alone, called without going through values.
pub(crate) fn of_one(f: Fun) -> Option<fn(f64) -> f64> {
    Some(match f {
        Fun::Abs => f64::abs,
        Fun::Sign => sign,
        Fun::Sin => f64::sin,
        Fun::Cos => f64::cos,
        Fun::Tan => f64::tan,
        Fun::Asin => |x| x.clamp(-1.0, 1.0).asin(),
        Fun::Acos => |x| x.clamp(-1.0, 1.0).acos(),
        Fun::Atan => f64::atan,
        Fun::Exp => f64::exp,
        Fun::Fract => f64::fract,
        Fun::Floor => f64::floor,
        Fun::Ceil => f64::ceil,
        Fun::Round => f64::round,
        Fun::Deg => f64::to_degrees,
        Fun::Rad => f64::to_radians,
        _ => return None,
    })
}

pub(crate) fn of_two(f: Fun) -> Option<fn(f64, f64) -> f64> {
    Some(match f {
        Fun::Min => f64::min,
        Fun::Max => f64::max,
        Fun::Pow => f64::powf,
        Fun::Atan2 => f64::atan2,
        _ => return None,
    })
}

pub(crate) fn of_three(f: Fun) -> Option<fn(f64, f64, f64) -> f64> {
    Some(match f {
        Fun::Clamp => |x, lo, hi| x.max(lo).min(hi),
        Fun::Lerp => |a, b, t| a + (b - a) * t,
        Fun::MoveToward => |a, b, step| if (b - a).abs() <= step.abs() { b } else { a + (b - a).signum() * step.abs() },
        _ => return None,
    })
}

fn sign(x: f64) -> f64 {
    if x > 0.0 {
        1.0
    } else if x < 0.0 {
        -1.0
    } else {
        0.0
    }
}

fn random(rng: &mut u64) -> f64 {
    // xorshift64*
    let mut x = *rng;
    x ^= x >> 12;
    x ^= x << 25;
    x ^= x >> 27;
    *rng = x;
    (x.wrapping_mul(0x2545F4914F6CDD1D) >> 11) as f64 / (1u64 << 53) as f64
}

fn ease(lambda: f64, dt: f64) -> f64 {
    1.0 - (-lambda.max(0.0) * dt.max(0.0)).exp()
}

/// Calls a built-in function.
pub(crate) fn call(f: Fun, args: &[Value], state: &mut State, at: u32) -> R<Value> {
    use Value::*;
    // (the ones of numbers alone; three of them also take vectors)
    match args {
        [Num(x)] => {
            if let Some(g) = of_one(f) {
                return Ok(Num(g(*x)));
            }
        }
        [Num(a), Num(b)] => {
            if let Some(g) = of_two(f) {
                return Ok(Num(g(*a, *b)));
            }
        }
        [Num(a), Num(b), Num(c)] => {
            if let Some(g) = of_three(f) {
                return Ok(Num(g(*a, *b, *c)));
            }
        }
        _ => {}
    }
    Ok(match (f, args) {
        (Fun::Vec3, [Num(x), Num(y), Num(z)]) => Vec3([*x, *y, *z]),
        (Fun::Vec3, [Num(x)]) => Vec3([*x, *x, *x]),
        (Fun::Vec3, []) => Vec3([0.0; 3]),
        (Fun::Sqrt, [Num(x)]) if *x >= 0.0 => Num(x.sqrt()),
        (Fun::Sqrt, [Num(_)]) => return stop(at, tr!("square root of a negative number", "raiz quadrada de um número negativo")),
        (Fun::Ln, [Num(x)]) if *x > 0.0 => Num(x.ln()),
        (Fun::Ln, [Num(_)]) => {
            return stop(at, tr!("logarithm of a non-positive number", "logaritmo de um número que não é positivo"))
        }
        (Fun::Lerp, [Vec3(a), Vec3(b), Num(t)]) => Vec3(mix(*a, *b, *t)),
        (Fun::LerpAngle, [Num(a), Num(b), Num(t)]) => {
            let diff = ((b - a + 180.0).rem_euclid(360.0)) - 180.0;
            Num(a + diff * t)
        }
        (Fun::Damp, [Num(a), Num(b), Num(lambda), Num(dt)]) => Num(a + (b - a) * ease(*lambda, *dt)),
        (Fun::Damp, [Vec3(a), Vec3(b), Num(lambda), Num(dt)]) => Vec3(mix(*a, *b, ease(*lambda, *dt))),
        (Fun::Remap, [Num(v), Num(a1), Num(b1), Num(a2), Num(b2)]) => {
            let t = if (b1 - a1).abs() < 1e-12 { 0.0 } else { (v - a1) / (b1 - a1) };
            Num(a2 + (b2 - a2) * t)
        }
        (Fun::Random, []) => Num(random(&mut state.rng)),
        (Fun::Random, [Num(a), Num(b)]) => Num(a + (b - a) * random(&mut state.rng)),
        (Fun::SeedRandom, [Num(seed)]) => {
            let s = seed.to_bits() ^ 0x9E3779B97F4A7C15;
            state.rng = if s == 0 { 1 } else { s };
            Nil
        }
        (Fun::Length, [Vec3(v)]) => Num(vlen(*v)),
        (Fun::Normalize, [Vec3(v)]) => Vec3(vnorm(*v)),
        (Fun::Dot, [Vec3(a), Vec3(b)]) => Num(dot(*a, *b)),
        (Fun::Cross, [Vec3(a), Vec3(b)]) => Vec3(cross(*a, *b)),
        (Fun::Distance, [Vec3(a), Vec3(b)]) => Num(vlen([a[0] - b[0], a[1] - b[1], a[2] - b[2]])),
        (Fun::Str, [v]) => limited(v.to_string(), at)?,
        (Fun::Num, [Text(s)]) => match s.trim().parse::<f64>() {
            Ok(n) => Num(n),
            Err(_) => Nil,
        },
        (Fun::Num, [Num(n)]) => Num(*n),
        (Fun::Len, [List(l)]) => Num(l.borrow().len() as f64),
        (Fun::Len, [Map(m)]) => Num(m.borrow().len() as f64),
        (Fun::Len, [Text(s)]) => Num(s.chars().count() as f64),
        (Fun::NewMap, []) => Map(Shared::new(Default::default())),
        (Fun::Range, [Num(n)]) if *n >= 0.0 && *n <= 100_000.0 => {
            Value::list((0..n.round() as i64).map(|i| Num(i as f64)).collect())
        }
        (Fun::Format, [Text(pattern), rest @ ..]) => {
            // each `{}` is replaced by the next argument
            let mut out = String::new();
            let mut next = rest.iter();
            let mut parts = pattern.split("{}").peekable();
            while let Some(part) = parts.next() {
                out.push_str(part);
                if parts.peek().is_some() {
                    match next.next() {
                        Some(v) => push_text(&mut out, v, at)?,
                        None => {
                            return stop(at, tr!("`format` has more `{{}}` than values", "`format` tem mais `{{}}` do que valores"))
                        }
                    }
                }
            }
            Value::text(out)
        }
        (Fun::Type, [v]) => Value::text(v.type_name()),
        (Fun::MoveToward, [Vec3(a), Vec3(b), Num(step)]) => {
            let d = [b[0] - a[0], b[1] - a[1], b[2] - a[2]];
            let l = vlen(d);
            if l <= step.abs() || l == 0.0 {
                Vec3(*b)
            } else {
                let k = step.abs() / l;
                Vec3([a[0] + d[0] * k, a[1] + d[1] * k, a[2] + d[2] * k])
            }
        }
        (Fun::Smoothstep, [Num(t)]) => {
            let t = t.clamp(0.0, 1.0);
            Num(t * t * (3.0 - 2.0 * t))
        }
        (Fun::Smoothstep, [Num(e0), Num(e1), Num(x)]) => {
            let t = if (e1 - e0).abs() < 1e-12 { 0.0 } else { ((x - e0) / (e1 - e0)).clamp(0.0, 1.0) };
            Num(t * t * (3.0 - 2.0 * t))
        }
        (Fun::Wrap, [Num(x), Num(lo), Num(hi)]) if hi > lo => Num(lo + (x - lo).rem_euclid(hi - lo)),
        (Fun::RandomInt, [Num(a), Num(b)]) if b.floor() >= a.ceil() => {
            let lo = a.ceil();
            let hi = b.floor();
            let span = (hi - lo + 1.0).max(1.0);
            Num(lo + (random(&mut state.rng) * span).floor().min(span - 1.0))
        }
        (Fun::Choose, [List(l)]) => {
            let l = l.borrow();
            if l.is_empty() {
                Nil
            } else {
                let i = ((random(&mut state.rng) * l.len() as f64) as usize).min(l.len() - 1);
                l[i].clone()
            }
        }
        (Fun::CurrentState, []) => Value::text(state.name()),
        (Fun::StateTime, []) => Num(state.time),
        _ => {
            let types: Vec<&str> = args.iter().map(|a| a.type_name()).collect();
            let (name, types) = (f.name(), types.join(", "));
            return stop(at, tr!("`{name}` does not accept the arguments ({types})", "`{name}` não aceita os argumentos ({types})"));
        }
    })
}

/// Calls a method of a list, a map, a text or a vector. `name`: as it was written (`method` is
/// `None` for names that none of them has).
pub(crate) fn method(base: &Value, method: Option<Method>, name: &str, args: &[Value], at: u32) -> R<Value> {
    let too_large = || stop(at, tr!("list is too large ({MAX_LIST_LEN} items)", "a lista ficou grande demais ({MAX_LIST_LEN} itens)"));
    let kind = base.type_name();
    if let Some(method) = method {
        match base {
            Value::List(l) => match (method, args) {
                (Method::Push, [v]) => {
                    let mut lb = l.borrow_mut();
                    if lb.len() >= MAX_LIST_LEN {
                        return too_large();
                    }
                    lb.push(v.clone());
                    return Ok(Value::Nil);
                }
                (Method::Extend, [Value::List(other)]) => {
                    let extra = other.borrow().clone();
                    let mut lb = l.borrow_mut();
                    if lb.len() + extra.len() > MAX_LIST_LEN {
                        return too_large();
                    }
                    lb.extend(extra);
                    return Ok(Value::Nil);
                }
                (Method::Pop, []) => return Ok(l.borrow_mut().pop().unwrap_or(Value::Nil)),
                (Method::Len, []) => return Ok(Value::Num(l.borrow().len() as f64)),
                (Method::IsEmpty, []) => return Ok(Value::Bool(l.borrow().is_empty())),
                (Method::Clear, []) => {
                    // (what was in it is dropped once the list is free again)
                    let old = std::mem::take(&mut *l.borrow_mut());
                    drop(old);
                    return Ok(Value::Nil);
                }
                (Method::Contains, [v]) => return Ok(Value::Bool(l.borrow().contains(v))),
                (Method::Remove, [Value::Num(i)]) => {
                    let mut l = l.borrow_mut();
                    let n = l.len();
                    return Ok(l.remove(index(*i, n, at)?));
                }
                (Method::Insert, [Value::Num(i), v]) => {
                    let mut l = l.borrow_mut();
                    if l.len() >= MAX_LIST_LEN {
                        return too_large();
                    }
                    let n = l.len();
                    let slot = if *i == n as f64 { n } else { index(*i, n, at)? };
                    l.insert(slot, v.clone());
                    return Ok(Value::Nil);
                }
                (Method::Slice, [Value::Num(from), Value::Num(to)]) if *from >= 0.0 && *to >= 0.0 => {
                    let lb = l.borrow();
                    let a = (*from as usize).min(lb.len());
                    let b = (*to as usize).min(lb.len());
                    return Ok(Value::list(if a <= b { lb[a..b].to_vec() } else { vec![] }));
                }
                (Method::IndexOf, [v]) => {
                    return Ok(Value::Num(l.borrow().iter().position(|x| x == v).map(|i| i as f64).unwrap_or(-1.0)))
                }
                (Method::First, []) => return Ok(l.borrow().first().cloned().unwrap_or(Value::Nil)),
                (Method::Last, []) => return Ok(l.borrow().last().cloned().unwrap_or(Value::Nil)),
                (Method::Reverse, []) => {
                    l.borrow_mut().reverse();
                    return Ok(Value::Nil);
                }
                (Method::Sort, []) => {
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
                        return stop(
                            at,
                            tr!(
                                "`sort` needs a list of only numbers or only texts",
                                "`sort` precisa de uma lista só de números ou só de textos"
                            ),
                        );
                    }
                    return Ok(Value::Nil);
                }
                (Method::Join, [Value::Text(sep)]) => {
                    let mut out = String::new();
                    for (i, v) in l.borrow().iter().enumerate() {
                        if i > 0 {
                            out.push_str(sep);
                        }
                        push_text(&mut out, v, at)?;
                    }
                    return limited(out, at);
                }
                (Method::Copy, []) => return Ok(Value::list(l.borrow().clone())),
                _ => {}
            },
            Value::Map(m) => match (method, args) {
                (Method::Len, []) => return Ok(Value::Num(m.borrow().len() as f64)),
                (Method::IsEmpty, []) => return Ok(Value::Bool(m.borrow().is_empty())),
                (Method::Has, [Value::Text(s)]) => return Ok(Value::Bool(m.borrow().contains_key(s))),
                (Method::Has, [k]) => return Ok(Value::Bool(m.borrow().contains_key(&key_of(k, at)?))),
                (Method::Get, [Value::Text(s), default]) => {
                    return Ok(m.borrow().get(s).cloned().unwrap_or_else(|| default.clone()))
                }
                (Method::Get, [k, default]) => {
                    return Ok(m.borrow().get(&key_of(k, at)?).cloned().unwrap_or_else(|| default.clone()))
                }
                (Method::Remove, [Value::Text(s)]) => return Ok(m.borrow_mut().remove(s).unwrap_or(Value::Nil)),
                (Method::Remove, [k]) => return Ok(m.borrow_mut().remove(&key_of(k, at)?).unwrap_or(Value::Nil)),
                (Method::Merge, [Value::Map(other)]) => {
                    let pairs: Vec<(Rc<str>, Value)> = other.borrow().iter().map(|(k, v)| (k.clone(), v.clone())).collect();
                    for (k, v) in pairs {
                        map_insert(m, k, v, at)?;
                    }
                    return Ok(Value::Nil);
                }
                (Method::Keys, []) => return Ok(Value::list(m.borrow().keys().map(|k| Value::Text(k.clone())).collect())),
                (Method::Values, []) => return Ok(Value::list(m.borrow().values().cloned().collect())),
                (Method::Clear, []) => {
                    let old = std::mem::take(&mut *m.borrow_mut());
                    drop(old);
                    return Ok(Value::Nil);
                }
                (Method::Copy, []) => return Ok(Value::Map(Shared::new(m.borrow().clone()))),
                _ => {}
            },
            Value::Text(s) => match (method, args) {
                (Method::Len, []) => return Ok(Value::Num(s.chars().count() as f64)),
                (Method::IsEmpty, []) => return Ok(Value::Bool(s.is_empty())),
                (Method::Upper, []) => return limited(s.to_uppercase(), at),
                (Method::Lower, []) => return limited(s.to_lowercase(), at),
                (Method::Contains, [Value::Text(t)]) => return Ok(Value::Bool(s.contains(&**t))),
                (Method::StartsWith, [Value::Text(t)]) => return Ok(Value::Bool(s.starts_with(&**t))),
                (Method::EndsWith, [Value::Text(t)]) => return Ok(Value::Bool(s.ends_with(&**t))),
                (Method::Trim, []) => return Ok(Value::text(s.trim())),
                (Method::Replace, [Value::Text(a), Value::Text(b)]) => {
                    let grows = s.matches(&**a).count().saturating_mul(b.len().saturating_sub(a.len()));
                    if s.len().saturating_add(grows) > MAX_STR_LEN {
                        return too_long(at);
                    }
                    return Ok(Value::text(s.replace(&**a, b)));
                }
                (Method::Split, [Value::Text(sep)]) if !sep.is_empty() => {
                    if s.matches(&**sep).count() >= MAX_LIST_LEN {
                        return too_large();
                    }
                    return Ok(Value::list(s.split(&**sep).map(Value::text).collect()));
                }
                (Method::Find, [Value::Text(t)]) => {
                    return Ok(Value::Num(match s.find(&**t) {
                        Some(byte) => s[..byte].chars().count() as f64,
                        None => -1.0,
                    }))
                }
                (Method::Sub, [Value::Num(from), Value::Num(count)]) if *from >= 0.0 && *count >= 0.0 => {
                    return Ok(Value::text(s.chars().skip(*from as usize).take(*count as usize).collect::<String>()))
                }
                _ => {}
            },
            Value::Vec3(v) => match (method, args) {
                (Method::Length, []) => return Ok(Value::Num(vlen(*v))),
                (Method::LengthSq, []) => return Ok(Value::Num(dot(*v, *v))),
                (Method::Normalized, []) => return Ok(Value::Vec3(vnorm(*v))),
                (Method::Distance, [Value::Vec3(b)]) => {
                    return Ok(Value::Num(vlen([v[0] - b[0], v[1] - b[1], v[2] - b[2]])))
                }
                (Method::Dot, [Value::Vec3(b)]) => return Ok(Value::Num(dot(*v, *b))),
                (Method::Cross, [Value::Vec3(b)]) => return Ok(Value::Vec3(cross(*v, *b))),
                (Method::Lerp, [Value::Vec3(b), Value::Num(t)]) => return Ok(Value::Vec3(mix(*v, *b, *t))),
                (Method::Reflect, [Value::Vec3(n)]) => {
                    let n = vnorm(*n);
                    let d = 2.0 * dot(*v, n);
                    return Ok(Value::Vec3([v[0] - d * n[0], v[1] - d * n[1], v[2] - d * n[2]]));
                }
                (Method::Project, [Value::Vec3(onto)]) => {
                    let denom = dot(*onto, *onto);
                    if denom < 1e-12 {
                        return Ok(Value::Vec3([0.0; 3]));
                    }
                    let k = dot(*v, *onto) / denom;
                    return Ok(Value::Vec3([onto[0] * k, onto[1] * k, onto[2] * k]));
                }
                (Method::Abs, []) => return Ok(Value::Vec3(v.map(f64::abs))),
                (Method::Xz, []) => return Ok(Value::Vec3([v[0], 0.0, v[2]])),
                (Method::ClampLength, [Value::Num(max)]) => {
                    let l = vlen(*v);
                    if l > *max && l > 1e-12 {
                        let k = max.max(0.0) / l;
                        return Ok(Value::Vec3(v.map(|c| c * k)));
                    }
                    return Ok(Value::Vec3(*v));
                }
                _ => {}
            },
            _ => {}
        }
    }
    match base {
        Value::Nil => stop(
            at,
            tr!(
                "tried to call `{name}` on `nil` (does the entity exist?)",
                "`{name}` foi chamado em `nil` (a entidade existe?)"
            ),
        ),
        Value::List(_) | Value::Map(_) | Value::Text(_) | Value::Vec3(_) => stop(
            at,
            tr!("`{kind}` has no method `{name}` with these arguments", "`{kind}` não tem o método `{name}` com esses argumentos"),
        ),
        _ => stop(at, tr!("`{kind}` has no method `{name}`", "`{kind}` não tem o método `{name}`")),
    }
}

/// Map keys are texts; numbers are accepted and converted.
pub(crate) fn key_of(v: &Value, at: u32) -> R<Rc<str>> {
    match v {
        Value::Text(s) => Ok(s.clone()),
        Value::Num(n) => Ok(Rc::from(fmt_num(*n))),
        other => {
            let kind = other.type_name();
            stop(
                at,
                tr!(
                    "a map key must be `text` or `num`, but got `{kind}`",
                    "a chave de um mapa deve ser `text` ou `num`, mas veio `{kind}`"
                ),
            )
        }
    }
}

pub(crate) fn map_insert(m: &Shared<Map>, key: Rc<str>, v: Value, at: u32) -> R<()> {
    let mut m = m.borrow_mut();
    if m.len() >= 100_000 && !m.contains_key(&key) {
        return stop(at, tr!("map is too large (100000 entries)", "o mapa ficou grande demais (100000 chaves)"));
    }
    let old = m.insert(key, v);
    // (dropped once the map is free again)
    drop(m);
    drop(old);
    Ok(())
}

#[cold]
fn too_long<T>(at: u32) -> R<T> {
    stop(at, tr!("text is too long", "o texto ficou longo demais"))
}

/// Adds a value to a text being built, if it stays within what a text may have.
pub(crate) fn push_text(out: &mut String, v: &Value, at: u32) -> R<()> {
    use std::fmt::Write;
    match v {
        Value::Text(s) => out.push_str(s),
        v => write!(out, "{v}").unwrap_or_default(),
    }
    if out.len() > MAX_STR_LEN {
        return too_long(at);
    }
    Ok(())
}

fn limited(s: String, at: u32) -> R<Value> {
    if s.len() > MAX_STR_LEN {
        return too_long(at);
    }
    Ok(Value::text(s))
}

#[cold]
pub(crate) fn out_of_range<T>(i: String, len: usize, at: u32) -> R<T> {
    stop(at, tr!("index {i} out of range (list length {len})", "índice {i} fora da lista (que tem {len})"))
}

pub(crate) fn index(i: f64, len: usize, at: u32) -> R<usize> {
    if i.fract() != 0.0 || i < 0.0 || i as usize >= len {
        return out_of_range(fmt_num(i), len, at);
    }
    Ok(i as usize)
}

fn vlen(v: [f64; 3]) -> f64 {
    dot(v, v).sqrt()
}

fn vnorm(v: [f64; 3]) -> [f64; 3] {
    let l = vlen(v);
    if l < 1e-12 {
        [0.0; 3]
    } else {
        [v[0] / l, v[1] / l, v[2] / l]
    }
}

fn dot(a: [f64; 3], b: [f64; 3]) -> f64 {
    a[0] * b[0] + a[1] * b[1] + a[2] * b[2]
}

fn cross(a: [f64; 3], b: [f64; 3]) -> [f64; 3] {
    [a[1] * b[2] - a[2] * b[1], a[2] * b[0] - a[0] * b[2], a[0] * b[1] - a[1] * b[0]]
}

fn mix(a: [f64; 3], b: [f64; 3], t: f64) -> [f64; 3] {
    [a[0] + (b[0] - a[0]) * t, a[1] + (b[1] - a[1]) * t, a[2] + (b[2] - a[2]) * t]
}

#[cold]
pub(crate) fn by_zero(at: u32) -> Box<Stop> {
    Box::new(Stop::Error { at, message: tr!("division by zero", "divisão por zero") })
}

/// An operation between two numbers.
#[inline(always)]
pub(crate) fn math(op: BinOp, x: f64, y: f64, at: u32) -> Result<f64, Box<Stop>> {
    Ok(match op {
        BinOp::Add => x + y,
        BinOp::Sub => x - y,
        BinOp::Mul => x * y,
        BinOp::Div | BinOp::Mod if y == 0.0 => return Err(by_zero(at)),
        BinOp::Div => x / y,
        BinOp::Mod => x.rem_euclid(y),
        BinOp::Pow => x.powf(y),
        BinOp::BitAnd => ((x as i64) & (y as i64)) as f64,
        BinOp::BitOr => ((x as i64) | (y as i64)) as f64,
        BinOp::BitXor => ((x as i64) ^ (y as i64)) as f64,
        BinOp::Shl => ((x as i64).wrapping_shl((y as u32) & 63)) as f64,
        BinOp::Shr => ((x as i64).wrapping_shr((y as u32) & 63)) as f64,
        _ => f64::NAN,
    })
}

#[inline(always)]
pub(crate) fn compare(op: BinOp, x: f64, y: f64) -> bool {
    match op {
        BinOp::Eq => x == y,
        BinOp::Ne => x != y,
        BinOp::Lt => x < y,
        BinOp::Le => x <= y,
        BinOp::Gt => x > y,
        _ => x >= y,
    }
}

/// An operation between any two values.
pub(crate) fn binary(op: BinOp, a: &Value, b: &Value, at: u32) -> R<Value> {
    use BinOp::*;
    use Value::*;
    Ok(match (op, a, b) {
        (Eq, _, _) => Bool(a == b),
        (Ne, _, _) => Bool(a != b),
        (Lt | Le | Gt | Ge, Num(x), Num(y)) => Bool(compare(op, *x, *y)),
        (_, Num(x), Num(y)) => Num(math(op, *x, *y, at)?),
        (Add, Text(_), _) | (Add, _, Text(_)) => {
            let mut out = std::string::String::new();
            push_text(&mut out, a, at)?;
            push_text(&mut out, b, at)?;
            Value::text(out)
        }
        (Add, Vec3(x), Vec3(y)) => Vec3([x[0] + y[0], x[1] + y[1], x[2] + y[2]]),
        (Sub, Vec3(x), Vec3(y)) => Vec3([x[0] - y[0], x[1] - y[1], x[2] - y[2]]),
        (Mul, Vec3(x), Vec3(y)) => Vec3([x[0] * y[0], x[1] * y[1], x[2] * y[2]]),
        (Mul, Vec3(x), Num(s)) | (Mul, Num(s), Vec3(x)) => Vec3([x[0] * s, x[1] * s, x[2] * s]),
        (Div, Vec3(_), Num(s)) if *s == 0.0 => return Err(by_zero(at)),
        (Div, Vec3(x), Num(s)) => Vec3([x[0] / s, x[1] / s, x[2] / s]),
        _ => {
            let (sym, a, b) = (op.symbol(), a.type_name(), b.type_name());
            return stop(
                at,
                tr!("operator `{sym}` does not work between `{a}` and `{b}`", "o operador `{sym}` não funciona entre `{a}` e `{b}`"),
            );
        }
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn each_kind_has_the_methods_the_table_says() {
        let (num, text, vec) = (Value::Num(0.0), Value::text("a"), Value::Vec3([1.0, 2.0, 3.0]));
        // (new ones for each call: methods change them)
        let list = || Value::list(vec![Value::text("a"), Value::text("b")]);
        let map = || Value::map([("a", Value::Num(1.0))]);
        let calls = || {
            vec![
                vec![],
                vec![num.clone()],
                vec![text.clone()],
                vec![list()],
                vec![map()],
                vec![vec.clone()],
                vec![num.clone(), num.clone()],
                vec![text.clone(), text.clone()],
                vec![vec.clone(), num.clone()],
            ]
        };
        for (kind, table) in METHODS {
            for name in Method::ALL {
                let works = calls().iter().any(|args| {
                    let base = match kind {
                        "text" => text.clone(),
                        "list" => list(),
                        "map" => map(),
                        _ => vec.clone(),
                    };
                    method(&base, Method::named(name), name, args, 1).is_ok()
                });
                assert_eq!(works, table.contains(name), "{kind}.{name}");
            }
            assert!(table.iter().all(|n| Method::named(n).is_some()), "{kind}");
        }
    }
}
