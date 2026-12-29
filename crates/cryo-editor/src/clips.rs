//! Clips that come in files of their own, as Mixamo gives them "without skin". A model keeps the list of
//! the files it takes clips from beside it (`Knight.fbx.clips`), and has the clips from when it is loaded:
//! for the Inspector, the Animator and the scripts they are like the ones it came with. See `retarget.rs`
//! for how they get to its bones.

use crate::app::{State, Tab};
use crate::assets::{ext_of, movers};
use crate::skel::{SkClip, Skeleton};
use eframe::egui::{self, RichText};
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::Mutex;
use std::time::SystemTime;

/// Where the files with nothing but clips go in a project.
pub const FOLDER: &str = "animations";
/// Kinds of file that clips come in.
const EXTS: [&str; 3] = ["fbx", "glb", "gltf"];

#[derive(serde::Serialize, serde::Deserialize, Default)]
#[serde(default)]
pub struct List {
    /// The format of the file (see `format.rs`).
    format: u32,
    /// The way to each file from the folder of the model.
    files: Vec<String>,
}

/// The file with the list of a model.
fn beside(model: &Path) -> PathBuf {
    let mut name = model.as_os_str().to_owned();
    name.push(".clips");
    name.into()
}

fn read(model: &Path) -> Result<List, String> {
    match std::fs::read_to_string(beside(model)) {
        Ok(text) => crate::format::read(&text, "format", crate::format::CLIPS),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(List::default()),
        Err(e) => Err(e.to_string()),
    }
}

/// The way from the folder of a file to another file. Both are told by their places in the project.
pub fn way(from: &str, to: &str) -> String {
    let here: Vec<&str> = from.split('/').rev().skip(1).collect::<Vec<_>>().into_iter().rev().collect();
    let there: Vec<&str> = to.split('/').collect();
    let same = here.iter().zip(&there[..there.len() - 1]).take_while(|(a, b)| a == b).count();
    std::iter::repeat_n("..", here.len() - same).chain(there[same..].iter().copied()).collect::<Vec<_>>().join("/")
}

/// The place in the project that such a way leads to.
pub fn follow(from: &str, way: &str) -> String {
    let mut out: Vec<&str> = from.split('/').collect();
    out.pop();
    for step in way.split('/') {
        match step {
            ".." => drop(out.pop()),
            "." | "" => {}
            step => out.push(step),
        }
    }
    out.join("/")
}

/// The files that a model of the project takes clips from, as its list has them now.
fn files_of(project: &Path, model: &str) -> Vec<String> {
    let list = read(&project.join(model)).unwrap_or_default();
    list.files.iter().map(|f| follow(model, f)).collect()
}

fn save(project: &Path, model: &str, files: &[String]) -> Result<(), String> {
    let at = beside(&project.join(model));
    if files.is_empty() {
        return if at.exists() { std::fs::remove_file(at).map_err(|e| e.to_string()) } else { Ok(()) };
    }
    let list = List { format: crate::format::current(crate::format::CLIPS), files: files.iter().map(|f| way(model, f)).collect() };
    let text = serde_json::to_string_pretty(&list).map_err(|e| e.to_string())?;
    crate::project::write_atomic(&at, text).map_err(|e| e.to_string())
}

/// A model that was brought from somewhere else brings the files of its clips along.
pub fn bring(project: &Path, from: &Path, model: &str) -> Result<(), String> {
    let dir = from.parent().unwrap_or(Path::new("."));
    let mut files = files_of(project, model);
    for way in read(from).unwrap_or_default().files {
        let src = dir.join(way);
        let Some(name) = src.file_name().map(|n| n.to_string_lossy().to_string()) else { continue };
        let file = format!("{FOLDER}/{name}");
        let to = project.join(&file);
        if !to.exists() {
            std::fs::create_dir_all(project.join(FOLDER)).map_err(|e| e.to_string())?;
            std::fs::copy(&src, to).map_err(|e| tr!("could not copy `{name}`: {e}", "não foi possível copiar `{name}`: {e}"))?;
        }
        if !files.contains(&file) {
            files.push(file);
        }
    }
    save(project, model, &files)
}

/// Whether a file has clips and nothing to show.
pub fn only_clips(file: &Path) -> bool {
    match ext_of(&file.to_string_lossy()).as_str() {
        "fbx" => crate::fbx::is_bare(file),
        "glb" | "gltf" => crate::assets::is_bare(file),
        _ => false,
    }
}

/// Whether a file of the project is one of those. They are in the folder for them, and only there they
/// are looked for: this is asked at each frame for everything in Content.
pub fn is_clip(project: &Path, rel: &str) -> bool {
    static KNOWN: Mutex<Option<HashMap<PathBuf, (SystemTime, bool)>>> = Mutex::new(None);
    if !rel.starts_with(FOLDER) || !rel[FOLDER.len()..].starts_with('/') || !EXTS.contains(&ext_of(rel).as_str()) {
        return false;
    }
    let file = project.join(rel);
    let Ok(written) = std::fs::metadata(&file).and_then(|m| m.modified()) else { return false };
    let mut known = KNOWN.lock().unwrap_or_else(|e| e.into_inner());
    let known = known.get_or_insert_default();
    match known.get(&file) {
        Some((when, bare)) if *when == written => *bare,
        _ => {
            let bare = only_clips(&file);
            known.insert(file, (written, bare));
            bare
        }
    }
}

/// The clips of a file for the body of a model.
fn fitted(file: &Path, to: &Skeleton) -> Result<Vec<SkClip>, String> {
    let from = movers(file)?;
    let mut clips = crate::retarget::clips(&from, to)?;
    match &mut clips[..] {
        // the file is what people give a name to: inside of it, it tends to be called Take 001 or mixamo.com
        [only] => only.name = file.file_stem().map_or_else(|| only.name.clone(), |s| s.to_string_lossy().to_string()),
        // (Blender puts the name of the object before the one of each clip)
        all => all.iter_mut().for_each(|c| {
            if let Some((_, name)) = c.name.split_once('|').filter(|(object, name)| !name.is_empty() && from.names.iter().any(|n| n == object)) {
                c.name = name.to_string();
            }
        }),
    }
    Ok(clips)
}

/// Gives a model that is being loaded the clips that its list asks for. `notes`: what went wrong.
pub fn add_to(sk: &mut Skeleton, model: &Path, notes: &mut Vec<String>) {
    let list = match read(model) {
        Ok(list) => list,
        Err(e) => {
            let file = beside(model);
            return notes.push(tr!("{} could not be read ({e})", "não foi possível ler {} ({e})", file.file_name().unwrap_or_default().to_string_lossy()));
        }
    };
    let dir = model.parent().unwrap_or(Path::new("."));
    for (i, file) in list.files.iter().enumerate() {
        match fitted(&dir.join(file), sk) {
            Ok(clips) => {
                for mut clip in clips {
                    let name = clip.name.clone();
                    for n in 2.. {
                        if sk.clip_index(&clip.name).is_none() {
                            break;
                        }
                        clip.name = format!("{name} {n}");
                    }
                    clip.file = Some(i);
                    sk.clips.push(clip);
                }
            }
            Err(e) => notes.push(tr!("the clips of {file} could not be used: {e}", "não foi possível usar os clipes de {file}: {e}")),
        }
    }
    sk.files = list.files;
}

/// What was asked in the rows of a model.
pub enum Ask {
    /// To pick files of the computer.
    Browse,
    Add(String),
    Remove(String),
}

/// What the rows of a model show.
pub struct Rows {
    /// The files that it takes clips from, and the names of the clips of each.
    has: Vec<(String, Vec<String>)>,
    /// The other files of the project with nothing but clips, and the ones of models.
    others: [Vec<String>; 2],
}

impl Rows {
    /// `None` for models that nothing moves.
    pub fn new(st: &mut State, model: &str) -> Option<Rows> {
        let sk = st.assets.model(model)?.skeleton.clone()?;
        let files: Vec<String> = sk.files.iter().map(|f| follow(model, f)).collect();
        let names = |i: usize| sk.clips.iter().filter(|c| c.file == Some(i)).map(|c| c.name.clone()).collect();
        let mut others = st.project_files(&EXTS);
        others.retain(|f| f != model && !files.contains(f));
        let (clips, models) = others.into_iter().partition(|f| is_clip(&st.project_dir, f));
        Some(Rows { has: files.iter().enumerate().map(|(i, f)| (f.clone(), names(i))).collect(), others: [clips, models] })
    }

    pub fn show(&self, ui: &mut egui::Ui) -> Option<Ask> {
        let mut ask = None;
        ui.horizontal(|ui| {
            ui.label(tr!("Clips of other files", "Clipes de outros arquivos")).on_hover_text(tr!(
                "A character can use the clips of any file with a body like its own: the ones that Mixamo gives \"without skin\", or the ones of another character. The bones are linked by their names. Other sizes do not matter, nor arms that rest open or lowered.",
                "Um personagem pode usar os clipes de qualquer arquivo com um corpo como o dele: os que o Mixamo dá \"without skin\" (sem a pele), ou os de outro personagem. Os ossos são ligados pelos nomes. Outros tamanhos não atrapalham, nem braços que descansam abertos ou abaixados."
            ));
            let button = ui.small_button(tr!("+ Clips…", "+ Clipes…"));
            egui::Popup::menu(&button).show(|ui| {
                ui.set_min_width(200.0);
                if ui.button(tr!("From the computer…", "Do computador…")).clicked() {
                    ask = Some(Ask::Browse);
                }
                let mut list = |ui: &mut egui::Ui, files: &[String], icon: &str| {
                    egui::ScrollArea::vertical().max_height(280.0).show(ui, |ui| {
                        for file in files {
                            if ui.button(format!("{icon} {}", short(file))).on_hover_text(file).clicked() {
                                ask = Some(Ask::Add(file.clone()));
                            }
                        }
                    });
                };
                let [clips, models] = &self.others;
                if !models.is_empty() {
                    ui.menu_button(tr!("From another model of the project", "De outro modelo do projeto"), |ui| list(ui, models, "◆"));
                }
                if !clips.is_empty() {
                    ui.separator();
                    list(ui, clips, ICON);
                }
            });
        });
        for (file, clips) in &self.has {
            ui.horizontal(|ui| {
                if ui.small_button("✖").on_hover_text(tr!("Take its clips from the character", "Tirar os clipes dele do personagem")).clicked() {
                    ask = Some(Ask::Remove(file.clone()));
                }
                let name = RichText::new(format!("{ICON} {}", short(file)));
                let (name, tip) = if clips.is_empty() {
                    (name.color(egui::Color32::from_rgb(240, 110, 110)), tr!("{file}\nIt could not be used: the Console says why", "{file}\nNão foi possível usar: o Console diz por quê"))
                } else {
                    (name.weak(), format!("{file}\n{}", clips.join(", ")))
                };
                ui.add(egui::Label::new(name).truncate()).on_hover_text(tip);
            });
        }
        ask
    }
}

fn short(file: &str) -> &str {
    file.rsplit('/').next().unwrap_or(file)
}

/// What files of clips look like in Content.
pub const ICON: &str = "🏃";

impl State {
    /// The object with a model that moves which is this one, or is in it, or has it (as a sword in a hand).
    pub fn character(&mut self, id: u64) -> Option<(u64, String)> {
        let over = std::iter::successors(self.scene.get(id)?.parent, |p| self.scene.get(*p)?.parent).collect::<Vec<_>>();
        self.scene.subtree(id).into_iter().chain(over).find_map(|id| {
            let model = self.scene.get(id)?.mesh.as_ref()?.model.clone()?;
            let moves = self.assets.model(&model)?.skeleton.is_some();
            moves.then_some((id, model))
        })
    }

    /// Answers what was asked in the rows of a model.
    pub fn answer_clips(&mut self, id: u64, model: &str, ask: Ask) {
        if !self.stopped() {
            return;
        }
        match ask {
            Ask::Browse => {
                let picked = rfd::FileDialog::new()
                    .set_title(tr!("Clips for the character", "Clipes para o personagem"))
                    .add_filter(tr!("Animations (.fbx, .glb, .gltf)", "Animações (.fbx, .glb, .gltf)"), &EXTS)
                    .pick_files();
                let mut files = vec![];
                for file in picked.unwrap_or_default() {
                    match crate::project::import_to(&self.project_dir, &file, FOLDER) {
                        Ok(rel) => files.push(rel),
                        Err(e) => self.error(tr!("Import: {e}", "Importação: {e}")),
                    }
                }
                self.give_clips(id, model, &files);
            }
            Ask::Add(file) => self.give_clips(id, model, &[file]),
            Ask::Remove(file) => {
                let mut files = files_of(&self.project_dir, model);
                files.retain(|f| *f != file);
                match save(&self.project_dir, model, &files) {
                    Ok(()) => self.assets.invalidate(model),
                    Err(e) => self.error(e),
                }
            }
        }
    }

    fn stopped(&mut self) -> bool {
        if self.playing() {
            self.info(tr!("Stop the game before changing a character.", "Pare o jogo antes de mudar um personagem."));
        }
        !self.playing()
    }

    /// Lets a character use the clips of these files of the project, and shows it doing the first one.
    fn give_clips(&mut self, id: u64, model: &str, new: &[String]) {
        let Some(sk) = self.assets.model(model).and_then(|m| m.skeleton.clone()) else { return };
        let (mut files, before) = (files_of(&self.project_dir, model), sk.files.len());
        for file in new {
            self.assets.invalidate(file);
            // one that is of no use does not get to the list
            match fitted(&self.project_dir.join(file), &sk) {
                Ok(_) if files.contains(file) => {}
                Ok(_) => files.push(file.clone()),
                Err(e) => {
                    self.error(format!("{file}: {e}"));
                    self.focus_tab = Some(Tab::Console);
                }
            }
        }
        if files.len() > before {
            if let Err(e) = save(&self.project_dir, model, &files) {
                return self.error(e);
            }
        }
        self.assets.invalidate(model);
        let Some(sk) = self.assets.model(model).and_then(|m| m.skeleton.clone()) else { return };
        let of_new = |c: &&SkClip| c.file.is_some_and(|f| new.contains(&files[f]));
        let names: Vec<&str> = sk.clips.iter().filter(of_new).map(|c| c.name.as_str()).collect();
        let Some(first) = names.first() else { return };
        let who = self.scene.get(id).map(|e| e.name.clone()).unwrap_or_default();
        if let Some(m) = self.scene.get_mut(id).and_then(|e| e.mesh.as_mut()).filter(|m| m.animator.is_none()) {
            m.play_animation(first, false);
        }
        self.info(tr!("Clips for {who}: {}", "Clipes para {who}: {}", names.join(", ")));
    }

    /// Gives the clips of files of the project to the selected character, or to the only one of the scene
    /// that they fit.
    pub fn use_clips(&mut self, files: &[String]) {
        let Some(file) = files.first().filter(|_| self.stopped()) else { return };
        if let Some((id, model)) = self.selected.and_then(|id| self.character(id)) {
            self.selected = Some(id);
            return self.give_clips(id, &model, files);
        }
        let ids: Vec<u64> = self.scene.entities.iter().map(|e| e.id).collect();
        let mut all: Vec<(u64, String)> = ids.into_iter().filter_map(|id| self.character(id)).collect();
        all.sort_by(|a, b| a.1.cmp(&b.1));
        all.dedup_by(|a, b| a.1 == b.1);
        let from = movers(&self.project_dir.join(file));
        all.retain(|(_, model)| {
            let to = self.assets.model(model).and_then(|m| m.skeleton.clone());
            to.zip(from.as_ref().ok()).is_some_and(|(to, from)| crate::retarget::clips(from, &to).is_ok())
        });
        if let [(id, model)] = &all[..] {
            self.selected = Some(*id);
            self.give_clips(*id, model, files);
        } else {
            self.info(tr!(
                "{file} has animation clips. To use them, select a character and double-click the file in Content, or drag it onto the character in the Scene.",
                "{file} tem clipes de animação. Para usá-los, selecione um personagem e dê um duplo clique no arquivo em Conteúdo, ou arraste-o para cima do personagem na Cena."
            ));
        }
    }

    /// Gives the clips of a file to the character that it was dropped on.
    pub fn drop_clips(&mut self, file: &str, on: Option<u64>) {
        match on.and_then(|id| self.character(id)) {
            Some((id, model)) => {
                self.selected = Some(id);
                self.give_clips(id, &model, &[file.to_string()]);
            }
            None => self.info(tr!("Drop it on a character.", "Solte sobre um personagem.")),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::fbx::tests::{bar_fbx, bare_fbx};

    fn project(name: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("cryo_clips_{name}_{}", std::process::id()));
        std::fs::remove_dir_all(&dir).ok();
        for (file, text) in [("models/Bar.fbx", bar_fbx()), ("animations/Bend it.fbx", bare_fbx())] {
            std::fs::create_dir_all(dir.join(file).parent().unwrap()).unwrap();
            std::fs::write(dir.join(file), text).unwrap();
        }
        dir
    }

    #[test]
    fn ways_from_one_file_to_another() {
        for (from, to, there) in [
            ("models/Knight.fbx", "animations/Walk.fbx", "../animations/Walk.fbx"),
            ("models/people/Knight.fbx", "models/Walk.fbx", "../Walk.fbx"),
            ("models/Knight.fbx", "models/Other.fbx", "Other.fbx"),
            ("Knight.fbx", "animations/more/Walk.fbx", "animations/more/Walk.fbx"),
            ("a/b/Knight.fbx", "a/c/Walk.fbx", "../c/Walk.fbx"),
            ("a/a/Knight.fbx", "a/Walk.fbx", "../Walk.fbx"),
        ] {
            assert_eq!(way(from, to), there);
            assert_eq!(follow(from, there), to);
        }
        assert_eq!(follow("Knight.fbx", "../../out.fbx"), "out.fbx", "never out of the project");
    }

    #[test]
    fn a_model_has_the_clips_of_the_files_of_its_list() {
        let dir = project("list");
        let at = |file: &str| dir.join(file);
        // a file with several clips, named as Blender does, and one that is not there
        let sec = "AnimationStack: 6000, \"AnimStack::Wave\", \"\" {\n";
        let (before, rest) = bare_fbx().split_once(sec).map(|(a, b)| (a.to_string(), b.to_string())).unwrap();
        let (stack, curves) = rest.split_once("\tAnimationCurveNode: 6002").unwrap();
        let second = format!("AnimationStack: 6500, \"AnimStack::Tip|Still\", \"\" {{\n{}", stack.replace("6001", "6501"));
        let two = format!("{before}{}{stack}\t{second}\tAnimationCurveNode: 6002{curves}", sec.replace("::Wave", "::Root|Wave"))
            .replace("C: \"OO\",6002,6001", "C: \"OO\",6002,6001\n\tC: \"OO\",6501,6500\n\tC: \"OO\",6002,6501");
        std::fs::write(at("animations/Two.fbx"), two).unwrap();
        let files = ["animations/Bend it.fbx", "animations/Two.fbx", "animations/Gone.fbx", "models/Bar.fbx"].map(str::to_string);
        save(&dir, "models/Bar.fbx", &files).unwrap();
        assert_eq!(files_of(&dir, "models/Bar.fbx"), files);

        let model = crate::assets::load_model(&at("models/Bar.fbx")).unwrap();
        let sk = model.skeleton.unwrap();
        let clips: Vec<(&str, Option<usize>)> = sk.clips.iter().map(|c| (c.name.as_str(), c.file)).collect();
        // (its own, the name of the file, the ones of two without the object, and one that repeats a name)
        assert_eq!(clips, [("Wave", None), ("Bend it", Some(0)), ("Wave 2", Some(1)), ("Still", Some(1)), ("Bar", Some(3))]);
        assert_eq!(model.notes.len(), 1, "{:?}", model.notes);
        assert!(model.notes[0].contains("../animations/Gone.fbx"), "{:?}", model.notes);
        // the new ones move it like its own does
        let tip = sk.node("Tip").unwrap();
        for clip in [0, 1, 2, 4] {
            let turned = sk.globals(&sk.locals(Some(clip), 1.0))[tip].to_scale_rotation_translation().1;
            assert!(turned.angle_between(glam::Quat::from_rotation_z(std::f32::consts::FRAC_PI_2)) < 0.01, "{clip}: {turned}");
        }

        save(&dir, "models/Bar.fbx", &[]).unwrap();
        assert!(!at("models/Bar.fbx.clips").exists(), "no list without files");
        // a list that no one can read, and one of an engine that is not out yet
        for text in ["{", "{\"format\": 99, \"files\": []}"] {
            std::fs::write(at("models/Bar.fbx.clips"), text).unwrap();
            let model = crate::assets::load_model(&at("models/Bar.fbx")).unwrap();
            assert!(model.notes.len() == 1 && model.notes[0].contains("Bar.fbx.clips"), "{:?}", model.notes);
            assert_eq!(model.skeleton.unwrap().clips.len(), 1);
        }
        std::fs::remove_dir_all(&dir).ok();
    }

    #[test]
    fn a_character_brought_from_another_project_brings_its_clips() {
        let (from, to) = (project("from"), project("to"));
        std::fs::remove_dir_all(to.join("animations")).unwrap();
        std::fs::remove_dir_all(to.join("models")).unwrap();
        // (two that take clips from each other)
        std::fs::copy(from.join("models/Bar.fbx"), from.join("models/Other.fbx")).unwrap();
        save(&from, "models/Bar.fbx", &["animations/Bend it.fbx".into(), "models/Other.fbx".into()]).unwrap();
        save(&from, "models/Other.fbx", &["models/Bar.fbx".into()]).unwrap();
        for _ in 0..2 {
            assert_eq!(crate::project::import_file(&to, &from.join("models/Bar.fbx")).unwrap(), "models/Bar.fbx");
            assert_eq!(files_of(&to, "models/Bar.fbx"), ["animations/Bend it.fbx", "animations/Other.fbx"]);
        }
        let model = crate::assets::load_model(&to.join("models/Bar.fbx")).unwrap();
        assert_eq!((model.skeleton.unwrap().clips.len(), model.notes.len()), (3, 0));
        for dir in [from, to] {
            std::fs::remove_dir_all(dir).ok();
        }
    }

    #[test]
    fn files_of_clips_are_told_by_what_is_in_them() {
        let dir = project("told");
        std::fs::copy(dir.join("models/Bar.fbx"), dir.join("animations/With skin.fbx")).unwrap();
        std::fs::copy(dir.join("animations/Bend it.fbx"), dir.join("models/Bend.fbx")).unwrap();
        assert!(is_clip(&dir, "animations/Bend it.fbx") && !is_clip(&dir, "animations/With skin.fbx"));
        assert!(!is_clip(&dir, "models/Bend.fbx") && !is_clip(&dir, "animations/No.fbx") && !is_clip(&dir, "animations"));
        assert!(only_clips(&dir.join("models/Bend.fbx")));
        // one that changed is looked at again
        std::fs::copy(dir.join("models/Bar.fbx"), dir.join("animations/Bend it.fbx")).unwrap();
        let later = SystemTime::now() + std::time::Duration::from_secs(5);
        std::fs::File::options().write(true).open(dir.join("animations/Bend it.fbx")).unwrap().set_modified(later).unwrap();
        assert!(!is_clip(&dir, "animations/Bend it.fbx"));
        std::fs::remove_dir_all(&dir).ok();
    }
}
