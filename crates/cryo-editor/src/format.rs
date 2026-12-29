//! The version of the files the engine writes (scenes, prefabs, saves, project settings…). Each
//! file says which one it is in; an older file goes through one conversion per change made to
//! the format since, and a newer one is refused, as saving it would lose what is not known here.

use serde::{de::DeserializeOwned, Serialize};
use serde_json::Value;

/// One change of format: makes a file of a version into one of the next.
pub type Step = fn(&mut Value);

/// Scenes. 0: until 0.25, when they did not say; 1: until 0.27; 2: until 0.28, without morphs.
pub const SCENE: &[Step] = &[|_| {}, farther_shadows, |_| {}];
/// Prefabs. 1: until 0.19, without links to other prefabs; 2: until 0.27; 3: until 0.28.
pub const PREFAB: &[Step] = &[|_| {}, |_| {}, farther_shadows, |_| {}];
/// The files that a model takes clips from.
pub const CLIPS: &[Step] = &[|_| {}];
/// What `save.set` keeps.
pub const SAVE: &[Step] = &[|_| {}];
/// `project.json`.
pub const PROJECT: &[Step] = &[|_| {}];
/// The files that did not say their version until 0.30: `menus.json`, `hud.json`, `rpg.json`,
/// `input.json`, effects and animators.
pub const MENUS: &[Step] = &[|_| {}];
pub const HUD: &[Step] = &[|_| {}];
pub const RPG: &[Step] = &[|_| {}];
pub const CONTROLS: &[Step] = &[|_| {}];
pub const EFFECT: &[Step] = &[|_| {}];
pub const ANIMATOR: &[Step] = &[|_| {}];

/// Shadows of the sun reached 26 metres unless told otherwise, as farther ones were less sharp.
/// Where nobody chose, they reach as far as they do now.
fn farther_shadows(v: &mut Value) {
    for e in v.get_mut("entities").and_then(Value::as_array_mut).into_iter().flatten() {
        let Some(light) = e.get_mut("light").and_then(Value::as_object_mut) else { continue };
        if light.get("shadow_distance").and_then(Value::as_f64) == Some(26.0) {
            light.remove("shadow_distance");
        }
    }
}

/// The version written now: one more for each step.
pub const fn current(steps: &[Step]) -> u32 {
    steps.len() as u32
}

/// The text of a file, with the version of now in its `format`.
pub fn write<T: Serialize>(what: &T, steps: &[Step]) -> Result<String, String> {
    #[derive(Serialize)]
    struct Dated<'a, T> {
        format: u32,
        #[serde(flatten)]
        what: &'a T,
    }
    serde_json::to_string_pretty(&Dated { format: current(steps), what }).map_err(|e| e.to_string())
}

/// Reads a file, bringing it to the version of now. `key` is where the file says its version.
pub fn read<T: DeserializeOwned>(text: &str, key: &str, steps: &[Step]) -> Result<T, String> {
    let mut v: Value = serde_json::from_str(text).map_err(|e| e.to_string())?;
    let version = v.get(key).and_then(|n| n.as_u64()).unwrap_or(0) as usize;
    if version > steps.len() {
        return Err(tr!(
            "it was saved by a newer version of the Cryo Engine (format {version}; this one reads up to {}). Update the engine to open it",
            "foi salvo por uma versão mais nova da Cryo Engine (formato {version}; esta lê até {}). Atualize a engine para abrir",
            steps.len()
        ));
    }
    for step in &steps[version..] {
        step(&mut v);
    }
    if let Some(o) = v.as_object_mut() {
        o.insert(key.to_string(), current(steps).into());
    }
    serde_json::from_value(v).map_err(|e| e.to_string())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn old_files_go_through_every_step_and_newer_ones_are_refused() {
        #[derive(serde::Deserialize)]
        struct Door {
            v: u32,
            metres: f32,
            open: bool,
        }
        // 0: `width` in centimetres; 1: `metres`; 2: `open` instead of `state`
        let steps: &[Step] = &[
            |v| {
                let cm = v["width"].as_f64().unwrap_or(100.0);
                v["metres"] = (cm / 100.0).into();
            },
            |v| v["open"] = (v["state"] == "open").into(),
        ];
        let read = |text: &str| super::read::<Door>(text, "v", steps);
        let d = read(r#"{ "width": 250, "state": "open" }"#).unwrap();
        assert!(d.v == 2 && d.metres == 2.5 && d.open);
        let d = read(r#"{ "v": 1, "metres": 3, "state": "shut" }"#).unwrap();
        assert!(d.metres == 3.0 && !d.open);
        let d = read(r#"{ "v": 2, "metres": 3, "open": true }"#).unwrap();
        assert!(d.open);
        assert!(read(r#"{ "v": 3 }"#).err().unwrap().contains("newer version"));
        assert!(read("{ half").is_err());
    }
}
