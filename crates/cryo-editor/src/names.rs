//! The names of the project a script writes inside of texts: `input.down("space")`,
//! `sound.play("sounds/coin.wav")`. The script editor suggests them (see `complete.rs`).

use crate::app::State;
use crate::complete::{Named, Place};
use crate::highlight::{tokens, Kind};
use crate::outline::{Outline, What};
use crate::project::SCRIPT_EXT;

/// Adds a name that is not there yet.
fn add(out: &mut Vec<Named>, name: &str, what: impl Into<String>) {
    if !name.is_empty() && !out.iter().any(|n| n.0 == name) {
        out.push((name.to_string(), what.into()));
    }
}

/// The names written in a script right after some pieces: `global` `.` gives `score` of
/// `global.score`.
fn after(text: &str, pieces: &[&str]) -> Vec<String> {
    let toks = tokens(text);
    let words: Vec<(&str, Kind)> = toks.iter().filter(|t| t.kind != Kind::Comment).map(|t| (&text[t.start..t.end], t.kind)).collect();
    let mut out = vec![];
    for w in words.windows(pieces.len() + 1) {
        let (last, kind) = w[pieces.len()];
        if pieces.iter().zip(w).all(|(p, w)| *p == w.0) && matches!(kind, Kind::Word | Kind::Text) {
            out.push(last.trim_matches('"').to_string());
        }
    }
    out
}

/// Every key a script can read, as `input.down` calls them, the most common first.
fn keys() -> Vec<String> {
    let mut names: Vec<String> = ["space", "shift", "ctrl", "alt", "enter", "escape", "tab", "up", "down", "left", "right", "mouse_left", "mouse_right", "mouse_middle"].map(String::from).into();
    names.extend(('a'..='z').chain('0'..='9').map(|c| c.to_string()));
    names.extend(crate::input::BUTTONS.iter().map(|b| b.to_string()));
    names.extend(eframe::egui::Key::ALL.iter().map(|k| crate::input::key_name(k.name())));
    names
}

impl State {
    /// The names a text may have in that place, with what each one is.
    pub fn names_of(&mut self, kind: &str) -> Vec<Named> {
        let mut out = vec![];
        let dir = self.project_dir.clone();
        let words = |out: &mut Vec<Named>, list: &[&str]| list.iter().for_each(|w| add(out, w, ""));
        let files = |st: &State, out: &mut Vec<Named>, exts: &[&str]| st.project_files(exts).iter().for_each(|f| add(out, f, ""));
        match kind {
            "key" => {
                for b in crate::input::load(&dir, None) {
                    add(&mut out, &b.name, b.label);
                }
                keys().iter().for_each(|k| add(&mut out, k, ""));
            }
            "axis" => words(&mut out, &crate::input::AXES),
            "name" => self.scene.entities.iter().for_each(|e| add(&mut out, &e.name, "")),
            "tag" => {
                for e in &self.scene.entities {
                    if !e.tag.is_empty() && !out.iter().any(|n: &Named| n.0 == e.tag) {
                        let n = self.scene.entities.iter().filter(|o| o.tag == e.tag).count();
                        add(&mut out, &e.tag, tr!("{n} object(s) of the scene", "{n} objeto(s) da cena"));
                    }
                }
            }
            "channel" => crate::audio::Channel::ALL.iter().for_each(|c| add(&mut out, c.code(), c.label())),
            "sound" => files(self, &mut out, crate::assets::SOUND_EXTS),
            "scene" => files(self, &mut out, &[crate::project::SCENE_EXT]),
            "prefab" => files(self, &mut out, &[crate::scene::PREFAB_EXT]),
            "video" => files(self, &mut out, &[crate::video::EXT]),
            "script" => {
                files(self, &mut out, &[SCRIPT_EXT]);
                out.retain(|f| Some(&f.0) != self.editor.path.as_ref());
            }
            "effect" => {
                words(&mut out, crate::fx::EFFECTS);
                files(self, &mut out, &["cryofx"]);
            }
            "burst" => words(&mut out, crate::fx::PRESETS),
            "mark" => {
                crate::decal::READY.iter().for_each(|p| add(&mut out, p, crate::decal::ready_name(p)));
                files(self, &mut out, crate::assets::IMAGE_EXTS);
            }
            "clip" => {
                for c in &self.scene.animations {
                    add(&mut out, &c.name, tr!("Timeline, {:.1} s", "Linha do tempo, {:.1} s", c.duration));
                }
            }
            "rig" | "morph" => {
                // the models of the objects with this script first
                let file = self.editor.path.clone();
                let has = |e: &crate::scene::Entity| e.script.as_ref().is_some_and(|s| Some(&s.path) == file.as_ref());
                let mut models: Vec<(bool, String)> = self.scene.entities.iter().filter_map(|e| Some((!has(e), e.mesh.as_ref()?.model.clone()?))).collect();
                models.sort();
                models.dedup_by(|a, b| a.1 == b.1);
                for (_, model) in &models {
                    let names = if kind == "rig" { self.assets.clip_names(model) } else { self.assets.morph_names(model) };
                    names.iter().for_each(|n| add(&mut out, n, model.as_str()));
                }
            }
            "option" => crate::menus::Menus::load(&dir).options.iter().for_each(|o| add(&mut out, &o.id, o.label.as_str())),
            "language" => {
                let texts = crate::texts::Texts::load(&dir);
                texts.codes().iter().for_each(|c| add(&mut out, c, crate::texts::name_of(c, |_| true)));
            }
            "screen" => {
                words(&mut out, &["main", "pause", "options", "credits"]);
                crate::menus::Menus::load(&dir).screens.iter().for_each(|s| add(&mut out, &s.id, s.title.as_str()));
            }
            "hud" => crate::hud::Hud::load(&dir).elements.iter().for_each(|e| add(&mut out, &e.id, e.kind.as_str())),
            "slot" => words(&mut out, &crate::rpg::EQUIP_SLOTS),
            "item" => crate::rpg::Rpg::load(&dir).items.iter().for_each(|i| add(&mut out, &i.id, i.name.as_str())),
            "skill" => crate::rpg::Rpg::load(&dir).skills.iter().for_each(|s| add(&mut out, &s.id, s.name.as_str())),
            "talent" => crate::rpg::Rpg::load(&dir).talents.iter().for_each(|t| add(&mut out, &t.id, t.name.as_str())),
            "stat" => {
                let rpg = crate::rpg::Rpg::load(&dir);
                let stats = rpg.levels.stats_per_level.keys().chain(rpg.items.iter().flat_map(|i| i.stats.keys())).chain(rpg.talents.iter().flat_map(|t| t.stats.keys()));
                stats.for_each(|s| add(&mut out, s, ""));
            }
            "shape" => words(&mut out, &["cube", "sphere", "plane", "cylinder", "cone", "capsule"]),
            "body" => words(&mut out, &["dynamic", "static"]),
            "collider" => words(&mut out, &["box", "sphere"]),
            "side" => words(&mut out, &["left", "right"]),
            "saved" | "global" | "event" => {
                for (file, text) in self.all_scripts() {
                    let mut found = vec![];
                    match kind {
                        "saved" => ["set", "get", "has"].iter().for_each(|f| found.extend(after(&text, &["save", ".", f, "("]))),
                        "global" => found = after(&text, &["global", "."]),
                        _ => {
                            found = Outline::new(&text).decls.into_iter().filter(|d| d.what == What::Event).map(|d| d.name).collect();
                            [&["emit", "("][..], &[".", "send", "("]].iter().for_each(|call| found.extend(after(&text, call)));
                        }
                    }
                    // (the events of the engine are suggested by themselves)
                    let engine = |name: &str| kind == "event" && crate::api::method("events", name).is_some();
                    found.iter().filter(|n| !engine(n)).for_each(|n| add(&mut out, n, file.as_str()));
                }
            }
            _ => {}
        }
        out
    }

    /// The script that has an event, for who sends it.
    pub fn event_place(&self, name: &str) -> Option<Place> {
        self.all_scripts().into_iter().find_map(|(file, text)| {
            let found = Outline::new(&text).decls.into_iter().find(|d| d.what == What::Event && d.name == name)?;
            Some(Place { file: Some(file), at: found.at })
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn names_are_read_where_they_are_written() {
        let text = "script A {\n on start() {\n global.score = 1 // global.no\n log(global . lives)\n save.set(\"best\", 2)\n emit(\"hit\", 1)\n }\n}";
        assert_eq!(after(text, &["global", "."]), ["score", "lives"]);
        assert_eq!(after(text, &["save", ".", "set", "("]), ["best"]);
        assert_eq!(after(text, &["emit", "("]), ["hit"]);
        assert!(after("", &["emit", "("]).is_empty());
    }

    #[test]
    fn every_key_is_there_once() {
        let mut out: Vec<Named> = vec![];
        keys().iter().for_each(|k| add(&mut out, k, ""));
        for k in ["space", "e", "7", "f1", "up", "escape", "pad_a", "mouse_left"] {
            assert_eq!(out.iter().filter(|n| n.0 == k).count(), 1, "{k}");
        }
        // the names are the ones the game compares with
        for k in eframe::egui::Key::ALL {
            assert!(out.iter().any(|n| n.0 == crate::input::key_name(k.name())), "{k:?}");
        }
    }
}
