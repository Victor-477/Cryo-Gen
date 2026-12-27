//! Undo and redo. A step keeps only what changed: the entities before and after, their order
//! when some came or went, and the scene's settings when those changed. Moving one object of a
//! big level costs one object, not a copy of the level.

use crate::scene::{Entity, Scene};
use std::collections::HashMap;

/// Steps kept.
const MAX_STEPS: usize = 500;

pub struct Step {
    /// What it did, for the Edit menu: "Move Crate".
    pub name: String,
    /// Before and after, `None` when it did not exist.
    entities: Vec<(Option<Entity>, Option<Entity>)>,
    /// The ids in order, before and after.
    order: Option<(Vec<u64>, Vec<u64>)>,
    /// The scene without its entities, before and after.
    settings: Option<Box<(Scene, Scene)>>,
    /// The state the scene is in after this step.
    state: u64,
}

pub struct History {
    /// The scene as last seen.
    last: Scene,
    undo: Vec<Step>,
    redo: Vec<Step>,
    /// The state before the oldest step kept, and the last number given.
    floor: u64,
    given: u64,
    /// The state that is on disk.
    saved: Option<u64>,
    /// Something changed that is not a step (see `absorb`).
    pub absorbed: bool,
}

impl Default for History {
    fn default() -> Self {
        History { last: Scene::empty(), undo: vec![], redo: vec![], floor: 0, given: 0, saved: Some(0), absorbed: false }
    }
}

/// The same once written to a file (the pose of a preview, for one, is not).
fn same_on_disk(a: &Entity, b: &Entity) -> bool {
    serde_json::to_string(a).ok() == serde_json::to_string(b).ok()
}

impl History {
    /// Starts again from a scene just opened or created.
    pub fn reset(&mut self, scene: &Scene, on_disk: bool) {
        *self = History { last: scene.clone(), saved: on_disk.then_some(0), ..Default::default() };
    }

    fn state(&self) -> u64 {
        self.undo.last().map(|s| s.state).unwrap_or(self.floor)
    }

    /// The scene is not as in its file.
    pub fn dirty(&self) -> bool {
        self.saved != Some(self.state())
    }

    pub fn mark_saved(&mut self) {
        self.saved = Some(self.state());
    }

    /// The scene is not as last seen.
    pub fn changed(&self, scene: &Scene) -> bool {
        *scene != self.last
    }

    /// The scene changed, but not by the user's hand (copies following their prefab): it is not
    /// a step, and Undo passes over it.
    pub fn absorb(&mut self, scene: &Scene) {
        if self.changed(scene) {
            self.last.clone_from(scene);
            self.absorbed = true;
        }
    }

    /// Notes what changed since the last time. True if something did.
    pub fn record(&mut self, scene: &Scene) -> bool {
        if *scene == self.last {
            return false;
        }
        let mut old: HashMap<u64, usize> = self.last.entities.iter().enumerate().map(|(i, e)| (e.id, i)).collect();
        let mut entities = vec![];
        for e in &scene.entities {
            match old.remove(&e.id).map(|i| &self.last.entities[i]) {
                Some(o) if o == e || same_on_disk(o, e) => {}
                Some(o) => entities.push((Some(o.clone()), Some(e.clone()))),
                None => entities.push((None, Some(e.clone()))),
            }
        }
        for o in &self.last.entities {
            if old.contains_key(&o.id) {
                entities.push((Some(o.clone()), None));
            }
        }
        let ids = |s: &Scene| s.entities.iter().map(|e| e.id).collect::<Vec<u64>>();
        let order = (self.last.entities.len() != scene.entities.len() || self.last.entities.iter().zip(&scene.entities).any(|(a, b)| a.id != b.id))
            .then(|| (ids(&self.last), ids(scene)));
        let (was, is) = (self.last.settings(), scene.settings());
        let settings = (was != is).then(|| Box::new((was, is)));
        self.last.clone_from(scene);
        if entities.is_empty() && order.is_none() && settings.is_none() {
            return false;
        }
        self.given += 1;
        let mut step = Step { name: String::new(), entities, order, settings, state: self.given };
        step.name = step.describe();
        self.undo.push(step);
        if self.undo.len() > MAX_STEPS {
            self.floor = self.undo.remove(0).state;
        }
        self.redo.clear();
        true
    }

    /// Takes the last change back. Gives its name.
    pub fn undo(&mut self, scene: &mut Scene) -> Option<String> {
        self.record(scene);
        let step = self.undo.pop()?;
        step.apply(scene, false);
        self.last.clone_from(scene);
        let name = step.name.clone();
        self.redo.push(step);
        Some(name)
    }

    pub fn redo(&mut self, scene: &mut Scene) -> Option<String> {
        if self.record(scene) {
            return None; // something new was done: there is nothing to do again
        }
        let step = self.redo.pop()?;
        step.apply(scene, true);
        self.last.clone_from(scene);
        let name = step.name.clone();
        self.undo.push(step);
        Some(name)
    }

    /// Names of the steps that can be undone and redone, the nearest first.
    pub fn undo_names(&self) -> impl Iterator<Item = &str> {
        self.undo.iter().rev().map(|s| s.name.as_str())
    }
    pub fn redo_names(&self) -> impl Iterator<Item = &str> {
        self.redo.iter().rev().map(|s| s.name.as_str())
    }
}

impl Step {
    fn apply(&self, scene: &mut Scene, forward: bool) {
        let mut gone = std::collections::HashSet::new();
        for (before, after) in &self.entities {
            let (from, to) = if forward { (before, after) } else { (after, before) };
            match to {
                Some(e) => match scene.get_mut(e.id) {
                    Some(mine) => mine.clone_from(e),
                    None => scene.entities.push(e.clone()),
                },
                None => gone.extend(from.as_ref().map(|e| e.id)),
            }
        }
        if !gone.is_empty() {
            scene.entities.retain(|e| !gone.contains(&e.id));
        }
        if let Some((before, after)) = &self.order {
            let place: HashMap<u64, usize> = if forward { after } else { before }.iter().enumerate().map(|(i, id)| (*id, i)).collect();
            scene.entities.sort_by_key(|e| place.get(&e.id).copied().unwrap_or(usize::MAX));
        }
        if let Some(s) = &self.settings {
            scene.set_settings(if forward { &s.1 } else { &s.0 });
        }
    }

    /// "Move Crate", "Delete 3 objects", "Change Lamp: Light".
    fn describe(&self) -> String {
        let count = |n: usize| tr!("{n} objects", "{n} objetos");
        // of what came or went, only the tops are named: a model with its parts is one object
        let tops = |list: Vec<&Entity>| {
            let ids: std::collections::HashSet<u64> = list.iter().map(|e| e.id).collect();
            let tops: Vec<&Entity> = list.into_iter().filter(|e| e.parent.map(|p| !ids.contains(&p)).unwrap_or(true)).collect();
            match tops[..] {
                [one] => one.name.clone(),
                _ => count(tops.len()),
            }
        };
        let added: Vec<&Entity> = self.entities.iter().filter(|c| c.0.is_none()).filter_map(|c| c.1.as_ref()).collect();
        let removed: Vec<&Entity> = self.entities.iter().filter(|c| c.1.is_none()).filter_map(|c| c.0.as_ref()).collect();
        let both: Vec<(&Entity, &Entity)> = self.entities.iter().filter_map(|c| c.0.as_ref().zip(c.1.as_ref())).collect();
        if !added.is_empty() {
            return tr!("Add {}", "Adicionar {}", tops(added));
        }
        if !removed.is_empty() {
            return tr!("Delete {}", "Excluir {}", tops(removed));
        }
        if both.is_empty() {
            return match &self.settings {
                Some(s) if s.0.animations != s.1.animations => tr!("Animation", "Animação"),
                Some(_) => tr!("Scene settings", "Configurações da cena"),
                None => tr!("Order of the objects", "Ordem dos objetos"),
            };
        }
        let what = match both[..] {
            [(_, now)] => now.name.clone(),
            _ => count(both.len()),
        };
        let mut keys: Vec<String> = vec![];
        for (a, b) in &both {
            for k in crate::prefab::changed_fields(a, b) {
                // (the link of a prefab copy lists its changes: it goes with any other change)
                if k != "prefab" && !keys.contains(&k) {
                    keys.push(k);
                }
            }
        }
        if keys.is_empty() {
            keys.push("prefab".into());
        }
        let has = |k: &str| keys.iter().any(|x| x == k);
        let only = |of: &[&str]| keys.iter().all(|k| of.contains(&k.as_str()));
        if has("parent") {
            return tr!("Change the parent of {what}", "Mudar o pai de {what}");
        }
        if only(&["position"]) {
            return tr!("Move {what}", "Mover {what}");
        }
        if only(&["position", "rotation"]) {
            return tr!("Rotate {what}", "Girar {what}");
        }
        if only(&["position", "scale"]) {
            return tr!("Scale {what}", "Escalar {what}");
        }
        if only(&["name"]) {
            return tr!("Rename {what}", "Renomear {what}");
        }
        match &keys[..] {
            [k] => tr!("Change {what}: {}", "Mudar {what}: {}", crate::prefab::field_label(k)),
            _ => tr!("Change {what}", "Mudar {what}"),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::scene::Shape;
    use glam::Vec3;

    #[test]
    fn a_step_keeps_only_what_changed() {
        let mut s = Scene::empty();
        let ids: Vec<u64> = (0..300).map(|i| s.add_empty(&format!("E{i}"))).collect();
        let mut h = History::default();
        h.reset(&s, true);
        assert!(!h.record(&s) && !h.dirty());
        s.get_mut(ids[100]).unwrap().position = Vec3::X;
        assert!(h.record(&s) && h.dirty());
        let step = &h.undo[0];
        assert!(step.entities.len() == 1 && step.order.is_none() && step.settings.is_none());
        assert_eq!(step.name, "Move E100");
    }

    #[test]
    fn everything_comes_back_as_it_was() {
        let mut s = Scene::empty();
        let a = s.add_mesh(Shape::Cube);
        let b = s.add_mesh(Shape::Sphere);
        s.get_mut(b).unwrap().parent = Some(a);
        let mut h = History::default();
        h.reset(&s, true);
        let mut states = vec![s.clone()];
        let mut names = vec![];
        let mut done = |s: &Scene, h: &mut History| {
            assert!(h.record(s));
            states.push(s.clone());
            names.push(h.undo_names().next().unwrap().to_string());
        };
        s.get_mut(a).unwrap().mesh.as_mut().unwrap().color = [1.0, 0.0, 0.0];
        done(&s, &mut h);
        s.duplicate(a);
        done(&s, &mut h);
        s.remove(a);
        done(&s, &mut h);
        s.fog = 0.02;
        done(&s, &mut h);
        s.entities.reverse();
        done(&s, &mut h);
        s.animations.push(crate::anim::Clip::new("Walk"));
        done(&s, &mut h);
        assert_eq!(names, ["Change Cube: Mesh", "Add Cube 2", "Delete Cube", "Scene settings", "Order of the objects", "Animation"]);
        // back to the start and forward again, more than once; new ids are never given twice
        let strip = |s: &Scene| {
            let mut s = s.clone();
            s.next_id = 0;
            s
        };
        for _ in 0..2 {
            for want in states.iter().rev().skip(1) {
                assert!(h.undo(&mut s).is_some());
                assert_eq!(strip(&s), strip(want));
            }
            assert!(!h.dirty() && h.undo(&mut s).is_none());
            for want in &states[1..] {
                assert!(h.redo(&mut s).is_some());
                assert_eq!(strip(&s), strip(want));
            }
            assert!(h.redo(&mut s).is_none());
        }
        // saved in the middle: clean only there
        h.undo(&mut s);
        h.mark_saved();
        assert!(!h.dirty());
        h.undo(&mut s);
        assert!(h.dirty());
        h.redo(&mut s);
        assert!(!h.dirty());
        // something new: what was undone is gone, and the saved state too when it was there
        h.undo(&mut s);
        s.fog = 0.05;
        h.record(&s);
        assert!(h.redo(&mut s).is_none() && h.dirty());
    }

    #[test]
    fn what_is_not_saved_is_not_a_step() {
        let mut s = Scene::empty();
        let a = s.add_mesh(Shape::Cube);
        let mut h = History::default();
        h.reset(&s, true);
        // a preview plays
        s.get_mut(a).unwrap().mesh.as_mut().unwrap().anim.time = 2.0;
        assert!(!h.record(&s) && !h.dirty() && h.undo(&mut s).is_none());
    }

    #[test]
    fn many_steps_keep_the_newest() {
        let mut s = Scene::empty();
        let a = s.add_empty("A");
        let mut h = History::default();
        h.reset(&s, true);
        for i in 0..MAX_STEPS + 20 {
            s.get_mut(a).unwrap().position.x = i as f32 + 1.0;
            h.record(&s);
        }
        let mut n = 0;
        while h.undo(&mut s).is_some() {
            n += 1;
        }
        assert_eq!(n, MAX_STEPS);
        assert_eq!(s.get(a).unwrap().position.x, 20.0);
        assert!(h.dirty(), "the scene that was opened is out of reach");
    }
}
