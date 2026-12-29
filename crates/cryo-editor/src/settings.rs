//! Per-user editor settings (language, tutorial progress, last project), stored in
//! `~/.cryo-engine/settings.json`. Set `CRYO_HOME` to use another folder.

use serde::{Deserialize, Serialize};
use std::path::PathBuf;

#[derive(Serialize, Deserialize, Default, Clone)]
pub struct Settings {
    /// "en" or "pt".
    #[serde(default)]
    pub language: String,
    /// The welcome tour was already shown once.
    #[serde(default)]
    pub tour_seen: bool,
    /// Ids of the tutorials the user finished.
    #[serde(default)]
    pub tutorials_done: Vec<String>,
    #[serde(default)]
    pub last_project: Option<String>,
    /// "high", "medium" or "low": how much of a scene's effects and shadows are drawn.
    #[serde(default)]
    pub graphics: String,
    /// Size of the 3D picture on dense screens, 0.5 to 1 (not set or 0: automatic from the
    /// quality). 1 draws every pixel of the screen.
    #[serde(default)]
    pub resolution: Option<f32>,
    /// How the edges of things are made smooth: "taa", "msaa", or empty (the quality decides).
    #[serde(default)]
    pub edges: String,
    /// Steps of the gizmo in the editor.
    #[serde(default)]
    pub snap: SnapSteps,
    /// Most frames per second a running game draws: 30, 60, 120, or 0 for no limit.
    /// Not set: 60.
    #[serde(default)]
    pub fps_limit: Option<u32>,
    /// Volumes, 0 to 1 (not set: full).
    #[serde(default)]
    pub volume_master: Option<f32>,
    #[serde(default)]
    pub volume_music: Option<f32>,
    #[serde(default)]
    pub volume_effects: Option<f32>,
    #[serde(default)]
    pub volume_voices: Option<f32>,
    #[serde(default)]
    pub volume_ambience: Option<f32>,
    /// The player's control changes, per project (folder name), name -> inputs.
    #[serde(default)]
    pub bindings: std::collections::HashMap<String, std::collections::HashMap<String, Vec<String>>>,
    /// The game's own options (menus.json), per project: id -> value.
    #[serde(default)]
    pub game_options: std::collections::HashMap<String, std::collections::HashMap<String, f64>>,
    /// The language the player chose for a game that has several, per project.
    #[serde(default)]
    pub game_language: std::collections::HashMap<String, String>,
    /// The editor looks for new versions once a day (not set: yes), when it last did (seconds
    /// since 1970), and the one that is not to be told about.
    #[serde(default)]
    pub updates: Option<bool>,
    #[serde(default)]
    pub updates_looked: u64,
    #[serde(default)]
    pub update_skipped: String,
}

/// Moving, rotating and scaling by steps (Ctrl does the opposite of `on` while held).
#[derive(Serialize, Deserialize, Clone, Copy, PartialEq, Debug)]
#[serde(default)]
pub struct SnapSteps {
    pub on: bool,
    pub metres: f32,
    pub degrees: f32,
    pub scale: f32,
}

impl Default for SnapSteps {
    fn default() -> Self {
        SnapSteps { on: false, metres: 0.5, degrees: 15.0, scale: 0.1 }
    }
}

fn home() -> Option<PathBuf> {
    std::env::var_os("HOME").or_else(|| std::env::var_os("USERPROFILE")).map(PathBuf::from)
}

/// Where a game's `save.set` values are kept: one file per project (by folder name) or per
/// exported game (by title).
pub fn save_file(project: &std::path::Path) -> Option<PathBuf> {
    let name: String = crate::project::project_key(project)
        .chars()
        .map(|c| if c.is_alphanumeric() || c == '-' || c == '_' { c } else { '_' })
        .collect();
    settings_dir().map(|d| d.join("saves").join(format!("{name}.json")))
}

pub fn settings_dir() -> Option<PathBuf> {
    // the tests never touch the settings and saves of whoever runs them
    if cfg!(test) {
        return Some(std::env::temp_dir().join(format!("cryo_test_home_{}", std::process::id())));
    }
    match std::env::var_os("CRYO_HOME") {
        Some(dir) => Some(PathBuf::from(dir)),
        None => home().map(|h| h.join(".cryo-engine")),
    }
}

impl Settings {
    /// The frame-rate limit in use (0 = none).
    pub fn fps(&self) -> u32 {
        match self.fps_limit {
            Some(v) if [0, 30, 60, 120].contains(&v) => v,
            _ => 60,
        }
    }

    pub fn load() -> Settings {
        settings_dir()
            .map(|d| crate::project::read_config(&d.join("settings.json")))
            .unwrap_or_default()
    }

    /// Best effort: a read-only home folder must never stop the editor.
    pub fn save(&self) {
        if let Some(dir) = settings_dir() {
            if std::fs::create_dir_all(&dir).is_ok() {
                let file = dir.join("settings.json");
                let json = self.over(&std::fs::read_to_string(&file).unwrap_or_default());
                crate::project::write_atomic(&file, json).ok();
            }
        }
    }

    /// The file with these settings, and with what it has that this version does not know: the
    /// games of a computer share it with the editor, and some come with a newer engine.
    fn over(&self, file: &str) -> String {
        #[derive(Serialize)]
        struct Both<'a> {
            #[serde(flatten)]
            known: &'a Settings,
            #[serde(flatten)]
            others: std::collections::BTreeMap<String, serde_json::Value>,
        }
        let known = serde_json::to_value(self).unwrap_or_default();
        let mut others: std::collections::BTreeMap<String, serde_json::Value> = serde_json::from_str(file).unwrap_or_default();
        others.retain(|name, _| known.get(name).is_none());
        serde_json::to_string_pretty(&Both { known: self, others }).unwrap_or_default()
    }
}

/// Where the example project lives when the editor is started without a project folder.
pub fn default_project_dir() -> PathBuf {
    match std::env::var_os("CRYO_HOME") {
        Some(dir) => PathBuf::from(dir).join("FrostpeakIsles"),
        None => home().unwrap_or_else(|| PathBuf::from(".")).join("CryoProjects").join("FrostpeakIsles"),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn frame_rate_limit_defaults_to_60_and_accepts_only_the_offered_values() {
        let mut s = Settings::default();
        assert_eq!(s.fps(), 60);
        for v in [0, 30, 60, 120] {
            s.fps_limit = Some(v);
            assert_eq!(s.fps(), v);
        }
        s.fps_limit = Some(45);
        assert_eq!(s.fps(), 60);
        // old settings files have no limit: they still load
        let old: Settings = serde_json::from_str(r#"{"language":"pt","graphics":"low"}"#).unwrap();
        assert_eq!((old.fps(), old.graphics.as_str()), (60, "low"));
    }

    /// A game with an older engine saves its options over the file of a newer one.
    #[test]
    fn what_a_newer_version_wrote_is_kept() {
        let s = Settings { language: "pt".into(), volume_music: Some(0.1), ..Default::default() };
        let text = s.over(r#"{ "language": "en", "volume_music": 1.0, "weather": { "rain": 0.5 }, "touch": true }"#);
        let v: serde_json::Value = serde_json::from_str(&text).unwrap();
        assert_eq!((&v["language"], &v["weather"]["rain"], &v["touch"]), (&"pt".into(), &0.5.into(), &true.into()));
        assert!(text.contains("\"volume_music\": 0.1,"), "{text}");
        assert_eq!(serde_json::from_str::<Settings>(&s.over("not a file")).unwrap().language, "pt");
    }
}
