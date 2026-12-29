//! What the 1.x versions promise to go on reading: a list of everything that the files of a
//! project may hold (`testdata/frozen/files.txt`), one of everything that scripts may use
//! (`testdata/frozen/scripts.txt`), and projects made by old versions (`testdata/old`).
//!
//! New lines go into the lists with `CRYO_FREEZE=1 cargo test frozen`. Lines do not come out:
//! a file that changes gets a step in `format.rs`, and the list the new shape under it.

use serde::de::{self, DeserializeOwned, DeserializeSeed, IntoDeserializer, Visitor};
use std::cell::RefCell;
use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};

fn testdata() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("testdata")
}

/// What a type may hold in a file, found by reading one made of whatever the type asks for.
#[derive(Default)]
struct Asked {
    /// `entities[].light.color: num`, and `= "Name"` for each value of an enum.
    lines: RefCell<BTreeSet<String>>,
    /// Of each enum: how many values it has, and which one is being given.
    choices: RefCell<BTreeMap<String, (usize, usize)>>,
    /// The enums met in this reading.
    met: RefCell<BTreeSet<String>>,
    /// Only the fields that are in this list are in the file, if there is one.
    only: Option<BTreeSet<String>>,
}

impl Asked {
    /// Reads the type once for each choice there is inside of it, and calls `each` with the results.
    fn all<T: DeserializeOwned>(&self, name: &str, mut each: impl FnMut(T)) {
        loop {
            self.met.borrow_mut().clear();
            each(T::deserialize(Field { asked: self, at: name.to_string() }).unwrap_or_else(|e| panic!("{name}: {}", e.0)));
            // the next value of an enum, once the ones inside of it had all of theirs
            let (met, mut choices) = (self.met.borrow(), self.choices.borrow_mut());
            let left: Vec<String> = met.iter().filter(|m| choices[*m].1 + 1 < choices[*m].0).cloned().collect();
            let next: Vec<&String> = left.iter().filter(|m| !left.iter().any(|o| o != *m && o.starts_with(m.as_str()))).collect();
            if next.is_empty() {
                return;
            }
            next.into_iter().for_each(|n| choices.get_mut(n).unwrap().1 += 1);
        }
    }
}

#[derive(Debug)]
struct Error(String);

impl std::fmt::Display for Error {
    fn fmt(&self, f: &mut std::fmt::Formatter) -> std::fmt::Result {
        f.write_str(&self.0)
    }
}
impl std::error::Error for Error {}
impl de::Error for Error {
    fn custom<T: std::fmt::Display>(m: T) -> Error {
        Error(m.to_string())
    }
}

#[derive(Clone)]
struct Field<'a> {
    asked: &'a Asked,
    at: String,
}

impl Field<'_> {
    fn inside(&self, more: &str) -> Self {
        Field { asked: self.asked, at: format!("{}{more}", self.at) }
    }
    fn note(&self, what: &str) {
        self.asked.lines.borrow_mut().insert(format!("{}: {what}", self.at));
    }
}

macro_rules! simple {
    ($($ask:ident $visit:ident $value:expr, $what:expr;)*) => {
        $(fn $ask<V: Visitor<'de>>(self, v: V) -> Result<V::Value, Error> {
            self.note($what);
            v.$visit($value)
        })*
    };
}

impl<'de> de::Deserializer<'de> for Field<'_> {
    type Error = Error;
    simple! {
        deserialize_bool visit_bool true, "yes or no";
        deserialize_i8 visit_i8 1, "whole"; deserialize_i16 visit_i16 1, "whole"; deserialize_i32 visit_i32 1, "whole"; deserialize_i64 visit_i64 1, "whole";
        deserialize_u8 visit_u8 1, "whole"; deserialize_u16 visit_u16 1, "whole"; deserialize_u32 visit_u32 1, "whole"; deserialize_u64 visit_u64 1, "whole";
        deserialize_f32 visit_f32 0.5, "num"; deserialize_f64 visit_f64 0.5, "num";
        deserialize_str visit_str "t", "text"; deserialize_string visit_str "t", "text"; deserialize_char visit_char 't', "text";
        deserialize_any visit_f64 0.5, "anything";
    }
    fn deserialize_option<V: Visitor<'de>>(self, v: V) -> Result<V::Value, Error> {
        v.visit_some(self)
    }
    fn deserialize_unit<V: Visitor<'de>>(self, v: V) -> Result<V::Value, Error> {
        v.visit_unit()
    }
    fn deserialize_unit_struct<V: Visitor<'de>>(self, _: &'static str, v: V) -> Result<V::Value, Error> {
        v.visit_unit()
    }
    fn deserialize_newtype_struct<V: Visitor<'de>>(self, _: &'static str, v: V) -> Result<V::Value, Error> {
        v.visit_newtype_struct(self)
    }
    fn deserialize_seq<V: Visitor<'de>>(self, v: V) -> Result<V::Value, Error> {
        v.visit_seq(Items { field: self.inside("[]"), left: 1 })
    }
    fn deserialize_tuple<V: Visitor<'de>>(self, len: usize, v: V) -> Result<V::Value, Error> {
        v.visit_seq(Items { field: self.inside(&format!("[{len}]")), left: len })
    }
    fn deserialize_tuple_struct<V: Visitor<'de>>(self, _: &'static str, len: usize, v: V) -> Result<V::Value, Error> {
        self.deserialize_tuple(len, v)
    }
    fn deserialize_map<V: Visitor<'de>>(self, v: V) -> Result<V::Value, Error> {
        // (a type with the fields of another one among its own does not say which they are)
        let asks = std::fmt::from_fn(|f| v.expecting(f)).to_string();
        match asks.as_str() {
            "struct EchoZone" => v.visit_map(Fields { field: self, names: &["amount", "seconds", "soft", "edge"], named: true }),
            other => {
                assert!(!other.starts_with("struct"), "{other}: its fields must be listed here");
                v.visit_map(Fields { field: self.inside("{}"), names: &["1"], named: false })
            }
        }
    }
    fn deserialize_struct<V: Visitor<'de>>(self, _: &'static str, names: &'static [&'static str], v: V) -> Result<V::Value, Error> {
        v.visit_map(Fields { field: self, names, named: true })
    }
    fn deserialize_enum<V: Visitor<'de>>(self, _: &'static str, names: &'static [&'static str], v: V) -> Result<V::Value, Error> {
        let names: Vec<&str> = names.iter().copied().filter(|n| self.asked.only.as_ref().is_none_or(|o| o.contains(&format!("{} = \"{n}\"", self.at)))).collect();
        let which = self.asked.choices.borrow_mut().entry(self.at.clone()).or_insert((names.len(), 0)).1;
        self.asked.met.borrow_mut().insert(self.at.clone());
        self.asked.lines.borrow_mut().insert(format!("{} = \"{}\"", self.at, names[which]));
        v.visit_enum(Choice { inside: self.inside(&format!(".{}", names[which])), name: names[which] })
    }
    fn deserialize_ignored_any<V: Visitor<'de>>(self, v: V) -> Result<V::Value, Error> {
        v.visit_unit()
    }
    serde::forward_to_deserialize_any! { i128 u128 bytes byte_buf identifier }
}

struct Items<'a> {
    field: Field<'a>,
    left: usize,
}

impl<'de> de::SeqAccess<'de> for Items<'_> {
    type Error = Error;
    fn next_element_seed<T: DeserializeSeed<'de>>(&mut self, seed: T) -> Result<Option<T::Value>, Error> {
        if self.left == 0 {
            return Ok(None);
        }
        self.left -= 1;
        seed.deserialize(self.field.clone()).map(Some)
    }
}

struct Fields<'a> {
    field: Field<'a>,
    names: &'static [&'static str],
    named: bool,
}

impl<'de> de::MapAccess<'de> for Fields<'_> {
    type Error = Error;
    fn next_key_seed<K: DeserializeSeed<'de>>(&mut self, seed: K) -> Result<Option<K::Value>, Error> {
        // (in the list, what a field holds comes after its name and one of these)
        while let (Some(only), Some(name), true) = (&self.field.asked.only, self.names.first(), self.named) {
            let at = format!("{}.{name}", self.field.at);
            if only.iter().any(|l| l.strip_prefix(&at).is_some_and(|r| r.starts_with([':', '.', '[', '{', ' ']))) {
                break;
            }
            self.names = &self.names[1..];
        }
        let Some(name) = self.names.first() else { return Ok(None) };
        seed.deserialize(IntoDeserializer::<Error>::into_deserializer(*name)).map(Some)
    }
    fn next_value_seed<T: DeserializeSeed<'de>>(&mut self, seed: T) -> Result<T::Value, Error> {
        let name = self.names[0];
        self.names = &self.names[1..];
        seed.deserialize(if self.named { self.field.inside(&format!(".{name}")) } else { self.field.clone() })
    }
}

struct Choice<'a> {
    inside: Field<'a>,
    name: &'a str,
}

impl<'de, 'a> de::EnumAccess<'de> for Choice<'a> {
    type Error = Error;
    type Variant = Field<'a>;
    fn variant_seed<T: DeserializeSeed<'de>>(self, seed: T) -> Result<(T::Value, Field<'a>), Error> {
        Ok((seed.deserialize(IntoDeserializer::<Error>::into_deserializer(self.name))?, self.inside))
    }
}

impl<'de> de::VariantAccess<'de> for Field<'_> {
    type Error = Error;
    fn unit_variant(self) -> Result<(), Error> {
        Ok(())
    }
    fn newtype_variant_seed<T: DeserializeSeed<'de>>(self, seed: T) -> Result<T::Value, Error> {
        seed.deserialize(self)
    }
    fn tuple_variant<V: Visitor<'de>>(self, len: usize, v: V) -> Result<V::Value, Error> {
        de::Deserializer::deserialize_tuple(self, len, v)
    }
    fn struct_variant<V: Visitor<'de>>(self, names: &'static [&'static str], v: V) -> Result<V::Value, Error> {
        v.visit_map(Fields { field: self, names, named: true })
    }
}

/// Everything the files of a project may hold now. With `only`, the files have nothing but that.
/// Each file read must be the same after it is written and read again.
fn files(only: Option<&BTreeSet<String>>) -> BTreeSet<String> {
    let asked = Asked { only: only.cloned(), ..Default::default() };
    fn every<T: DeserializeOwned + serde::Serialize>(asked: &Asked, name: &str) {
        asked.all::<T>(name, |file| {
            let written = serde_json::to_string(&file).unwrap();
            let again: T = serde_json::from_str(&written).unwrap_or_else(|e| panic!("{name}: {e} in {written}"));
            assert_eq!(serde_json::to_string(&again).unwrap(), written, "{name}");
        });
    }
    every::<crate::scene::Scene>(&asked, "scene");
    every::<crate::prefab::File>(&asked, "prefab");
    every::<crate::clips::List>(&asked, "clips");
    every::<crate::project::ProjectFile>(&asked, "project");
    every::<crate::menus::Menus>(&asked, "menus");
    every::<crate::hud::Hud>(&asked, "hud");
    every::<crate::rpg::Rpg>(&asked, "rpg");
    every::<crate::input::File>(&asked, "input");
    every::<crate::fx::Emitter>(&asked, "effect");
    every::<crate::animator::Animator>(&asked, "animator");
    every::<crate::video::Header>(&asked, "video");
    every::<crate::settings::Settings>(&asked, "settings");
    asked.lines.into_inner()
}

/// A list of `testdata/frozen`, with what `now` has that it does not when asked to (`CRYO_FREEZE`).
fn frozen(name: &str, now: &BTreeSet<String>) -> BTreeSet<String> {
    let path = testdata().join("frozen").join(name);
    let read = std::fs::read_to_string(&path).unwrap_or_default();
    let mut list: BTreeSet<String> = read.lines().filter(|l| !l.is_empty()).map(str::to_string).collect();
    if std::env::var_os("CRYO_FREEZE").is_some() {
        list.extend(now.iter().cloned());
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(&path, list.iter().map(|l| format!("{l}\n")).collect::<String>()).unwrap();
    }
    list
}

/// Everything that a file of 1.0 may hold is still read, under the same name and as the same
/// thing, and a file with nothing newer than that is still understood.
#[test]
fn frozen_files_are_read_for_ever() {
    let now = files(None);
    let list = frozen("files.txt", &now);
    let gone: Vec<&String> = list.difference(&now).collect();
    assert!(gone.is_empty(), "files of older versions have this, and it would not be read (it needs a step in format.rs): {gone:#?}");
    let new: Vec<&String> = now.difference(&list).collect();
    assert!(new.is_empty(), "this is new in the files: check its name and that it can be absent, and run with CRYO_FREEZE=1 to keep it for ever: {new:#?}");
    assert_eq!(files(Some(&list)), list);
}

/// Everything scripts may use now: `scene: find(name: text): entity`, and the names the engine
/// knows inside of texts, `effect "campfire"`.
fn what_scripts_use() -> BTreeSet<String> {
    let mut out = BTreeSet::new();
    for g in crate::api::groups() {
        out.extend(g.items.iter().map(|i| format!("{}: {}{}", g.name, i.signature(), if i.read_only { ", read-only" } else { "" })));
    }
    let mut empty = crate::app::State::new(std::env::temp_dir().join("cryo_nothing"), false, Default::default());
    for kind in ["key", "axis", "channel", "effect", "burst", "mark", "screen", "slot", "shape", "body", "collider", "side"] {
        out.extend(empty.names_of(kind).into_iter().map(|(n, _)| format!("{kind} {n:?}")));
    }
    let mut names = |kind: &str, list: Vec<&str>| out.extend(list.into_iter().map(|n| format!("{kind} {n:?}")));
    names("sprite", crate::fx::SPRITES.to_vec());
    names("menu action", crate::menus::actions().into_iter().map(|a| a.0).collect());
    names("part of the HUD", crate::hud::kinds().into_iter().map(|k| k.0).collect());
    out
}

/// Whether what is there now does for a script what `then` did. (Both as in the list.)
fn still_does(then: &str, now: &str) -> bool {
    let read = |l: &str| {
        let (group, item) = l.split_once(": ")?;
        let text: &'static str = format!("[{group}]\n{item}").leak();
        Some((group.to_string(), crate::api::parse(text).pop()?.items.pop()?))
    };
    let (Some((of, a)), Some((of_now, b))) = (read(then), read(now)) else { return then == now };
    let same = |a: &str, b: &str| crate::api::plain(a) == crate::api::plain(b);
    let takes = |then: &str, now: &str| {
        let (then, now) = (crate::api::plain(then), crate::api::plain(now));
        now == "any" || then.split('|').all(|t| now.split('|').any(|n| n == t))
    };
    if of != of_now || a.name != b.name || a.is_call() != b.is_call() || !same(a.ty, b.ty) || (b.read_only && !a.read_only) || (a.more && !b.more) {
        return false;
    }
    let (then, now): (Vec<_>, Vec<_>) = (a.params.iter().flatten().collect(), b.params.iter().flatten().collect());
    // (an event may tell more than it did, and a function may take more, if it can do without)
    now.len() >= then.len()
        && then.iter().zip(&now).all(|(t, n)| takes(t.ty, n.ty) && (n.optional || !t.optional))
        && (of == "events" || now[then.len()..].iter().all(|n| n.optional))
}

/// The scripts of 1.0 find everything they used, and it takes and gives the same.
#[test]
fn frozen_what_scripts_use() {
    let now = what_scripts_use();
    let list = frozen("scripts.txt", &now);
    let gone: Vec<&String> = list.iter().filter(|then| !now.iter().any(|n| still_does(then, n))).collect();
    assert!(gone.is_empty(), "scripts of older versions use this, and it is not what it was: {gone:#?}");
    let new: Vec<&String> = now.difference(&list).collect();
    assert!(new.is_empty(), "scripts can use this now: check its name, and run with CRYO_FREEZE=1 to keep it for ever: {new:#?}");
}

#[test]
fn what_may_change_in_what_scripts_use() {
    let f = "scene: path(from: vec3, to: vec3, radius?: num): list";
    assert!(still_does(f, f));
    assert!(still_does(f, "scene: path(from: vec3|entity, to: any, radius?: num, way?: text): list"));
    for other in [
        "scene: path(from: vec3, to: vec3): list",
        "scene: path(from: vec3, to: vec3, radius: num): list",
        "scene: path(from: vec3, to: vec3, radius?: num, way: text): list",
        "scene: path(from: vec3, to: entity, radius?: num): list",
        "scene: path(from: vec3, to: vec3, radius?: num): map",
        "scene: way(from: vec3, to: vec3, radius?: num): list",
        "nav: path(from: vec3, to: vec3, radius?: num): list",
    ] {
        assert!(!still_does(f, other), "{other}");
    }
    assert!(still_does("entity: tag: text, read-only", "entity: tag: text") && !still_does("entity: tag: text", "entity: tag: text, read-only"));
    assert!(still_does("events: collide(other: entity)", "events: collide(it: entity, normal: vec3)"));
    assert!(still_does("effect \"smoke\"", "effect \"smoke\"") && !still_does("effect \"smoke\"", "effect \"fire\""));
}
