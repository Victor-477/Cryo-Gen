//! The Timeline's preview. While it shows a clip in the scene, the animated objects are where the
//! clip puts them, and what they had of their own waits here until the preview is left. Nothing of
//! it is saved, undone or taken to a prefab (see [`State::at_rest`]).

use crate::anim::{read_property, write_property, Action, Clip, Name, Property, Track};
use crate::app::{State, ACCENT};
use crate::scene::Scene;
use eframe::egui::{self, RichText};

/// A property that the clip changed.
struct Held {
    entity: u64,
    property: Property,
    /// What the scene has.
    own: [f32; 3],
    /// What the clip shows. If the object has something else now, it was changed by hand.
    shown: [f32; 3],
    /// What the object had when the scene was last put at rest.
    seen: [f32; 3],
}

/// What a clip changed in the scene.
pub struct Pose {
    held: Vec<Held>,
    /// The clip, by its place in the list, and its tracks at that time.
    clip: usize,
    tracks: Vec<Track>,
}

impl Pose {
    /// Puts the scene as the clip has it at time `t`.
    fn new(scene: &mut Scene, clip: usize, t: f32) -> Option<Pose> {
        let tracks = scene.animations.get(clip)?.tracks.clone();
        let mut held: Vec<Held> = vec![];
        for track in &tracks {
            let (id, p) = (track.entity, track.property);
            let (Some(own), Some(value)) = (read_property(scene, id, p), track.sample(t)) else { continue };
            write_property(scene, id, p, value);
            let shown = read_property(scene, id, p).unwrap_or(value);
            match held.iter_mut().find(|h| h.entity == id && h.property == p) {
                Some(h) => h.shown = shown,
                None => held.push(Held { entity: id, property: p, own, shown, seen: shown }),
            }
        }
        Some(Pose { held, clip, tracks })
    }

    /// Gives the scene back what it had of its own.
    fn lift(&mut self, scene: &mut Scene) {
        for h in &mut self.held {
            if let Some(now) = read_property(scene, h.entity, h.property) {
                h.seen = now;
                write_property(scene, h.entity, h.property, h.own);
            }
        }
    }

    /// Shows again what `lift` took away. The scene may have changed in the meantime.
    fn lay(&mut self, scene: &mut Scene) {
        self.held.retain_mut(|h| {
            let Some(own) = read_property(scene, h.entity, h.property) else { return false };
            h.own = own;
            write_property(scene, h.entity, h.property, h.seen);
            true
        });
    }

    /// What was changed by hand and has no key yet, with its value.
    fn by_hand(&self, scene: &Scene) -> Vec<(u64, Property, [f32; 3])> {
        let other = |a: &[f32; 3], b: &[f32; 3]| (0..3).any(|i| (a[i] - b[i]).abs() > 1e-5 * (1.0 + a[i].abs()));
        let now = self.held.iter().filter_map(|h| Some((h, read_property(scene, h.entity, h.property)?)));
        now.filter(|(h, now)| other(&h.shown, now)).map(|(h, now)| (h.entity, h.property, now)).collect()
    }
}

impl State {
    /// Shows the scene as the open clip has it at the playhead.
    pub fn show_pose(&mut self) {
        self.lift_pose();
        self.timeline.pose = Pose::new(&mut self.scene, self.timeline.clip, self.timeline.time);
    }

    fn lift_pose(&mut self) {
        if let Some(mut pose) = self.timeline.pose.take() {
            pose.lift(&mut self.scene);
        }
    }

    /// Leaves the preview: every object goes back to where it was.
    pub fn leave_preview(&mut self) {
        self.tell_lost_changes();
        self.lift_pose();
        self.timeline.previewing = false;
        self.timeline.sound = None;
        self.timeline.waiting = false;
    }

    /// Does something with the scene as it is without the preview. What is saved, undone or
    /// compared goes through here.
    pub fn at_rest<T>(&mut self, act: impl FnOnce(&mut State) -> T) -> T {
        let Some(mut pose) = self.timeline.pose.take() else { return act(self) };
        pose.lift(&mut self.scene);
        let out = act(self);
        pose.lay(&mut self.scene);
        self.timeline.pose = Some(pose);
        out
    }

    /// The pose follows the clip when its keys change (what was moved by hand stays), and goes away
    /// with it. The preview belongs to the Timeline: it waits while the Timeline is not on the screen.
    pub fn watch_preview(&mut self, seen: bool) {
        if self.playing() || !seen {
            if self.timeline.pose.is_some() {
                self.leave_preview();
                self.timeline.waiting = !self.playing();
            }
            return;
        }
        if std::mem::take(&mut self.timeline.waiting) {
            self.show_pose();
        }
        let Some(pose) = &self.timeline.pose else { return };
        let clip: Option<&Clip> = self.scene.animations.get(self.timeline.clip).filter(|_| pose.clip == self.timeline.clip);
        match clip {
            None => self.leave_preview(),
            Some(c) if c.tracks != pose.tracks => {
                let moved = pose.by_hand(&self.scene);
                self.show_pose();
                for (id, p, value) in moved {
                    write_property(&mut self.scene, id, p, value);
                }
            }
            Some(_) => {}
        }
    }

    /// What was changed by hand in the preview and has no key yet.
    pub fn without_key(&self) -> Vec<(u64, Property, [f32; 3])> {
        self.timeline.pose.as_ref().map(|p| p.by_hand(&self.scene)).unwrap_or_default()
    }

    /// Says what is about to go back to its place for not having a key.
    pub fn tell_lost_changes(&mut self) {
        let mut names: Vec<String> = vec![];
        for (id, ..) in self.without_key() {
            let name = self.scene.get(id).map(|e| e.name.clone()).unwrap_or_default();
            if !names.contains(&name) {
                names.push(name);
            }
        }
        if !names.is_empty() {
            self.info(tr!(
                "{} went back to where the animation has it: it was changed in the preview, but no key recorded it.",
                "{} voltou para onde a animação o coloca: foi mudado na prévia, mas nenhuma chave gravou isso.",
                names.join(", ")
            ));
        }
    }

    /// How much of each morph of its model an object shows now.
    pub fn morphs_now(&mut self, id: u64) -> Vec<(Name, f32)> {
        let Some(m) = self.scene.get(id).and_then(|e| e.mesh.as_ref()) else { return vec![] };
        let Some(sk) = m.model.as_ref().and_then(|file| self.assets.model(file)?.skeleton.clone()) else { return vec![] };
        sk.morphs.iter().map(|morph| Name::new(&morph.name)).zip(crate::pose::morphs(&sk, m)).collect()
    }

    /// The morphs set by hand that the open clip does not have like that at the playhead.
    pub fn morphs_without_key(&self, id: u64) -> Vec<Name> {
        let tracks = self.scene.animations.get(self.timeline.clip).map_or(&[][..], |c| &c.tracks);
        let recorded = |name: Name| tracks.iter().find(|t| t.entity == id && t.property == Property::Morph(name))?.sample(self.timeline.time);
        let morphs = self.scene.get(id).and_then(|e| e.mesh.as_ref()).map(|m| &m.morphs);
        let by_hand = morphs.into_iter().flatten().map(|(name, weight)| (Name::new(name), *weight));
        by_hand.filter(|(name, weight)| recorded(*name).is_none_or(|v| (v[0] - weight).abs() > 1e-4)).map(|m| m.0).collect()
    }

    /// Records the value a property has now at the playhead. Gives the track and the key.
    pub fn record_key(&mut self, id: u64, property: Property) -> Option<(usize, usize)> {
        let value = match property {
            // (also when it is a clip of the model that moves it)
            Property::Morph(name) => [self.morphs_now(id).iter().find(|m| m.0 == name)?.1, 0.0, 0.0],
            _ => read_property(&self.scene, id, property)?,
        };
        let clip = self.scene.animations.get_mut(self.timeline.clip)?;
        let key = clip.track_mut(id, property).set_key(self.timeline.time, value);
        let track = clip.tracks.iter().position(|t| t.entity == id && t.property == property)?;
        let held = self.timeline.pose.iter_mut().flat_map(|p| &mut p.held);
        held.filter(|h| h.entity == id && h.property == property).for_each(|h| h.shown = value);
        Some((track, key))
    }

    /// The bar over the Scene while the Timeline shows a clip in it.
    pub fn preview_bar(&mut self, ui: &mut egui::Ui) {
        let Some(clip) = self.scene.animations.get(self.timeline.clip) else { return };
        let (name, now) = (clip.name.clone(), self.timeline.time);
        let said = clip.markers.iter().rev().find_map(|m| match &m.action {
            Action::Subtitle { text, seconds } if m.t <= now && now < m.t + seconds => Some(text.clone()),
            _ => None,
        });
        let moved = self.without_key();
        let (mut leave, mut record) = (false, false);
        egui::Frame::popup(ui.style()).show(ui, |ui| {
            ui.horizontal(|ui| {
                let back = ui.button(tr!("◀ Leave the preview", "◀ Sair da prévia"));
                leave = back.on_hover_text(tr!("Every object goes back to where it was", "Cada objeto volta para onde estava")).clicked();
                ui.label(RichText::new(format!("🎬 {name} · {:.2} s", self.timeline.time)).color(ACCENT).strong());
                if !moved.is_empty() {
                    let button = ui.button(RichText::new(tr!("◆ Record key", "◆ Gravar chave")).color(ACCENT));
                    record = button
                        .on_hover_text(tr!(
                            "What was moved by hand becomes a key at this instant. Without a key, it goes back when the preview is left.",
                            "O que foi movido à mão vira uma chave neste instante. Sem chave, volta ao sair da prévia."
                        ))
                        .clicked();
                }
            });
            if let Some(said) = said {
                ui.label(format!("“{said}”"));
            }
        });
        if record {
            for (id, property, _) in moved {
                self.record_key(id, property);
            }
        }
        if leave {
            self.leave_preview();
        }
    }
}
