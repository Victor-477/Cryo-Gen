//! Prefabs that stay linked: every copy placed in a scene remembers which prefab (and which
//! part of it) it came from, so changing the prefab changes every copy, while the values
//! changed on one copy (its *overrides*) are kept.
//!
//! - **Instance**: the copy in a scene. Each of its entities has a [`PrefabLink`]; the top one
//!   is marked `root`. Its own position and rotation are always its own.
//! - **Override**: a field (component) of an entity that differs from the prefab. Computed by
//!   comparing with the prefab, remembered in the link when the scene or prefab is saved.
//! - **Nested prefab**: a prefab file that contains an instance of another prefab; changing the
//!   inner prefab changes the outer one too.
//! - **Variant**: a prefab whose top entity is itself an instance of another prefab (its base),
//!   with some overrides: "an Archer is a Goblin with a bow".
//!
//! Inside one scene or file, links always point at the outermost prefab: the entities of an
//! instance of a nested prefab link to the outer prefab, which knows about the inner one.

use crate::scene::Entity;
use serde::{Deserialize, Serialize};
use std::collections::{HashMap, HashSet};
use std::path::Path;

#[derive(Serialize, Deserialize, Clone, Debug, PartialEq, Default)]
pub struct PrefabLink {
    /// The prefab file, relative to the project.
    pub file: String,
    /// The id of the matching entity inside the prefab file.
    pub key: u64,
    /// The top entity of the instance.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub root: bool,
    /// Fields of this entity kept when the prefab changes (`mesh`, `light`, `name`...).
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub overrides: Vec<String>,
    /// On the root: parts of the prefab deleted from this instance (by key).
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub removed: Vec<u64>,
}

/// Never compared nor copied from the prefab.
const OWN: &[&str] = &["id", "parent", "prefab"];
/// Also the instance's own on its top entity: where it was placed.
const ROOT_OWN: &[&str] = &["position", "rotation"];

/// Names shown in the editor for each field.
pub fn field_label(key: &str) -> String {
    match key {
        "name" => "Name".into(),
        "tag" => "Tag".into(),
        "position" => "Position".into(),
        "rotation" => "Rotation".into(),
        "scale" => "Scale".into(),
        "visible" => "Visible".into(),
        "mesh" => "Mesh".into(),
        "light" => "Light".into(),
        "camera" => "Camera".into(),
        "physics" => "Physics".into(),
        "script" => "Script".into(),
        "emitter" => "Particles".into(),
        "decal" => "Decal".into(),
        "sound" => "Sound".into(),
        "echo" => "Echo zone".into(),
        "area" => "Area".into(),
        "agent" => "Nav Agent".into(),
        "nav_link" => "Jump link".into(),
        other => other.to_string(),
    }
}

#[derive(Serialize, Deserialize)]
pub struct File {
    /// The format of the file (see `format.rs`).
    cryo_prefab: u32,
    entities: Vec<Entity>,
}

/// The JSON of a prefab file.
pub fn to_json(entities: Vec<Entity>) -> String {
    serde_json::to_string_pretty(&File { cryo_prefab: crate::format::current(crate::format::PREFAB), entities }).unwrap_or_default()
}

/// The entities of a prefab as stored (links to nested prefabs still in place).
pub fn parse(json: &str) -> Result<Vec<Entity>, String> {
    let f: File = crate::format::read(json, "cryo_prefab", crate::format::PREFAB).map_err(|e| tr!("invalid prefab: {e}", "prefab inválido: {e}"))?;
    if f.entities.is_empty() {
        return Err(tr!("the prefab is empty", "o prefab está vazio"));
    }
    Ok(f.entities)
}

pub fn read_raw(project: &Path, rel: &str) -> Result<Vec<Entity>, String> {
    let json = std::fs::read_to_string(project.join(rel)).map_err(|e| tr!("could not read prefab `{rel}` ({e})", "não foi possível ler o prefab `{rel}` ({e})"))?;
    parse(&json)
}

/// A prefab with every nested prefab and base brought up to date: what an instance should
/// look like. Links are removed; the top entity comes first.
pub fn load(project: &Path, rel: &str) -> Result<Vec<Entity>, String> {
    let mut stack = vec![];
    load_inner(project, rel, &mut stack)
}

fn load_inner(project: &Path, rel: &str, stack: &mut Vec<String>) -> Result<Vec<Entity>, String> {
    if stack.iter().any(|s| s == rel) {
        return Err(tr!("prefab `{rel}` contains itself", "o prefab `{rel}` contém a si mesmo"));
    }
    if stack.len() > 8 {
        return Err(tr!("prefabs nested more than 8 levels deep", "prefabs dentro de prefabs em mais de 8 níveis"));
    }
    let mut ents = load_linked(project, rel, stack)?;
    for e in &mut ents {
        e.prefab = None;
    }
    Ok(ents)
}

/// A prefab with what is nested in it up to date, every part still linked to where it is from.
fn load_linked(project: &Path, rel: &str, stack: &mut Vec<String>) -> Result<Vec<Entity>, String> {
    stack.push(rel.to_string());
    let mut ents = read_raw(project, rel)?;
    resolve(project, &mut ents, stack)?;
    stack.pop();
    Ok(ents)
}

/// A prefab file to be edited by itself: its parts, the top one first.
pub fn load_to_edit(project: &Path, rel: &str) -> Result<Vec<Entity>, String> {
    let mut ents = load_linked(project, rel, &mut vec![])?;
    let top = ents.iter().position(|e| e.parent.is_none()).ok_or_else(|| tr!("the prefab has no top object", "o prefab não tem objeto principal"))?;
    ents.swap(0, top);
    Ok(ents)
}

/// Whether a prefab is `other`, or has it inside (at any depth).
pub fn has_inside(project: &Path, rel: &str, other: &str) -> bool {
    let (mut todo, mut seen) = (vec![rel.to_string()], HashSet::new());
    while let Some(file) = todo.pop() {
        if file == other {
            return true;
        }
        if seen.insert(file.clone()) {
            let parts = read_raw(project, &file).unwrap_or_default();
            todo.extend(instance_roots(&parts).into_iter().map(|r| r.1));
        }
    }
    false
}

/// Updates the instances inside a list of entities (a prefab file being read).
fn resolve(project: &Path, ents: &mut Vec<Entity>, stack: &mut Vec<String>) -> Result<(), String> {
    let roots: Vec<(u64, String)> = instance_roots(ents);
    let mut used: HashSet<u64> = ents.iter().map(|e| e.id).collect();
    for (root, file) in roots {
        // a missing inner prefab leaves the copy as it was saved
        if std::fs::File::open(project.join(&file)).is_err() {
            continue;
        }
        match load_inner(project, &file, stack) {
            // a part the inner prefab gained since this file was saved gets an id made from
            // where it is, the same each time the file is read: copies in levels know it by it
            Ok(source) => sync(ents, root, &source, &mut |key| {
                let mut id = part_id(root, key);
                while !used.insert(id) {
                    id += 1;
                }
                id
            }),
            Err(e) => return Err(e),
        }
    }
    Ok(())
}

/// An id far above the counted ones, from an instance's root and the part's key.
fn part_id(root: u64, key: u64) -> u64 {
    let mut h = root.wrapping_mul(0x9E37_79B9_7F4A_7C15) ^ key.wrapping_mul(0xC2B2_AE3D_27D4_EB4F);
    h ^= h >> 31;
    h = h.wrapping_mul(0x9E37_79B9_7F4A_7C15);
    (1 << 48) | (h >> 17)
}

/// Top entities of every instance: (id, prefab file).
pub fn instance_roots(ents: &[Entity]) -> Vec<(u64, String)> {
    ents.iter()
        .filter_map(|e| e.prefab.as_ref().filter(|l| l.root).map(|l| (e.id, l.file.clone())))
        .collect()
}

/// The entities of the instance whose top is `root`: the top first, then everything under it
/// that came from the same prefab (things added under an instance are not part of it).
pub fn group(ents: &[Entity], root: u64) -> Vec<usize> {
    let Some(ri) = ents.iter().position(|e| e.id == root) else { return vec![] };
    let Some(file) = ents[ri].prefab.as_ref().map(|l| l.file.clone()) else { return vec![] };
    let mut children: HashMap<u64, Vec<usize>> = HashMap::new();
    for (i, e) in ents.iter().enumerate() {
        if let Some(p) = e.parent {
            children.entry(p).or_default().push(i);
        }
    }
    let mut out = vec![ri];
    let mut k = 0;
    while k < out.len() {
        let id = ents[out[k]].id;
        for &c in children.get(&id).map(|v| v.as_slice()).unwrap_or(&[]) {
            if ents[c].prefab.as_ref().map(|l| l.file == file && !l.root).unwrap_or(false) {
                out.push(c);
            }
        }
        k += 1;
        if out.len() > 100_000 {
            break;
        }
    }
    out
}

/// The top entity of the instance an entity belongs to.
pub fn root_of(ents: &[Entity], id: u64) -> Option<u64> {
    let by_id: HashMap<u64, &Entity> = ents.iter().map(|e| (e.id, e)).collect();
    let mut cur = by_id.get(&id)?;
    let file = cur.prefab.as_ref()?.file.clone();
    for _ in 0..1000 {
        let link = cur.prefab.as_ref()?;
        if link.file != file {
            return None;
        }
        if link.root {
            return Some(cur.id);
        }
        cur = by_id.get(&cur.parent?)?;
    }
    None
}

fn fields(e: &Entity) -> serde_json::Map<String, serde_json::Value> {
    match serde_json::to_value(e) {
        Ok(serde_json::Value::Object(m)) => m,
        _ => Default::default(),
    }
}

/// The names of the fields that differ between two versions of an entity.
pub fn changed_fields(a: &Entity, b: &Entity) -> Vec<String> {
    let (a, b) = (fields(a), fields(b));
    let mut keys: Vec<String> = a.keys().chain(b.keys()).filter(|k| !values_match(a.get(*k), b.get(*k))).cloned().collect();
    keys.sort();
    keys.dedup();
    keys
}

fn own(key: &str, is_root: bool) -> bool {
    OWN.contains(&key) || (is_root && ROOT_OWN.contains(&key))
}

/// The fields of an instance's entity that differ from the prefab's: a whole field
/// (`name`, `mesh`) or, inside a component both have, one value of it (`light.color`).
pub fn diff(inst: &Entity, src: &Entity, is_root: bool) -> Vec<String> {
    let (a, b) = (fields(inst), fields(src));
    let mut keys: Vec<&String> = a.keys().chain(b.keys()).collect();
    keys.sort();
    keys.dedup();
    let mut out = vec![];
    for k in keys {
        if own(k, is_root) {
            continue;
        }
        match (a.get(k), b.get(k)) {
            (Some(serde_json::Value::Object(x)), Some(serde_json::Value::Object(y))) => {
                let mut sub: Vec<&String> = x.keys().chain(y.keys()).collect();
                sub.sort();
                sub.dedup();
                for s in sub {
                    if !values_match(x.get(s), y.get(s)) {
                        out.push(format!("{k}.{s}"));
                    }
                }
            }
            (x, y) => {
                if !values_match(x, y) {
                    out.push(k.clone());
                }
            }
        }
    }
    out
}

/// Puts the instance's own value of `path` (a field, or `field.value`) into `out`.
fn keep(out: &mut serde_json::Map<String, serde_json::Value>, mine: &serde_json::Map<String, serde_json::Value>, path: &str) {
    match path.split_once('.') {
        Some((k, sub)) => {
            let mine_v = mine.get(k).and_then(|v| v.as_object()).and_then(|o| o.get(sub)).cloned();
            match out.get_mut(k).and_then(|v| v.as_object_mut()) {
                Some(o) => {
                    match mine_v {
                        Some(v) => o.insert(sub.to_string(), v),
                        None => o.remove(sub),
                    };
                }
                // the prefab no longer has the component: the instance keeps its whole one
                None => {
                    if let Some(v) = mine.get(k) {
                        out.insert(k.to_string(), v.clone());
                    }
                }
            }
        }
        None => {
            match mine.get(path) {
                Some(v) => out.insert(path.to_string(), v.clone()),
                None => out.remove(path),
            };
        }
    }
}

/// Equal, allowing for rounding in decimals and for a missing field being the same as null.
fn values_match(a: Option<&serde_json::Value>, b: Option<&serde_json::Value>) -> bool {
    use serde_json::Value as V;
    match (a, b) {
        (None | Some(V::Null), None | Some(V::Null)) => true,
        (Some(V::Number(x)), Some(V::Number(y))) => {
            let (x, y) = (x.as_f64().unwrap_or(0.0), y.as_f64().unwrap_or(0.0));
            (x - y).abs() <= 1e-5 * (1.0 + x.abs().max(y.abs()))
        }
        (Some(V::Array(x)), Some(V::Array(y))) => x.len() == y.len() && x.iter().zip(y).all(|(p, q)| values_match(Some(p), Some(q))),
        (Some(V::Object(x)), Some(V::Object(y))) => {
            x.keys().chain(y.keys()).all(|k| values_match(x.get(k), y.get(k)))
        }
        (Some(x), Some(y)) => x == y,
        _ => false,
    }
}

/// Writes down, in the links, what an instance changed compared to `source` (its prefab as it
/// was when the instance was last brought up to date) and which parts were deleted.
pub fn refresh_overrides(ents: &mut [Entity], root: u64, source: &[Entity]) {
    let members = group(ents, root);
    let src: HashMap<u64, &Entity> = source.iter().map(|e| (e.id, e)).collect();
    let top = source.first().map(|e| e.id);
    let mut present = HashSet::new();
    let keys: HashMap<u64, u64> = members.iter().filter_map(|&i| Some((ents[i].id, ents[i].prefab.as_ref()?.key))).collect();
    for &i in &members {
        let Some(link) = ents[i].prefab.clone() else { continue };
        present.insert(link.key);
        let Some(s) = src.get(&link.key) else { continue };
        // (joints compared by the parts they hold; one to something outside is a change)
        let mut mine = ents[i].clone();
        mine.remap_refs(|id| Some(keys.get(&id).copied().unwrap_or(u64::MAX)));
        let d = diff(&mine, s, Some(link.key) == top && link.root);
        if let Some(l) = ents[i].prefab.as_mut() {
            l.overrides = d;
        }
    }
    let removed: Vec<u64> = source.iter().map(|e| e.id).filter(|k| !present.contains(k)).collect();
    if let Some(&ri) = members.first() {
        if let Some(l) = ents[ri].prefab.as_mut() {
            l.removed = removed;
        }
    }
}

/// Brings an instance up to date with its prefab: every field not overridden takes the
/// prefab's value, parts added to the prefab appear, parts taken out of it go away.
/// `new_id` gives the id of an added part, from its key.
pub fn sync(ents: &mut Vec<Entity>, root: u64, source: &[Entity], new_id: &mut dyn FnMut(u64) -> u64) {
    let Some(top) = source.first() else { return };
    let members = group(ents, root);
    let Some(&ri) = members.first() else { return };
    let Some(root_link) = ents[ri].prefab.clone() else { return };
    let file = root_link.file.clone();
    // the instance's entity for each part of the prefab
    let mut by_key: HashMap<u64, usize> = HashMap::new();
    for &i in &members {
        if let Some(l) = &ents[i].prefab {
            by_key.entry(l.key).or_insert(i);
        }
    }
    // the root always matches the prefab's top
    by_key.insert(top.id, ri);
    let source_keys: HashSet<u64> = source.iter().map(|e| e.id).collect();
    let mut key_to_id: HashMap<u64, u64> = by_key.iter().map(|(k, i)| (*k, ents[*i].id)).collect();
    // parents first, whatever the order in the file; the ids of added parts are known before
    // anything refers to them
    let order = parents_first(source);
    for s in &order {
        let has_parent = s.parent.is_some_and(|p| key_to_id.contains_key(&p));
        if has_parent && !key_to_id.contains_key(&s.id) && !root_link.removed.contains(&s.id) {
            key_to_id.insert(s.id, new_id(s.id));
        }
    }
    let mut added = vec![];
    for s in order {
        let is_top = s.id == top.id;
        let parent = if is_top {
            None
        } else {
            match s.parent.and_then(|p| key_to_id.get(&p).copied()) {
                Some(p) => Some(p),
                // its parent was deleted from this instance: so is it
                None => continue,
            }
        };
        match by_key.get(&s.id).copied() {
            Some(i) => {
                let link = ents[i].prefab.clone().unwrap_or_default();
                let mut theirs = s.clone();
                theirs.remap_refs(|k| key_to_id.get(&k).copied());
                let mut out = fields(&theirs);
                let mine = fields(&ents[i]);
                for k in OWN.iter().chain(if is_top { ROOT_OWN } else { &[] }) {
                    keep(&mut out, &mine, k);
                }
                for o in &link.overrides {
                    keep(&mut out, &mine, o);
                }
                if let Ok(mut e) = serde_json::from_value::<Entity>(serde_json::Value::Object(out)) {
                    e.id = ents[i].id;
                    e.parent = if is_top { ents[i].parent } else { parent };
                    e.prefab = Some(PrefabLink { file: file.clone(), key: s.id, root: is_top, ..link });
                    // runtime-only state is kept as it was
                    if let (Some(m), Some(old)) = (e.mesh.as_mut(), ents[i].mesh.as_ref()) {
                        m.mix = old.mix.clone();
                    }
                    ents[i] = e;
                }
            }
            None if root_link.removed.contains(&s.id) => {}
            None => {
                let mut e = s.clone();
                e.id = key_to_id[&s.id];
                e.remap_refs(|k| key_to_id.get(&k).copied());
                e.parent = parent;
                e.prefab = Some(PrefabLink { file: file.clone(), key: s.id, root: false, ..Default::default() });
                added.push(e);
            }
        }
    }
    // parts no longer in the prefab: gone, and what was put under them moves up
    let gone: HashMap<u64, Option<u64>> = members
        .iter()
        .filter(|&&i| i != ri)
        .filter(|&&i| ents[i].prefab.as_ref().map(|l| !source_keys.contains(&l.key)).unwrap_or(false))
        .map(|&i| (ents[i].id, ents[i].parent))
        .collect();
    for e in ents.iter_mut() {
        while let Some(up) = e.parent.and_then(|p| gone.get(&p)) {
            e.parent = *up;
        }
    }
    ents.retain(|e| !gone.contains_key(&e.id));
    // new parts go right after the instance, so the Hierarchy keeps them together
    let at = ents.iter().position(|e| e.id == root).map(|i| i + 1).unwrap_or(ents.len());
    let tail = ents.split_off(at.min(ents.len()));
    ents.extend(added);
    ents.extend(tail);
}

/// The top entity and everything under it, each after its parent.
fn parents_first(source: &[Entity]) -> Vec<&Entity> {
    let mut children: HashMap<u64, Vec<&Entity>> = HashMap::new();
    for e in source.iter().skip(1) {
        children.entry(e.parent.unwrap_or(0)).or_default().push(e);
    }
    let mut out: Vec<&Entity> = source.first().into_iter().collect();
    let mut i = 0;
    while i < out.len() {
        out.extend(children.remove(&out[i].id).unwrap_or_default());
        i += 1;
    }
    out
}

/// The entities to write as a prefab file from an entity and everything under it: ids are
/// kept as they are; entities of instances keep their links (nested prefabs, or the base of
/// a variant when the top is itself an instance), with overrides computed against `load`.
pub fn hierarchy(ents: &[Entity], top: u64) -> Vec<Entity> {
    let mut list: Vec<Entity> = ents.iter().filter(|e| e.id == top).cloned().collect();
    let mut i = 0;
    while i < list.len() {
        let parent = list[i].id;
        list.extend(ents.iter().filter(|e| e.parent == Some(parent)).cloned());
        i += 1;
    }
    if let Some(first) = list.first_mut() {
        first.parent = None;
    }
    // a joint to something left outside has nothing to hold in the prefab
    let ids: HashSet<u64> = list.iter().map(|e| e.id).collect();
    for e in &mut list {
        e.remap_refs(|id| ids.contains(&id).then_some(id));
    }
    list
}

/// Turns an entity and what is under it into an instance of the prefab `file` just written from
/// it (the entities' ids are the prefab's keys).
pub fn link_as_instance(ents: &mut [Entity], top: u64, file: &str) {
    let ids: HashSet<u64> = hierarchy(ents, top).iter().map(|e| e.id).collect();
    for e in ents.iter_mut().filter(|e| ids.contains(&e.id)) {
        e.prefab = Some(PrefabLink { file: file.to_string(), key: e.id, root: e.id == top, ..Default::default() });
    }
}

/// The content of `file` rewritten from one of its instances ("Apply to prefab"): the parts
/// keep their keys, parts added under the instance become new parts, and inner instances
/// (nested prefabs, or the base of a variant) stay linked with their overrides.
pub fn apply_json(project: &Path, ents: &[Entity], root: u64) -> Result<(String, String), String> {
    let file = ents.iter().find(|e| e.id == root).and_then(|e| e.prefab.as_ref()).map(|l| l.file.clone()).ok_or_else(|| tr!("not an instance of a prefab", "não é uma cópia de um prefab"))?;
    // (with the parts inner prefabs gained since, which the instance has too)
    let old = load_linked(project, &file, &mut vec![])?;
    let old_by_id: HashMap<u64, &Entity> = old.iter().map(|e| (e.id, e)).collect();
    let mut list = hierarchy(ents, root);
    // ids in the file: a part's key, or a new number for what was added
    let mut next = old.iter().map(|e| e.id).chain(list.iter().filter_map(|e| e.prefab.as_ref().map(|l| l.key))).max().unwrap_or(0) + 1;
    let mut id_map: HashMap<u64, u64> = HashMap::new();
    for e in &list {
        let key = match &e.prefab {
            Some(l) if l.file == file => l.key,
            _ => {
                let k = next;
                next += 1;
                k
            }
        };
        id_map.insert(e.id, key);
    }
    for e in &mut list {
        let own_part = e.prefab.as_ref().map(|l| l.file == file).unwrap_or(false);
        e.id = id_map[&e.id];
        e.parent = e.parent.and_then(|p| id_map.get(&p).copied());
        e.remap_refs(|id| id_map.get(&id).copied());
        // a part of this prefab becomes plain again, or gets back its link to an inner prefab;
        // an instance added under this one keeps its links (to its own file)
        if own_part {
            e.prefab = old_by_id.get(&e.id).and_then(|o| o.prefab.clone());
        }
    }
    // inner instances: overrides against what they come from
    for (r, inner) in instance_roots(&list) {
        if let Ok(source) = load(project, &inner) {
            refresh_overrides(&mut list, r, &source);
        }
    }
    if let Some(first) = list.first_mut() {
        first.parent = None;
    }
    Ok((file, to_json(list)))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::scene::{LightKind, Scene};
    use glam::Vec3;

    fn project() -> std::path::PathBuf {
        let dir = std::env::temp_dir().join(format!("cryo_prefab2_{}_{}", std::process::id(), crate::assets::next_id()));
        std::fs::create_dir_all(dir.join("prefabs")).unwrap();
        dir
    }

    /// Lamp: a post with a light under it.
    fn lamp(scene: &mut Scene) -> u64 {
        let post = scene.add_empty("Lamp");
        let bulb = scene.add_light(LightKind::Point);
        let b = scene.get_mut(bulb).unwrap();
        b.name = "Bulb".into();
        b.parent = Some(post);
        b.position = Vec3::new(0.0, 2.0, 0.0);
        post
    }

    fn write(dir: &Path, rel: &str, json: &str) {
        std::fs::write(dir.join(rel), json).unwrap();
    }

    fn bulb_intensity(scene: &Scene, root: u64) -> f32 {
        let b = scene.entities.iter().find(|e| e.parent == Some(root) && e.name == "Bulb").expect("bulb");
        b.light.as_ref().unwrap().intensity
    }

    #[test]
    fn instances_follow_their_prefab_and_keep_their_overrides() {
        let dir = project();
        let mut src = Scene::empty();
        let top = lamp(&mut src);
        write(&dir, "prefabs/Lamp.cryoprefab", &to_json(hierarchy(&src.entities, top)));

        // two copies in a level; the second one gets a brighter bulb
        let mut level = Scene::empty();
        let a = level.place_prefab(&dir, "prefabs/Lamp.cryoprefab", Some(Vec3::new(5.0, 0.0, 0.0))).unwrap()[0];
        let b = level.place_prefab(&dir, "prefabs/Lamp.cryoprefab", Some(Vec3::new(-5.0, 0.0, 0.0))).unwrap()[0];
        let bulb_b = level.entities.iter().find(|e| e.parent == Some(b)).unwrap().id;
        level.get_mut(bulb_b).unwrap().light.as_mut().unwrap().intensity = 9.0;
        let old = load(&dir, "prefabs/Lamp.cryoprefab").unwrap();
        for (r, _) in instance_roots(&level.entities) {
            refresh_overrides(&mut level.entities, r, &old);
        }
        assert_eq!(level.get(bulb_b).unwrap().prefab.as_ref().unwrap().overrides, vec!["light.intensity".to_string()]);
        assert!(level.get(b).unwrap().prefab.as_ref().unwrap().overrides.is_empty(), "the place of a copy is never an override");

        // the prefab changes: a red bulb, a new part, and the post is renamed
        let mut p = parse(&std::fs::read_to_string(dir.join("prefabs/Lamp.cryoprefab")).unwrap()).unwrap();
        p[1].light.as_mut().unwrap().color = [1.0, 0.0, 0.0];
        p[1].light.as_mut().unwrap().intensity = 3.0;
        let mut shade = p[1].clone();
        shade.id = 99;
        shade.name = "Shade".into();
        shade.light = None;
        shade.parent = Some(p[0].id);
        p.push(shade);
        write(&dir, "prefabs/Lamp.cryoprefab", &to_json(p));
        level.sync_prefabs(&dir);

        assert_eq!(bulb_intensity(&level, a), 3.0, "the plain copy follows the prefab");
        assert_eq!(bulb_intensity(&level, b), 9.0, "the override stays");
        assert_eq!(level.get(a).unwrap().position.x, 5.0, "copies stay where they were put");
        let a_bulb = level.entities.iter().find(|e| e.parent == Some(a) && e.name == "Bulb").unwrap();
        assert_eq!(a_bulb.light.as_ref().unwrap().color, [1.0, 0.0, 0.0]);
        for r in [a, b] {
            assert!(level.entities.iter().any(|e| e.parent == Some(r) && e.name == "Shade"), "the new part appears in every copy");
        }

        // a part deleted from one copy stays deleted
        let shade_a = level.entities.iter().find(|e| e.parent == Some(a) && e.name == "Shade").unwrap().id;
        let src_now = load(&dir, "prefabs/Lamp.cryoprefab").unwrap();
        level.remove(shade_a);
        refresh_overrides(&mut level.entities, a, &src_now);
        level.sync_prefabs(&dir);
        assert!(!level.entities.iter().any(|e| e.parent == Some(a) && e.name == "Shade"));
        assert!(level.entities.iter().any(|e| e.parent == Some(b) && e.name == "Shade"));

        // the json of a scene keeps the links
        let back = Scene::from_json(&level.to_json()).unwrap();
        assert!(back.get(b).unwrap().prefab.as_ref().unwrap().root);
        std::fs::remove_dir_all(&dir).ok();
    }

    #[test]
    fn apply_variants_and_nested_prefabs() {
        let dir = project();
        let mut src = Scene::empty();
        let top = lamp(&mut src);
        write(&dir, "prefabs/Lamp.cryoprefab", &to_json(hierarchy(&src.entities, top)));

        // a variant: a lamp whose bulb is blue
        let mut work = Scene::empty();
        let inst = work.place_prefab(&dir, "prefabs/Lamp.cryoprefab", None).unwrap()[0];
        let bulb = work.entities.iter().find(|e| e.parent == Some(inst)).unwrap().id;
        work.get_mut(bulb).unwrap().light.as_mut().unwrap().color = [0.0, 0.0, 1.0];
        let base_now = load(&dir, "prefabs/Lamp.cryoprefab").unwrap();
        refresh_overrides(&mut work.entities, inst, &base_now);
        write(&dir, "prefabs/BlueLamp.cryoprefab", &to_json(hierarchy(&work.entities, inst)));

        // a nested prefab: a street with two lamps (one blue)
        let mut street = Scene::empty();
        let road = street.add_empty("Street");
        let l1 = street.place_prefab(&dir, "prefabs/Lamp.cryoprefab", Some(Vec3::new(3.0, 0.0, 0.0))).unwrap()[0];
        let l2 = street.place_prefab(&dir, "prefabs/BlueLamp.cryoprefab", Some(Vec3::new(-3.0, 0.0, 0.0))).unwrap()[0];
        street.get_mut(l1).unwrap().parent = Some(road);
        street.get_mut(l2).unwrap().parent = Some(road);
        write(&dir, "prefabs/Street.cryoprefab", &to_json(hierarchy(&street.entities, road)));

        // the base lamp gets brighter, by "Apply" from a copy in a level
        let mut level = Scene::empty();
        let s = level.place_prefab(&dir, "prefabs/Street.cryoprefab", None).unwrap()[0];
        let l = level.place_prefab(&dir, "prefabs/Lamp.cryoprefab", None).unwrap()[0];
        let lb = level.entities.iter().find(|e| e.parent == Some(l)).unwrap().id;
        level.get_mut(lb).unwrap().light.as_mut().unwrap().intensity = 7.0;
        let (file, json) = apply_json(&dir, &level.entities, l).unwrap();
        assert_eq!(file, "prefabs/Lamp.cryoprefab");
        write(&dir, &file, &json);
        level.sync_prefabs(&dir);

        // the variant follows the base but stays blue
        let blue = load(&dir, "prefabs/BlueLamp.cryoprefab").unwrap();
        let blue_bulb = blue.iter().find(|e| e.name == "Bulb").unwrap();
        assert_eq!(blue_bulb.light.as_ref().unwrap().intensity, 7.0, "the variant took the base's change");
        assert_eq!(blue_bulb.light.as_ref().unwrap().color, [0.0, 0.0, 1.0], "and kept its own colour");
        // the street (nested) shows both lamps brighter, one of them still blue
        let lamps: Vec<&Entity> = level.entities.iter().filter(|e| e.name == "Bulb" && level.is_descendant(e.id, s)).collect();
        assert_eq!(lamps.len(), 2);
        assert!(lamps.iter().all(|b| b.light.as_ref().unwrap().intensity == 7.0), "nested lamps follow the lamp prefab");
        assert!(lamps.iter().any(|b| b.light.as_ref().unwrap().color == [0.0, 0.0, 1.0]));
        // without the file of an inner one, its parts stay as they were saved (in any language)
        let (lamp_file, away) = (dir.join("prefabs/Lamp.cryoprefab"), dir.join("prefabs/away"));
        std::fs::rename(&lamp_file, &away).unwrap();
        for lang in crate::i18n::Lang::ALL {
            crate::i18n::set_lang(lang);
            let street = load(&dir, "prefabs/Street.cryoprefab").unwrap();
            assert_eq!(street.iter().filter(|e| e.name == "Bulb").count(), 2);
            assert!(load(&dir, "prefabs/Lamp.cryoprefab").is_err());
        }
        crate::i18n::set_lang(crate::i18n::Lang::En);
        std::fs::rename(&away, &lamp_file).unwrap();
        // a prefab cannot contain itself
        let mut loop_scene = Scene::empty();
        let x = loop_scene.place_prefab(&dir, "prefabs/Street.cryoprefab", None).unwrap()[0];
        let (_, json) = apply_json(&dir, &loop_scene.entities, x).unwrap();
        let mut ents = parse(&json).unwrap();
        ents[0].prefab = Some(PrefabLink { file: "prefabs/Street.cryoprefab".into(), key: ents[0].id, root: true, ..Default::default() });
        write(&dir, "prefabs/Street.cryoprefab", &to_json(ents));
        assert!(load(&dir, "prefabs/Street.cryoprefab").unwrap_err().contains("itself"));
        std::fs::remove_dir_all(&dir).ok();
    }

    /// A trap door: a frame with a hinged door under it, and a handle on the door.
    fn trapdoor(s: &mut Scene) -> (u64, u64) {
        use crate::scene::{BodyKind, ColliderShape, Joint, JointKind, Physics};
        let frame = s.add_empty("Frame");
        let door = s.add_empty("Door");
        s.get_mut(frame).unwrap().physics = Some(Physics::new(BodyKind::Static, ColliderShape::Box));
        let mut p = Physics::new(BodyKind::Dynamic, ColliderShape::Box);
        let mut j = Joint::new(JointKind::Hinge);
        j.other = frame;
        p.joint = Some(j);
        let d = s.get_mut(door).unwrap();
        d.parent = Some(frame);
        d.physics = Some(p);
        (frame, door)
    }

    fn joined_to(s: &Scene, id: u64) -> u64 {
        s.get(id).unwrap().physics.as_ref().unwrap().joint.as_ref().unwrap().other
    }

    #[test]
    fn joints_of_copies_hold_on_to_the_copy_not_the_original() {
        let dir = project();
        let mut s = Scene::empty();
        for _ in 0..5 {
            s.add_empty("Filler"); // ids in the level are not those in the prefab
        }
        let (frame, door) = trapdoor(&mut s);
        // duplicated
        let copy = s.duplicate(frame).unwrap();
        let copy_door = s.children(Some(copy))[0];
        assert_eq!(joined_to(&s, copy_door), copy);
        assert_eq!(joined_to(&s, door), frame);
        // a copy of the door alone is still on the same frame
        let second = s.duplicate(door).unwrap();
        assert_eq!(joined_to(&s, second), frame);
        s.remove(second);
        // saved as a prefab and placed
        let file = "prefabs/Trap.cryoprefab";
        write(&dir, file, &to_json(hierarchy(&s.entities, frame)));
        let placed = s.place_prefab(&dir, file, None).unwrap();
        assert_eq!(joined_to(&s, placed[1]), placed[0]);
        // not an override, and still so after the prefab changes
        let src = load(&dir, file).unwrap();
        refresh_overrides(&mut s.entities, placed[0], &src);
        assert_eq!(s.get(placed[1]).unwrap().prefab.as_ref().unwrap().overrides, Vec::<String>::new());
        s.sync_prefabs(&dir);
        assert_eq!(joined_to(&s, placed[1]), placed[0]);
        // applying one copy to the prefab writes the prefab's own ids
        s.get_mut(placed[1]).unwrap().name = "Hatch".into();
        let (_, json) = apply_json(&dir, &s.entities, placed[0]).unwrap();
        let ents = parse(&json).unwrap();
        assert_eq!(ents[1].name, "Hatch");
        assert_eq!(ents[1].physics.as_ref().unwrap().joint.as_ref().unwrap().other, ents[0].id);
        // a door hinged on something outside the prefab: free inside the file
        let wall = s.add_empty("Wall");
        s.get_mut(door).unwrap().physics.as_mut().unwrap().joint.as_mut().unwrap().other = wall;
        let ents = hierarchy(&s.entities, frame);
        assert_eq!(ents[1].physics.as_ref().unwrap().joint.as_ref().unwrap().other, 0);
        std::fs::remove_dir_all(&dir).ok();
    }

    #[test]
    fn new_parts_arrive_in_any_order_and_old_ones_leave_in_a_chain() {
        let dir = project();
        let file = "prefabs/Tree.cryoprefab";
        let mut src = Scene::empty();
        let top = src.add_empty("Tree");
        write(&dir, file, &to_json(hierarchy(&src.entities, top)));
        let mut level = Scene::empty();
        let inst = level.place_prefab(&dir, file, None).unwrap()[0];
        // the prefab gains a branch with a leaf, the leaf written before the branch
        let (branch, twig, leaf) = (src.add_empty("Branch"), src.add_empty("Twig"), src.add_empty("Leaf"));
        src.get_mut(branch).unwrap().parent = Some(top);
        src.get_mut(twig).unwrap().parent = Some(branch);
        src.get_mut(leaf).unwrap().parent = Some(twig);
        let mut ents = hierarchy(&src.entities, top);
        ents[1..].reverse();
        write(&dir, file, &to_json(ents));
        level.sync_prefabs(&dir);
        let id = |s: &Scene, n: &str| s.find_by_name(n);
        for n in ["Branch", "Twig", "Leaf"] {
            assert!(id(&level, n).is_some(), "{n} is missing");
        }
        let source = load(&dir, file).unwrap();
        refresh_overrides(&mut level.entities, inst, &source);
        assert!(level.get(inst).unwrap().prefab.as_ref().unwrap().removed.is_empty(), "nothing was deleted by the user");
        // a bird put on the twig; then branch and twig are taken out of the prefab
        let bird = level.add_empty("Bird");
        level.get_mut(bird).unwrap().parent = id(&level, "Twig");
        write(&dir, file, &to_json(hierarchy(&src.entities, top).into_iter().filter(|e| e.id == top).collect()));
        level.sync_prefabs(&dir);
        assert_eq!(id(&level, "Twig"), None);
        assert_eq!(level.get(bird).unwrap().parent, Some(inst), "the bird is now on the tree itself");
        std::fs::remove_dir_all(&dir).ok();
    }

    #[test]
    fn parts_an_inner_prefab_gained_keep_their_place_when_the_outer_one_is_applied() {
        let dir = project();
        let mut src = Scene::empty();
        let top = lamp(&mut src);
        write(&dir, "prefabs/Lamp.cryoprefab", &to_json(hierarchy(&src.entities, top)));
        // a street with two lamps
        let mut work = Scene::empty();
        let street = work.add_empty("Street");
        for _ in 0..2 {
            let l = work.place_prefab(&dir, "prefabs/Lamp.cryoprefab", None).unwrap()[0];
            work.get_mut(l).unwrap().parent = Some(street);
        }
        write(&dir, "prefabs/Street.cryoprefab", &to_json(hierarchy(&work.entities, street)));
        let mut level = Scene::empty();
        let inst = level.place_prefab(&dir, "prefabs/Street.cryoprefab", None).unwrap()[0];
        // the lamp gains a cap
        let cap = src.add_empty("Cap");
        src.get_mut(cap).unwrap().parent = Some(top);
        write(&dir, "prefabs/Lamp.cryoprefab", &to_json(hierarchy(&src.entities, top)));
        level.sync_prefabs(&dir);
        let caps = |s: &Scene| s.entities.iter().filter(|e| e.name.starts_with("Cap")).count();
        assert_eq!(caps(&level), 2);
        // read again, its parts have the same ids
        let ids = || load(&dir, "prefabs/Street.cryoprefab").unwrap().iter().map(|e| e.id).collect::<Vec<_>>();
        assert_eq!(ids(), ids());
        // the street is changed in the level and applied
        level.get_mut(inst).unwrap().tag = "main".into();
        let (file, json) = apply_json(&dir, &level.entities, inst).unwrap();
        write(&dir, &file, &json);
        level.sync_prefabs(&dir);
        assert_eq!(caps(&level), 2, "no cap was doubled");
        let again = load(&dir, "prefabs/Street.cryoprefab").unwrap();
        assert_eq!(again.iter().filter(|e| e.name.starts_with("Cap")).count(), 2);
        // and they still follow the lamp
        src.get_mut(cap).unwrap().tag = "metal".into();
        write(&dir, "prefabs/Lamp.cryoprefab", &to_json(hierarchy(&src.entities, top)));
        level.sync_prefabs(&dir);
        assert!(level.entities.iter().filter(|e| e.name.starts_with("Cap")).all(|e| e.tag == "metal"));
        std::fs::remove_dir_all(&dir).ok();
    }
}
