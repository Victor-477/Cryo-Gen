//! Script files while the game runs: reading them, taking the versions saved meanwhile, and
//! where the game stops for the debugger.

use super::{log, LogLevel, LogLine, Running, Runtime};
use crate::scene::Scene;
use cryo_lang::{Breakpoint, CryoError, Script};
use std::collections::{BTreeMap, HashMap};
use std::path::Path;
use std::rc::Rc;
use std::time::SystemTime;

/// Where the game stops, set in the script editor: for each file, the lines (from 1) and what
/// must be true there (nothing: always).
pub type Breakpoints = HashMap<String, BTreeMap<usize, String>>;

/// Files of the project and when each was written.
type Files = Vec<(String, Option<SystemTime>)>;

/// A script as it was last read.
pub(super) struct Loaded {
    /// `None`: it has an error and has not run yet.
    pub script: Option<Rc<Script>>,
    /// Its file and the ones it uses.
    files: Files,
}

fn written(project_dir: &Path, file: &str) -> Option<SystemTime> {
    std::fs::metadata(project_dir.join(file)).and_then(|m| m.modified()).ok()
}

/// Reads a script and the files it uses, for whoever wants to know what is in it.
pub fn read_script(project_dir: &Path, path: &str) -> Result<Rc<Script>, CryoError> {
    cryo_lang::load(path, &mut |file| read_file(project_dir, file))
}

pub fn read_file(project_dir: &Path, file: &str) -> Result<String, String> {
    std::fs::read_to_string(project_dir.join(file)).map_err(|e| e.to_string())
}

fn load(project_dir: &Path, path: &str) -> (Result<Rc<Script>, CryoError>, Files) {
    let mut files = vec![];
    let script = cryo_lang::load(path, &mut |file| {
        // (the time first: a file written while it is read is read again)
        files.push((file.to_string(), written(project_dir, file)));
        read_file(project_dir, file)
    });
    (script, files)
}

/// The breakpoints of the files a script is made of.
fn stops_of(running: &Running, all: &Breakpoints) -> Vec<Breakpoint> {
    let own = std::iter::once((None, running.path.as_str()));
    let used = running.inst.uses().map(|f| (Some(f.to_string()), f));
    let mut out = vec![];
    for (file, path) in own.chain(used) {
        for (line, condition) in all.get(path).into_iter().flatten() {
            out.push(Breakpoint { file: file.clone(), line: *line, condition: condition.clone() });
        }
    }
    out
}

impl Runtime {
    /// The script, read the first time an object needs it.
    pub(super) fn script(&mut self, path: &str, logs: &mut Vec<LogLine>) -> Option<Rc<Script>> {
        if let Some(l) = self.scripts.get(path) {
            return l.script.clone();
        }
        let (script, files) = load(&self.project_dir, path);
        let script = match script {
            Ok(s) => {
                self.warn_about(path, &s, logs);
                Some(s)
            }
            Err(e) => {
                log(logs, LogLevel::Error, format!("{path}: {e}"));
                None
            }
        };
        self.scripts.insert(path.to_string(), Loaded { script: script.clone(), files });
        script
    }

    /// What will certainly fail if the game gets there is told at the start.
    fn warn_about(&self, path: &str, script: &Script, logs: &mut Vec<LogLine>) {
        for e in crate::api::mistakes(script) {
            log(logs, LogLevel::Warn, format!("{path}: {e}"));
        }
    }

    /// The game stops at these places from now on.
    pub fn set_breakpoints(&mut self, all: &Breakpoints) {
        if self.breakpoints != *all {
            self.breakpoints = all.clone();
            for r in self.instances.values_mut() {
                r.inst.set_breakpoints(&stops_of(r, &self.breakpoints));
            }
        }
    }

    pub(super) fn put_breakpoints(&self, running: &mut Running) {
        if !self.breakpoints.is_empty() {
            running.inst.set_breakpoints(&stops_of(running, &self.breakpoints));
        }
    }

    /// This file was just saved: `reload_scripts` reads it, whatever its time says.
    pub fn script_saved(&mut self, file: &str) {
        for l in self.scripts.values_mut() {
            for f in l.files.iter_mut().filter(|f| f.0 == file) {
                f.1 = None;
            }
        }
    }

    /// Takes the new versions of the scripts written since they were read. The game goes on:
    /// fields keep their values, and objects whose script had stopped by an error begin again.
    pub fn reload_scripts(&mut self, scene: &mut Scene, logs: &mut Vec<LogLine>) {
        let dir = &self.project_dir;
        let is_new = |l: &Loaded| l.files.iter().any(|(f, at)| written(dir, f).is_some_and(|t| Some(t) != *at));
        let mut paths: Vec<String> = self.scripts.iter().filter(|(_, l)| is_new(l)).map(|(p, _)| p.clone()).collect();
        paths.sort_unstable();
        for path in paths {
            self.reload_script(scene, &path, logs);
        }
    }

    fn reload_script(&mut self, scene: &mut Scene, path: &str, logs: &mut Vec<LogLine>) {
        let (read, files) = load(&self.project_dir, path);
        let script = match read {
            Ok(s) => s,
            Err(e) => {
                let running = self.scripts.get_mut(path).map(|l| {
                    l.files = files; // (asked again when they change again)
                    l.script.is_some()
                });
                let note = if running == Some(true) { tr!(" (the game goes on with the version it had)", " (o jogo continua com a versão que tinha)") } else { String::new() };
                log(logs, LogLevel::Error, format!("{path}: {e}{note}"));
                return;
            }
        };
        self.warn_about(path, &script, logs);
        self.scripts.insert(path.to_string(), Loaded { script: Some(script.clone()), files });
        let with_it: Vec<(u64, Vec<String>)> = scene
            .entities
            .iter()
            .filter_map(|e| e.script.as_ref().filter(|s| s.path == path).map(|s| (e.id, s.props.keys().cloned().collect())))
            .collect();
        let input = super::InputState::default();
        let mut changed = 0;
        let mut stopped = vec![];
        for (id, set) in with_it {
            let Some(mut running) = self.instances.remove(&id) else {
                stopped.push(id);
                continue;
            };
            let name = script.name.clone();
            let result = {
                let mut host = self.host(scene, &input, 0.0, logs, id, &name);
                // (what the Inspector says is not for the script to change)
                running.inst.reload(script.clone(), &mut host, |field| set.iter().any(|s| s == field))
            };
            match result {
                Ok(()) => {
                    running.name = name;
                    self.put_breakpoints(&mut running);
                    changed += 1;
                }
                Err(e) => log(logs, LogLevel::Error, format!("{path}: {e}")),
            }
            self.instances.insert(id, running);
        }
        self.create_instances(scene, &stopped, logs);
        stopped.retain(|id| self.instances.contains_key(id));
        changed += stopped.len();
        for id in stopped {
            self.dispatch(scene, &input, 0.0, logs, id, "start", &[]);
        }
        log(
            logs,
            LogLevel::Info,
            tr!("{path}: new version in the game (objects: {changed})", "{path}: versão nova no jogo (objetos: {changed})"),
        );
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::scene::{PropValue, ScriptRef, Shape};
    use cryo_lang::Value;
    use glam::Vec3;

    /// A small project being played: each script of `on` has an object with its name.
    struct Play {
        dir: std::path::PathBuf,
        scene: Scene,
        rt: Runtime,
        logs: Vec<LogLine>,
    }

    impl Play {
        fn new(name: &str, files: &[(&str, &str)], on: &[&str]) -> Play {
            let dir = std::env::temp_dir().join(format!("cryo_live_{name}_{}", std::process::id()));
            let _ = std::fs::remove_dir_all(&dir);
            std::fs::create_dir_all(dir.join("scripts")).unwrap();
            for (file, text) in files {
                std::fs::write(dir.join(file), text).unwrap();
            }
            let mut scene = Scene::empty();
            for file in on {
                let id = scene.add_mesh(Shape::Cube);
                let e = scene.get_mut(id).unwrap();
                e.name = file.trim_end_matches(".cryo").into();
                e.script = Some(ScriptRef { path: format!("scripts/{file}"), props: Default::default() });
            }
            let mut logs = vec![];
            let rt = Runtime::start(&mut scene, &dir, &mut logs);
            Play { dir, scene, rt, logs }
        }

        fn frame(&mut self) {
            self.rt.update(&mut self.scene, &Default::default(), 0.1, &mut self.logs);
        }

        fn write(&mut self, file: &str, text: &str) {
            std::fs::write(self.dir.join(file), text).unwrap();
            self.rt.script_saved(file);
            self.rt.reload_scripts(&mut self.scene, &mut self.logs);
        }

        fn id(&self, name: &str) -> u64 {
            self.scene.find_by_name(name).unwrap_or_else(|| panic!("no {name}"))
        }

        /// What was written in the Console since the last time.
        fn said(&mut self) -> Vec<String> {
            self.logs.drain(..).map(|l| l.text).collect()
        }

        fn field(&self, name: &str, field: &str) -> String {
            self.rt.instances[&self.id(name)].inst.field(field).unwrap().to_string()
        }
    }

    impl Drop for Play {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.dir);
        }
    }

    #[test]
    fn a_saved_script_goes_on_with_its_values() {
        let v = |speed: u32, step: u32| format!("script A {{\n prop speed = {speed}\n var n = 0\n on update(dt) {{ n += {step} }}\n on start() {{ log(\"start\") }}\n}}");
        let mut p = Play::new("reload", &[("scripts/A.cryo", &v(1, 1))], &["A.cryo"]);
        let twin = p.scene.add_mesh(Shape::Cube);
        let props = [("speed".to_string(), PropValue::Num(9.0))].into();
        p.scene.get_mut(twin).unwrap().script = Some(ScriptRef { path: "scripts/A.cryo".into(), props });
        p.scene.get_mut(twin).unwrap().name = "Twin".into();
        p.rt.create_instances(&mut p.scene, &[twin], &mut p.logs);
        p.frame();
        p.frame();
        assert_eq!(p.said(), ["[A] start"]);
        assert_eq!(p.field("A", "n"), "2");
        // nothing changed: nothing to do
        p.rt.reload_scripts(&mut p.scene, &mut p.logs);
        assert!(p.said().is_empty());
        p.write("scripts/A.cryo", &v(5, 10));
        assert_eq!(p.said(), ["scripts/A.cryo: new version in the game (objects: 2)"], "`start` does not run again");
        p.frame();
        assert_eq!((p.field("A", "n"), p.field("A", "speed")), ("12".into(), "5".into()));
        assert_eq!(p.field("Twin", "speed"), "9", "set in the Inspector");
        // written by another program: seen by the time of the file
        std::thread::sleep(std::time::Duration::from_millis(20));
        std::fs::write(p.dir.join("scripts/A.cryo"), v(6, 0)).unwrap();
        p.rt.reload_scripts(&mut p.scene, &mut p.logs);
        assert_eq!(p.field("A", "speed"), "6");
    }

    #[test]
    fn a_mistake_saved_during_the_game_does_not_stop_it() {
        let good = "script A {\n var n = 0\n on update(dt) { n += 1 }\n}";
        let mut p = Play::new("mistake", &[("scripts/A.cryo", good)], &["A.cryo"]);
        p.write("scripts/A.cryo", "script A {\n var n = \n}");
        let said = p.said();
        assert!(said.len() == 1 && said[0].contains("line 3") && said[0].contains("goes on with the version it had"), "{said:?}");
        p.rt.reload_scripts(&mut p.scene, &mut p.logs);
        assert!(p.said().is_empty(), "told once");
        p.frame();
        assert_eq!(p.field("A", "n"), "1");
        // a script that stopped by an error begins again when it is fixed
        p.write("scripts/A.cryo", "script A {\n var n = 0\n on update(dt) { n += nil }\n}");
        p.said();
        p.frame();
        let said = p.said();
        assert!(said[0].contains("error in `update`") && said[0].contains("line 3"), "{said:?}");
        assert!(p.rt.instances.is_empty());
        p.write("scripts/A.cryo", "script A {\n var n = 100\n on start() { log(\"again\") }\n on update(dt) { n += 1 }\n}");
        assert_eq!(p.said(), ["[A] again", "scripts/A.cryo: new version in the game (objects: 1)"]);
        p.frame();
        assert_eq!(p.field("A", "n"), "101");
    }

    #[test]
    fn scripts_share_a_file_and_follow_it() {
        let util = |n: u32| format!("script Util {{ fn step() {{ return {n} }} }}");
        let uses = |x: &str| format!("use \"scripts/util.cryo\"\nscript {x} {{\n var n = 0\n on update(dt) {{ n += step() }}\n}}");
        let mut p = Play::new("use", &[("scripts/util.cryo", &util(1)), ("scripts/A.cryo", &uses("A")), ("scripts/B.cryo", &uses("B"))], &["A.cryo", "B.cryo"]);
        assert!(p.said().is_empty());
        p.frame();
        p.write("scripts/util.cryo", &util(10));
        assert_eq!(p.said().len(), 2, "both scripts that use it changed");
        p.frame();
        assert_eq!((p.field("A", "n"), p.field("B", "n")), ("11".into(), "11".into()));
        // the file goes missing for a moment (a program that saves in two steps): nothing happens
        std::fs::remove_file(p.dir.join("scripts/util.cryo")).unwrap();
        p.rt.reload_scripts(&mut p.scene, &mut p.logs);
        assert!(p.said().is_empty());
        // a mistake in it says where it is
        p.write("scripts/util.cryo", "script Util {\n fn step() {\n}");
        let said = p.said();
        assert!(said[0].starts_with("scripts/A.cryo: scripts/util.cryo, line 3: "), "{said:?}");
    }

    #[test]
    fn breakpoints_with_conditions_and_in_used_files() {
        let util = "script Util {\n fn half(x) {\n  return x / 2\n }\n}";
        let a = "use \"scripts/util.cryo\"\nscript A {\n var life = 10\n on update(dt) {\n  life -= 1\n  let h = half(life)\n }\n}";
        let mut p = Play::new("stops", &[("scripts/util.cryo", util), ("scripts/A.cryo", a)], &["A.cryo"]);
        let set = |file: &str, line: usize, when: &str| -> Breakpoints { [(file.to_string(), [(line, when.to_string())].into())].into() };
        p.rt.set_breakpoints(&set("scripts/A.cryo", 6, "life < 8"));
        p.frame();
        p.frame();
        assert!(p.rt.debug_hit.is_none(), "9 and 8 are not less than 8");
        p.frame();
        let hit = p.rt.debug_hit.clone().unwrap();
        assert_eq!(hit.place(0), Some(("scripts/A.cryo", 6)));
        assert_eq!(hit.place(1), Some(("scripts/util.cryo", 3)));
        assert_eq!(hit.note, None);
        p.rt.debug_continue();
        // in the shared file: the game stops for whoever runs it
        p.rt.set_breakpoints(&set("scripts/util.cryo", 3, "x == 6"));
        p.frame();
        assert!(p.rt.debug_hit.is_some(), "life is 6 now");
        assert_eq!(p.rt.debug_hit.as_ref().unwrap().place(0), Some(("scripts/util.cryo", 3)));
        p.rt.debug_continue();
        // a condition that makes no sense stops and says so
        p.rt.set_breakpoints(&set("scripts/A.cryo", 6, "lfe < 8"));
        p.frame();
        let hit = p.rt.debug_hit.clone().unwrap();
        assert!(hit.note.as_deref().unwrap().contains("lfe"), "{:?}", hit.note);
        p.rt.debug_continue();
        // they are still there after a new version, and in objects that appear later
        p.rt.set_breakpoints(&set("scripts/A.cryo", 5, ""));
        p.write("scripts/A.cryo", &a.replace("life -= 1", "life -= 2"));
        p.frame();
        assert!(p.rt.debug_hit.is_some());
        p.rt.set_breakpoints(&Default::default());
        p.rt.debug_continue();
        p.frame();
        assert!(p.rt.debug_hit.is_none());
    }

    #[test]
    fn on_destroy_runs_once_before_the_object_goes() {
        let a = "script A {\n on destroy() {\n  log(self.name, \"at\", self.position.x, self.exists())\n  let other = scene.find(\"B\")\n  if other != nil { other.destroy() }\n  self.destroy()\n  emit(\"gone\", self.name)\n  let left = scene.spawn(\"sphere\", self.world_position)\n  left.name = \"Loot\"\n }\n}";
        let b = "script B {\n on destroy() {\n  log(\"B too\", scene.find(\"A\"))\n  self.destroy()\n }\n on gone(who) { log(\"never\") }\n}";
        let c = "script C {\n on gone(who) { log(\"gone:\", who) }\n on go() { scene.find(\"Box\").destroy() }\n}";
        let mut p = Play::new("destroy", &[("scripts/A.cryo", a), ("scripts/B.cryo", b), ("scripts/C.cryo", c)], &["A.cryo", "B.cryo", "C.cryo"]);
        // A is inside a box that is destroyed
        let boxed = p.scene.add_mesh(Shape::Cube);
        p.scene.get_mut(boxed).unwrap().name = "Box".into();
        let (a, c) = (p.id("A"), p.id("C"));
        p.scene.get_mut(a).unwrap().parent = Some(boxed);
        p.scene.get_mut(a).unwrap().position = Vec3::new(4.0, 0.0, 0.0);
        p.rt.send_for_test(c, "go", vec![]);
        p.frame();
        assert_eq!(p.said(), ["[A] A at 4 true", "[B] B too nil", "[C] gone: A"]);
        assert!(["Box", "A", "B"].iter().all(|n| p.scene.find_by_name(n).is_none()));
        // what it leaves behind stays, where it was
        let left = p.scene.find_by_name("Loot").unwrap();
        assert_eq!(p.scene.get(left).unwrap().position, Vec3::new(4.0, 0.0, 0.0));
        p.frame();
        assert!(p.said().is_empty());
    }

    #[test]
    fn places_and_directions_of_the_world() {
        let a = "script A {\n on where() { log(self.world_position, self.world_forward, self.position) }\n on put(p) { self.world_position = p }\n on wrong() { self.world_up = vec3(1) }\n}";
        let mut p = Play::new("world", &[("scripts/A.cryo", a)], &["A.cryo"]);
        let boxed = p.scene.add_mesh(Shape::Cube);
        let e = p.scene.get_mut(boxed).unwrap();
        (e.position, e.rotation, e.scale) = (Vec3::new(10.0, 0.0, 0.0), Vec3::new(0.0, 90.0, 0.0), Vec3::splat(2.0));
        let a = p.id("A");
        let e = p.scene.get_mut(a).unwrap();
        (e.parent, e.position) = (Some(boxed), Vec3::new(0.0, 1.0, -3.0));
        assert!(p.said()[0].contains("line 4: `world_up` can be read, not changed"), "told at the start");
        p.rt.send_for_test(a, "where", vec![]);
        p.rt.send_for_test(a, "put", vec![Value::Vec3([0.0, 5.0, 2.0])]);
        p.rt.send_for_test(a, "where", vec![]);
        p.frame();
        let said = p.said();
        // -Z of something turned 90 degrees to the left points at -X
        let place = p.scene.world_matrix(a).w_axis.truncate();
        assert!((place - Vec3::new(0.0, 5.0, 2.0)).length() < 1e-4, "{place} {said:?}");
        let world = |s: &str| -> Vec<f64> { s.split(['(', ')', ',', ' ']).filter_map(|w| w.parse().ok()).collect() };
        let first = world(&said[0]);
        assert!((first[0] - 4.0).abs() < 1e-3 && (first[1] - 2.0).abs() < 1e-3, "{said:?}");
        assert!((first[3] + 1.0).abs() < 1e-3 && first[5].abs() < 1e-3, "{said:?}");
        p.rt.send_for_test(a, "wrong", vec![]);
        p.frame();
        assert!(p.said()[0].contains("`world_up` can be read, not changed"));
    }

    #[test]
    fn errors_of_the_engine_are_told_in_the_language_of_the_editor() {
        let a = "script A {\n on a() { self.velocity = vec3(1) }\n on b() { audio.play(1) }\n on c() { scene.load(\"x\") }\n on d() { self.visible = 3 }\n}";
        let mut p = Play::new("words", &[("scripts/A.cryo", a)], &["A.cryo"]);
        let error = |p: &mut Play, event: &str| {
            let a = p.id("A");
            p.rt.send_for_test(a, event, vec![]);
            p.frame();
            p.rt.create_instances(&mut p.scene, &[a], &mut p.logs);
            p.said().pop().unwrap()
        };
        assert_eq!(error(&mut p, "a"), "[A] error in `a` (A), line 2: `velocity` needs the Physics component (add it in the Inspector): this script has stopped on this object");
        crate::i18n::set_lang(crate::i18n::Lang::Pt);
        assert_eq!(error(&mut p, "a"), "[A] erro em `a` (A), linha 2: `velocity` precisa do componente Física (adicione no Inspetor): este script parou neste objeto");
        assert!(error(&mut p, "b").contains("`audio.play` espera (file: text, how?: num|map), não (num)"));
        assert!(error(&mut p, "c").contains("não existe a cena `x`"));
        assert!(error(&mut p, "d").contains("`visible` espera `bool`, não `num`"));
    }
}
