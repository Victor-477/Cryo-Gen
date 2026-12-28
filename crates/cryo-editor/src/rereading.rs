//! Pictures and models that another program changes (painted, exported again) are read again.

use crate::app::State;
use std::cell::RefCell;
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant, SystemTime};

thread_local! {
    /// The files opened by what is being loaded in this thread.
    static OPENED: RefCell<Vec<PathBuf>> = const { RefCell::new(vec![]) };
}

/// Tells that a file is being read, for whatever is being loaded.
pub fn opened(path: &Path) {
    OPENED.with_borrow_mut(|list| list.push(path.to_path_buf()));
}

/// The files something was made from, and how they were.
#[derive(Clone)]
pub struct Sources {
    files: Vec<PathBuf>,
    was: Vec<Stamp>,
    /// How they were at the last look, when that was not as before: whoever writes them may not
    /// be done.
    now: Option<Vec<Stamp>>,
}

type Stamp = Option<(SystemTime, u64)>;

fn stamps(files: &[PathBuf]) -> Vec<Stamp> {
    files.iter().map(|f| std::fs::metadata(f).ok().and_then(|m| Some((m.modified().ok()?, m.len())))).collect()
}

/// Loads something, and tells the files it was made from: `path`, and those opened meanwhile.
pub fn noting<T>(path: &Path, load: impl FnOnce() -> T) -> (T, Sources) {
    let outer = OPENED.take();
    let out = load();
    let mut files = OPENED.replace(outer);
    files.push(path.to_path_buf());
    files.sort();
    files.dedup();
    (out, Sources { was: stamps(&files), files, now: None })
}

/// What was loaded, by name, and which of it was looked at.
#[derive(Default)]
pub struct Watch {
    pub sources: HashMap<String, Sources>,
    turn: Vec<String>,
    began: Option<Instant>,
}

/// Each is looked at no more often than this: a file is only read when two looks agree.
const LOOK: Duration = Duration::from_millis(500);
/// How many are looked at in one frame.
const AT_ONCE: usize = 24;

impl Watch {
    /// Looks at some of the files, and gives the names of those that changed and are written.
    pub fn look(&mut self) -> Vec<String> {
        if self.turn.is_empty() {
            if self.began.is_some_and(|t| t.elapsed() < LOOK) {
                return vec![];
            }
            self.began = Some(Instant::now());
            // (terrains have their own way: what is in them is also changed here)
            self.turn = self.sources.keys().filter(|n| !n.ends_with(".terrain")).cloned().collect();
        }
        let some = self.turn.split_off(self.turn.len().saturating_sub(AT_ONCE));
        some.into_iter().filter(|name| {
            let Some(s) = self.sources.get_mut(name) else { return false };
            let now = stamps(&s.files);
            if now == s.was {
                s.now = None;
                return false;
            }
            // one that is gone is probably being replaced: what is loaded stays meanwhile
            let gone = now.iter().zip(&s.was).any(|(n, w)| n.is_none() && w.is_some());
            let same = s.now.as_ref() == Some(&now);
            s.now = Some(now);
            same && !gone
        }).collect()
    }
}

impl State {
    /// Shows pictures and models as they are now in their files.
    pub fn watch_files(&mut self, ctx: &eframe::egui::Context) {
        if self.playing() || self.game_only {
            return;
        }
        // also when nobody touches the editor: the other program may be beside it
        ctx.request_repaint_after(Duration::from_secs(1));
        let changed = self.assets.watch.look();
        for rel in &changed {
            self.assets.invalidate(rel);
            self.forget_picture(rel);
            self.info(tr!("It changed, and was read again: {rel}", "Mudou, e foi lido de novo: {rel}"));
        }
        if !changed.is_empty() {
            self.refresh_mesh_preview();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::AT_ONCE;
    use crate::assets::Assets;

    #[test]
    fn what_changes_on_disk_is_known_once_it_is_written() {
        let dir = std::env::temp_dir().join(format!("cryo-reread-{}", std::process::id()));
        std::fs::remove_dir_all(&dir).ok();
        std::fs::create_dir_all(&dir).unwrap();
        let paint = |name: &str, red: u8| image::RgbaImage::from_fn(16, 16, |x, y| image::Rgba([red, (x * y) as u8 & red, 90, 255])).save(dir.join(name)).unwrap();
        paint("brick.png", 16);
        paint("alone.png", 16);
        std::fs::write(dir.join("wall.obj"), "mtllib wall.mtl\nv 0 0 0\nv 1 0 0\nv 0 1 0\nvt 0 0\nusemtl a\nf 1/1 2/1 3/1\n").unwrap();
        std::fs::write(dir.join("wall.mtl"), "newmtl a\nmap_Kd brick.png\n").unwrap();
        let mut a = Assets::new(dir.clone());
        let look = |a: &mut Assets| {
            a.watch.began = None;
            let mut names = a.watch.look();
            names.sort();
            names
        };
        assert_eq!(a.model("wall.obj").unwrap().subs[0].material.texture.as_ref().unwrap().rgba[0], 16);
        assert_eq!(a.texture("alone.png").unwrap().rgba[0], 16);
        assert!(a.texture("missing.png").is_none());
        assert!(look(&mut a).is_empty() && look(&mut a).is_empty());
        // the picture a model uses counts as the model
        paint("brick.png", 32);
        assert!(look(&mut a).is_empty(), "it may still be being written");
        assert_eq!(look(&mut a), ["wall.obj"]);
        a.invalidate("wall.obj");
        assert_eq!(a.model("wall.obj").unwrap().subs[0].material.texture.as_ref().unwrap().rgba[0], 32);
        assert!(look(&mut a).is_empty() && look(&mut a).is_empty());
        // one that was missing and comes; one that goes away stays as it was
        paint("missing.png", 16);
        std::fs::remove_file(dir.join("alone.png")).unwrap();
        look(&mut a);
        assert_eq!(look(&mut a), ["missing.png"]);
        a.invalidate("missing.png");
        assert!(a.texture("missing.png").is_some() && a.texture("alone.png").is_some());
        // many are looked at a few at a time, and all in the end
        for i in 0..60 {
            paint(&format!("p{i}.png"), 16);
            a.texture(&format!("p{i}.png"));
        }
        std::fs::write(dir.join("p7.png"), b"").unwrap();
        a.watch.turn.clear();
        a.watch.began = None;
        let (mut found, mut passes, mut frames) = (vec![], 0, 0);
        while passes < 2 {
            found.extend(a.watch.look());
            frames += 1;
            if a.watch.turn.is_empty() {
                a.watch.began = None;
                passes += 1;
            }
        }
        assert_eq!(frames, 2 * a.watch.sources.len().div_ceil(AT_ONCE));
        assert_eq!(found, ["p7.png"]);
        std::fs::remove_dir_all(&dir).ok();
    }
}
