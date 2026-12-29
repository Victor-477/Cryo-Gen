//! The values a script works with.

use crate::ast::Type;
use std::cell::RefCell;
use std::collections::BTreeMap;
use std::fmt;
use std::rc::Rc;

pub(crate) const MAX_STR_LEN: usize = 1_000_000;
pub(crate) const MAX_LIST_LEN: usize = 100_000;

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
    Map(Shared<Map>),
    /// Object provided by the engine (`input`, `scene`, `time`...).
    Object(Rc<str>),
}

/// The entries of a map, by key in alphabetical order. Most maps in a game are small records
/// (`{ item: "key", count: 1 }`): a short list, a fraction of the size of a tree node.
#[derive(Clone, Debug)]
pub struct Map(Entries);

#[derive(Clone, Debug)]
enum Entries {
    Few(Vec<(Rc<str>, Value)>),
    Many(BTreeMap<Rc<str>, Value>),
}

const FEW: usize = 32;

impl Default for Map {
    fn default() -> Self {
        Map(Entries::Few(Vec::new()))
    }
}

impl Map {
    pub fn new() -> Map {
        Map::default()
    }
    pub(crate) fn with_capacity(n: usize) -> Map {
        Map(Entries::Few(Vec::with_capacity(n.min(FEW))))
    }
    pub fn len(&self) -> usize {
        match &self.0 {
            Entries::Few(l) => l.len(),
            Entries::Many(t) => t.len(),
        }
    }
    pub fn is_empty(&self) -> bool {
        self.len() == 0
    }
    pub fn get(&self, key: &str) -> Option<&Value> {
        match &self.0 {
            Entries::Few(l) => l.iter().find(|(k, _)| **k == *key).map(|(_, v)| v),
            Entries::Many(t) => t.get(key),
        }
    }
    pub fn contains_key(&self, key: &str) -> bool {
        self.get(key).is_some()
    }
    /// Gives back what the key had before.
    pub fn insert(&mut self, key: Rc<str>, value: Value) -> Option<Value> {
        match &mut self.0 {
            Entries::Few(l) => {
                if let Some((_, v)) = l.iter_mut().find(|(k, _)| *k == key) {
                    return Some(std::mem::replace(v, value));
                }
                if l.len() >= FEW {
                    let mut tree: BTreeMap<_, _> = std::mem::take(l).into_iter().collect();
                    tree.insert(key, value);
                    self.0 = Entries::Many(tree);
                    return None;
                }
                let at = l.partition_point(|(k, _)| *k < key);
                l.insert(at, (key, value));
                None
            }
            Entries::Many(t) => t.insert(key, value),
        }
    }
    pub fn remove(&mut self, key: &str) -> Option<Value> {
        match &mut self.0 {
            Entries::Few(l) => l.iter().position(|(k, _)| **k == *key).map(|i| l.remove(i).1),
            Entries::Many(t) => t.remove(key),
        }
    }
    pub fn clear(&mut self) {
        self.0 = Entries::Few(Vec::new());
    }
    pub fn iter(&self) -> impl Iterator<Item = (&Rc<str>, &Value)> {
        let (few, many) = match &self.0 {
            Entries::Few(l) => (Some(l.iter()), None),
            Entries::Many(t) => (None, Some(t.iter())),
        };
        few.into_iter().flatten().map(|(k, v)| (k, v)).chain(many.into_iter().flatten())
    }
    pub fn keys(&self) -> impl Iterator<Item = &Rc<str>> {
        self.iter().map(|(k, _)| k)
    }
    pub fn values(&self) -> impl Iterator<Item = &Value> {
        self.iter().map(|(_, v)| v)
    }
}

impl<K: Into<Rc<str>>> FromIterator<(K, Value)> for Map {
    fn from_iter<I: IntoIterator<Item = (K, Value)>>(entries: I) -> Map {
        let mut m = Map::new();
        for (k, v) in entries {
            m.insert(k.into(), v);
        }
        m
    }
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
impl Holds for Map {
    fn take_inner(&mut self, out: &mut Vec<Value>) {
        if self.values().any(Value::holds) {
            match std::mem::take(self).0 {
                Entries::Few(l) => out.extend(l.into_iter().map(|(_, v)| v).filter(Value::holds)),
                Entries::Many(t) => out.extend(t.into_values().filter(Value::holds)),
            }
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
        _ => plain_eq(a, b),
    }
}

/// Everything but lists and maps.
#[inline]
fn plain_eq(a: &Value, b: &Value) -> bool {
    match (a, b) {
        (Value::Nil, Value::Nil) => true,
        (Value::Num(x), Value::Num(y)) => x == y,
        (Value::Bool(x), Value::Bool(y)) => x == y,
        (Value::Text(x), Value::Text(y)) => x == y,
        (Value::Vec3(x), Value::Vec3(y)) => x == y,
        (Value::Entity(x), Value::Entity(y)) => x == y,
        (Value::Object(x), Value::Object(y)) => x == y,
        _ => false,
    }
}

impl PartialEq for Value {
    fn eq(&self, other: &Self) -> bool {
        if self.holds() && other.holds() {
            value_eq(self, other, &mut Default::default(), 0)
        } else {
            plain_eq(self, other)
        }
    }
}

impl Value {
    pub fn text(s: impl AsRef<str>) -> Value {
        Value::Text(Rc::from(s.as_ref()))
    }
    pub fn list(v: Vec<Value>) -> Value {
        Value::List(Shared::new(v))
    }
    pub fn map<K: Into<Rc<str>>>(entries: impl IntoIterator<Item = (K, Value)>) -> Value {
        Value::Map(Shared::new(entries.into_iter().collect()))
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

pub(crate) fn fmt_num(n: f64) -> String {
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_map_keeps_its_order_as_it_grows() {
        let mut m = Map::new();
        let mut check = BTreeMap::new();
        // (in no order, past the size at which it changes its inside, with repeats and removals)
        for i in 0..500u32 {
            let k = format!("k{}", i.wrapping_mul(2_654_435_761) % 90);
            if i % 5 == 4 {
                assert_eq!(m.remove(&k).is_some(), check.remove(&k).is_some());
            } else {
                let old = m.insert(Rc::from(k.as_str()), Value::Num(i as f64));
                assert_eq!(old, check.insert(k.clone(), i).map(|v| Value::Num(v as f64)));
                assert_eq!(m.get(&k), Some(&Value::Num(i as f64)));
            }
            assert_eq!(m.len(), check.len());
            assert!(m.iter().map(|(k, _)| &**k).eq(check.keys().map(|k| k.as_str())));
        }
        assert!(m.len() > FEW);
        m.clear();
        assert!(m.is_empty() && m.get("k1").is_none());
    }
}
