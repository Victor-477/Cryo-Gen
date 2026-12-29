//! Several objects selected at once: which they are, and what is done to all of them together
//! (delete, duplicate, group, align, drop to the floor, the gizmo and the Inspector).
//!
//! `State::selected` is the main one: the last clicked, shown in the Inspector, with the gizmo
//! on it. The others are only remembered for as long as it stays the main one, so code that
//! selects a single object only has to set `selected`.

use crate::app::State;
use crate::scene::{Entity, Scene};
use crate::viewport::Tool;
use glam::{Mat4, Quat, Vec3};
use serde_json::Value;

/// The selected objects besides the main one.
#[derive(Default)]
pub struct Others {
    ids: Vec<u64>,
    of: Option<u64>,
}

/// Where an object was when a gizmo drag began.
pub struct DragStart {
    id: u64,
    position: Vec3,
    rotation: Vec3,
    scale: Vec3,
    world: Vec3,
    turn: Quat,
    parent_inv: Option<Mat4>,
}

/// Rounds to a multiple of `step`.
pub fn snapped(v: f32, step: f32) -> f32 {
    if step > 0.0 { (v / step).round() * step } else { v }
}

impl State {
    /// Every selected object that exists, the main one first.
    pub fn selection(&self) -> Vec<u64> {
        let Some(main) = self.selected.filter(|id| self.scene.get(*id).is_some()) else { return vec![] };
        let mut out = vec![main];
        if self.others.of == Some(main) {
            out.extend(self.others.ids.iter().copied().filter(|id| *id != main && self.scene.get(*id).is_some()));
        }
        out
    }

    pub fn is_selected(&self, id: u64) -> bool {
        self.selected == Some(id) || (self.others.of == self.selected && self.others.ids.contains(&id))
    }

    /// Selects these objects; the last is the main one.
    pub fn select_all(&mut self, mut ids: Vec<u64>) {
        let main = ids.pop();
        self.selected = main;
        self.others = Others { ids, of: main };
    }

    /// Adds an object to the selection (as the main one), or takes it out.
    pub fn select_toggle(&mut self, id: u64) {
        let mut ids = self.selection();
        ids.reverse(); // the main one last
        if ids.contains(&id) {
            ids.retain(|x| *x != id);
        } else {
            ids.push(id);
        }
        self.select_all(ids);
    }

    /// The selected objects that are not inside another selected one: what is done to those
    /// reaches the rest.
    pub fn selection_tops(&self) -> Vec<u64> {
        let all = self.selection();
        all.iter().copied().filter(|id| !all.iter().any(|a| self.scene.is_descendant(*id, *a))).collect()
    }

    pub fn delete_selected(&mut self) {
        if self.prefab_top().map(|t| self.is_selected(t)).unwrap_or(false) {
            self.info(tr!("The top object of a prefab stays; delete what is inside it.", "O objeto do topo de um prefab fica; exclua o que está dentro dele."));
            return;
        }
        for id in self.selection_tops() {
            self.scene.remove(id);
        }
        self.selected = None;
    }

    pub fn duplicate_selected(&mut self) {
        let tops = self.selection_tops();
        let mut copies = self.scene.duplicate_all(&tops);
        copies.reverse(); // the main one last
        self.select_all(copies);
    }

    /// Puts the selected objects inside a new empty one, at their middle.
    pub fn group_selected(&mut self) {
        let tops = self.selection_tops();
        if tops.is_empty() {
            return;
        }
        let middle = tops.iter().map(|id| self.scene.world_matrix(*id).w_axis.truncate()).sum::<Vec3>() / tops.len() as f32;
        // siblings stay under their parent
        let parent = self.scene.get(tops[0]).and_then(|e| e.parent);
        let parent = parent.filter(|p| tops.iter().all(|id| self.scene.get(*id).and_then(|e| e.parent) == Some(*p)));
        let group = self.scene.add_empty(&tr!("Group", "Grupo"));
        self.scene.get_mut(group).unwrap().parent = parent;
        self.scene.set_world_pose(group, middle, Quat::IDENTITY);
        for id in tops {
            self.set_parent(id, Some(group));
        }
        self.selected = Some(group);
    }

    /// A file dragged from Content onto the Scene: placed (models, prefabs), or put on the
    /// object under the pointer (pictures, scripts, clips).
    pub fn drop_content(&mut self, rel: &str, hit: Option<(u64, Vec3)>, place: Vec3) {
        if self.playing() {
            return self.info(tr!("Stop the game before adding objects to the scene.", "Pare o jogo antes de adicionar objetos à cena."));
        }
        let ext = crate::assets::ext_of(rel);
        let ext = ext.as_str();
        let count = self.scene.entities.len();
        if crate::clips::only_clips(&self.project_dir.join(rel)) {
            return self.drop_clips(rel, hit.map(|h| h.0));
        } else if crate::assets::MODEL_EXTS.contains(&ext) {
            self.add_model_to_scene(rel);
        } else if ext == crate::scene::PREFAB_EXT {
            self.add_prefab_to_scene(rel);
        } else if crate::assets::IMAGE_EXTS.contains(&ext) || ext == crate::project::SCRIPT_EXT {
            let Some(e) = hit.and_then(|(id, _)| self.scene.get_mut(id)) else {
                return self.info(tr!("Drop it on an object.", "Solte sobre um objeto."));
            };
            if ext == crate::project::SCRIPT_EXT {
                e.script = Some(crate::scene::ScriptRef { path: rel.to_string(), ..Default::default() });
            } else if let Some(m) = &mut e.mesh {
                m.texture = Some(rel.to_string());
            }
            self.selected = hit.map(|h| h.0);
            return;
        }
        // rests on the place under the pointer
        if let Some(id) = self.selected.filter(|_| self.scene.entities.len() > count) {
            let (lo, hi) = self.world_box(id);
            self.scene.move_world(id, place - Vec3::new((lo.x + hi.x) / 2.0, lo.y, (lo.z + hi.z) / 2.0));
        }
    }

    /// World box of an object and everything under it: (lowest corner, highest corner).
    fn world_box(&self, id: u64) -> (Vec3, Vec3) {
        let (mut lo, mut hi) = (Vec3::splat(f32::INFINITY), Vec3::splat(f32::NEG_INFINITY));
        for e in self.scene.entities.iter().filter(|e| e.id == id || self.scene.is_descendant(e.id, id)) {
            let Some(m) = &e.mesh else { continue };
            for p in self.box_corners(e.id, m) {
                (lo, hi) = (lo.min(p), hi.max(p));
            }
        }
        if !lo.is_finite() {
            let p = self.scene.world_matrix(id).w_axis.truncate();
            return (p, p);
        }
        (lo, hi)
    }

    pub fn box_corners(&self, id: u64, m: &crate::scene::MeshRenderer) -> [Vec3; 8] {
        let world = self.scene.world_matrix(id);
        let (c, h) = m.local_bounds();
        std::array::from_fn(|i| {
            let sign = |bit: usize| if i & bit != 0 { 1.0 } else { -1.0 };
            world.transform_point3(c + h * Vec3::new(sign(1), sign(2), sign(4)))
        })
    }

    /// Lowers (or raises, when it starts inside) each selected object until it rests on what is
    /// under it.
    pub fn drop_to_floor(&mut self) {
        let tops = self.selection_tops();
        // what is drawn is the floor, with or without a collider
        let mut solid = self.scene.clone();
        solid.entities.retain(|e| e.mesh.is_some() && self.scene.is_visible(e.id));
        for e in &mut solid.entities {
            let world = self.scene.world_matrix(e.id);
            let mesh = e.mesh.as_ref().and_then(|m| m.model.as_ref()).is_some();
            let collider = if mesh { crate::scene::ColliderShape::Mesh } else { crate::scene::ColliderShape::Box };
            let kept = e.physics.take().filter(|p| p.collider == collider);
            e.physics = Some(kept.unwrap_or_else(|| crate::scene::Physics::new(crate::scene::BodyKind::Static, collider)));
            let p = e.physics.as_mut().unwrap();
            (p.kind, p.is_trigger) = (crate::scene::BodyKind::Static, false);
            let (scale, turn, at) = world.to_scale_rotation_translation();
            let (y, x, z) = turn.to_euler(glam::EulerRot::YXZ);
            (e.parent, e.position, e.scale) = (None, at, scale);
            e.rotation = Vec3::new(x.to_degrees(), y.to_degrees(), z.to_degrees());
        }
        crate::physics::fill_missing_colliders(&mut solid, &self.project_dir);
        let world = crate::physics::RayWorld::new(&solid);
        let mut nothing = 0;
        for id in tops {
            let own: Vec<u64> = self.scene.entities.iter().map(|e| e.id).filter(|e| *e == id || self.scene.is_descendant(*e, id)).collect();
            let (lo, hi) = self.world_box(id);
            // the highest place under its base
            let mut floor: Option<f32> = None;
            for ix in 0..5 {
                for iz in 0..5 {
                    let at = lo + (hi - lo) * Vec3::new(0.02 + 0.24 * ix as f32, 0.0, 0.02 + 0.24 * iz as f32);
                    let from = Vec3::new(at.x, lo.y + (hi.y - lo.y) * 0.5 + 0.01, at.z);
                    if let Some((_, d, _)) = world.cast(from, Vec3::NEG_Y, 1000.0, &own) {
                        floor = Some(floor.unwrap_or(f32::NEG_INFINITY).max(from.y - d));
                    }
                }
            }
            match floor {
                Some(y) => self.scene.move_world(id, Vec3::Y * (y - lo.y)),
                None => nothing += 1,
            }
        }
        if nothing > 0 {
            self.info(tr!("There is no floor under what is selected.", "Não há chão embaixo do que está selecionado."));
        }
    }

    /// Lines the selected objects up with the main one on an axis (0 X, 1 Y, 2 Z).
    pub fn align_selected(&mut self, axis: usize) {
        let Some(main) = self.selected else { return };
        let to = self.scene.world_matrix(main).w_axis[axis];
        for id in self.selection_tops() {
            let from = self.scene.world_matrix(id).w_axis[axis];
            self.scene.move_world(id, crate::viewport::AXES[axis] * (to - from));
        }
    }

    /// Spreads the selected objects evenly between the two at the ends of an axis.
    pub fn distribute_selected(&mut self, axis: usize) {
        let mut all: Vec<(f32, u64)> = self.selection_tops().into_iter().map(|id| (self.scene.world_matrix(id).w_axis[axis], id)).collect();
        if all.len() < 3 {
            return;
        }
        all.sort_by(|a, b| a.0.total_cmp(&b.0));
        let (first, last) = (all[0].0, all[all.len() - 1].0);
        let gap = (last - first) / (all.len() - 1) as f32;
        for (i, (at, id)) in all.into_iter().enumerate() {
            self.scene.move_world(id, crate::viewport::AXES[axis] * (first + gap * i as f32 - at));
        }
    }

    // ------------------------------------------------------------------ gizmo

    pub fn drag_starts(&self) -> Vec<DragStart> {
        self.selection_tops()
            .into_iter()
            .filter_map(|id| {
                let e = self.scene.get(id)?;
                let world = self.scene.world_matrix(id);
                Some(DragStart {
                    id,
                    position: e.position,
                    rotation: e.rotation,
                    scale: e.scale,
                    world: world.w_axis.truncate(),
                    turn: world.to_scale_rotation_translation().1,
                    parent_inv: self.scene.parent_inverse(id),
                })
            })
            .collect()
    }

    /// Puts the dragged objects where the gizmo is now: `metres` along the axis, or `degrees`
    /// around it, from where they started. With `snap`, on the steps chosen in the toolbar.
    pub fn drag_objects(&mut self, starts: &[DragStart], axis: usize, metres: f32, degrees: f32, snap: bool) {
        // the main object leads; when it moves with its parent, the first of the others does
        let Some(lead) = starts.iter().find(|s| Some(s.id) == self.selected).or(starts.first()) else { return };
        let dir = crate::viewport::AXES[axis];
        let several = starts.len() > 1;
        let steps = self.settings.snap;
        match self.tool {
            Tool::Move => {
                let by = if snap { snapped(lead.world[axis] + metres, steps.metres) - lead.world[axis] } else { metres };
                for s in starts {
                    // (nothing can be moved inside a parent squashed flat)
                    let Some(inv) = s.parent_inv else { continue };
                    let to = s.position + inv.transform_vector3(dir * by);
                    if let Some(e) = self.scene.get_mut(s.id) {
                        e.position = to;
                    }
                }
            }
            Tool::Rotate if !several => {
                let to = lead.rotation[axis] + degrees;
                let to = if snap { snapped(to, steps.degrees) } else { to };
                if let Some(e) = self.scene.get_mut(lead.id) {
                    e.rotation[axis] = to;
                }
            }
            Tool::Rotate => {
                let by = if snap { snapped(degrees, steps.degrees) } else { degrees };
                let q = Quat::from_axis_angle(dir, by.to_radians());
                for s in starts {
                    self.scene.set_world_pose(s.id, lead.world + q * (s.world - lead.world), q * s.turn);
                }
            }
            Tool::Scale => {
                let to = lead.scale[axis] + metres;
                let to = if snap { snapped(to, steps.scale).max(steps.scale) } else { to }.max(0.01);
                let times = if lead.scale[axis].abs() > 1e-6 { to / lead.scale[axis] } else { 1.0 };
                for s in starts {
                    let Some(e) = self.scene.get_mut(s.id) else { continue };
                    e.scale[axis] = if s.id == lead.id { to } else { (s.scale[axis] * times).max(0.01) };
                    // a group grows from the main object
                    if let Some(inv) = s.parent_inv.filter(|_| several) {
                        e.position = s.position + inv.transform_vector3(dir * (s.world[axis] - lead.world[axis]) * (times - 1.0));
                    }
                }
            }
        }
    }

    /// Rounds what was dragged, to keep numeric noise out of the saved scene.
    pub fn drag_done(&mut self, starts: &[DragStart]) {
        let r = |v: Vec3| (v * 1000.0).round() / 1000.0;
        for s in starts {
            if let Some(e) = self.scene.get_mut(s.id) {
                (e.position, e.rotation, e.scale) = (r(e.position), r(e.rotation), r(e.scale));
            }
        }
    }

    // ------------------------------------------------------------------ Inspector

    /// Gives the other selected objects what just changed in the main one.
    pub fn spread_changes(&mut self, before: &Entity) {
        let Some(now) = self.scene.get(before.id).filter(|e| *e != before) else { return };
        let (Ok(a), Ok(b)) = (serde_json::to_value(before), serde_json::to_value(now)) else { return };
        let mut changes = vec![];
        differences(&a, &b, &mut vec![], &mut changes);
        changes.retain(|(path, _)| !matches!(path[0].as_str(), "id" | "name" | "parent" | "prefab"));
        if changes.is_empty() {
            return;
        }
        let script = |v: &Value| v.pointer("/script/path").cloned();
        for id in self.selection().into_iter().skip(1) {
            let Some(e) = self.scene.get_mut(id) else { continue };
            let Ok(mut v) = serde_json::to_value(&*e) else { continue };
            for (path, value) in &changes {
                // the values of a script only make sense for the same script
                if path.len() > 1 && path[0] == "script" && path[1] != "path" && script(&v) != script(&b) {
                    continue;
                }
                put(&mut v, path, value);
            }
            if let Ok(mut new) = serde_json::from_value::<Entity>(v) {
                // what is not saved stays (the pose it is previewing)
                if let (Some(m), Some(old)) = (&mut new.mesh, &e.mesh) {
                    m.anim = old.anim.clone();
                    if m.model == old.model {
                        m.model_bounds = old.model_bounds;
                    }
                }
                *e = new;
            }
        }
    }
}

/// The values that differ, by path. A component that came or went is one value.
fn differences(a: &Value, b: &Value, path: &mut Vec<String>, out: &mut Vec<(Vec<String>, Value)>) {
    match (a, b) {
        (Value::Object(x), Value::Object(y)) => {
            let mut keys: Vec<&String> = x.keys().chain(y.keys()).collect();
            keys.sort();
            keys.dedup();
            for k in keys {
                path.push(k.clone());
                differences(x.get(k).unwrap_or(&Value::Null), y.get(k).unwrap_or(&Value::Null), path, out);
                path.pop();
            }
        }
        (Value::Array(x), Value::Array(y)) if x.len() == y.len() => {
            for (i, (p, q)) in x.iter().zip(y).enumerate() {
                path.push(i.to_string());
                differences(p, q, path, out);
                path.pop();
            }
        }
        _ if a != b => out.push((path.clone(), b.clone())),
        _ => {}
    }
}

/// Writes a value at a path, if what holds it is there.
fn put(v: &mut Value, path: &[String], value: &Value) {
    let Some((last, way)) = path.split_last() else { return };
    let mut at = v;
    for k in way {
        let next = match at {
            Value::Object(m) => m.get_mut(k),
            Value::Array(l) => k.parse::<usize>().ok().and_then(|i| l.get_mut(i)),
            _ => None,
        };
        let Some(next) = next else { return };
        at = next;
    }
    match at {
        Value::Object(m) => {
            // a component being added leaves alone the objects that have one
            let keep = way.is_empty() && value.is_object() && m.get(last).map(|x| x.is_object()).unwrap_or(false);
            if !keep {
                m.insert(last.clone(), value.clone());
            }
        }
        Value::Array(l) => {
            if let Some(x) = last.parse::<usize>().ok().and_then(|i| l.get_mut(i)) {
                *x = value.clone();
            }
        }
        _ => {}
    }
}

impl Scene {
    /// Moves an object in the world, whatever its parent.
    pub fn move_world(&mut self, id: u64, by: Vec3) {
        let Some(inv) = self.parent_inverse(id) else { return };
        if let Some(e) = self.get_mut(id) {
            e.position += inv.transform_vector3(by);
        }
    }
}
