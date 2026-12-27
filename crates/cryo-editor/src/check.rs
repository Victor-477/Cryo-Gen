//! `cryo <project> --check[=seconds]`: plays the game by itself, in a window, and says whether
//! it works: no error in the Console and something on the screen. For automatic tests: the
//! program ends with code 1 when something is wrong. The last picture stays in the project, in
//! `.cryo/check.png`.

use crate::app::{App, State};
use crate::runtime::LogLevel;
use eframe::egui;
use std::sync::atomic::{AtomicI32, Ordering};
use std::sync::OnceLock;
use std::time::Instant;

pub static SECONDS: OnceLock<f32> = OnceLock::new();
/// The code the program ends with.
pub static EXIT: AtomicI32 = AtomicI32::new(0);

/// Pictures taken, a second apart, before a black screen counts as wrong: it may be a fade.
const TRIES: u32 = 6;

pub struct Check {
    started: Instant,
    seconds: f32,
    /// Pictures asked for, and when the last one was.
    tries: u32,
    asked: f32,
}

impl Check {
    pub fn new() -> Option<Check> {
        SECONDS.get().map(|&seconds| Check { started: Instant::now(), seconds, tries: 0, asked: 0.0 })
    }
}

/// What is wrong with a picture of the screen, if something is.
pub fn problem_with(pixels: &[egui::Color32]) -> Option<String> {
    let Some(first) = pixels.first() else { return Some(tr!("no picture of the screen", "sem imagem da tela")) };
    let count = |f: &dyn Fn(&egui::Color32) -> bool| pixels.iter().filter(|p| f(p)).count() as f32 / pixels.len() as f32;
    let lit = count(&|p| p.r().max(p.g()).max(p.b()) > 16);
    if lit < 0.01 {
        return Some(tr!("the screen is black", "a tela está preta"));
    }
    let away = |a: u8, b: u8| (a as i32 - b as i32).abs() > 6;
    if count(&|p| away(p.r(), first.r()) || away(p.g(), first.g()) || away(p.b(), first.b())) < 0.01 {
        return Some(tr!("the screen has a single colour", "a tela tem uma cor só"));
    }
    None
}

fn errors(st: &State) -> Vec<String> {
    let mut out: Vec<String> = vec![];
    for l in st.logs.iter().filter(|l| l.level == LogLevel::Error) {
        if !out.contains(&l.text) {
            out.push(l.text.clone());
        }
    }
    out
}

impl App {
    pub fn check_frame(&mut self, ctx: &egui::Context) {
        let Some(c) = &mut self.check else { return };
        ctx.request_repaint();
        let t = c.started.elapsed().as_secs_f32();
        // half of the time on the main menu, when there is one, and half in the game
        if t > c.seconds * 0.5 && self.st.menu_screen.is_some() {
            self.st.close_menus();
        }
        let picture = ctx.input(|i| {
            i.raw.events.iter().find_map(|e| match e {
                egui::Event::Screenshot { image, .. } => Some(image.clone()),
                _ => None,
            })
        });
        let Some(image) = picture else {
            let c = self.check.as_mut().unwrap();
            if t > c.seconds && (c.tries == 0 || t - c.asked > 10.0) {
                (c.tries, c.asked) = (c.tries + 1, t);
                if c.tries > TRIES {
                    return self.finish_check(ctx, Some(tr!("no picture of the screen", "sem imagem da tela")));
                }
                ctx.send_viewport_cmd(egui::ViewportCommand::Screenshot(Default::default()));
            }
            return;
        };
        let file = self.st.project_dir.join(".cryo").join("check.png");
        std::fs::create_dir_all(file.parent().unwrap()).ok();
        let bytes: Vec<u8> = image.pixels.iter().flat_map(|p| [p.r(), p.g(), p.b(), 255]).collect();
        if let Some(png) = image::RgbaImage::from_raw(image.width() as u32, image.height() as u32, bytes) {
            png.save(&file).ok();
        }
        let wrong = problem_with(&image.pixels);
        let c = self.check.as_mut().unwrap();
        if wrong.is_some() && c.tries < TRIES {
            // asked again in a second
            c.asked = t - 9.0;
            return;
        }
        self.finish_check(ctx, wrong);
    }

    fn finish_check(&mut self, ctx: &egui::Context, picture: Option<String>) {
        let mut wrong = errors(&self.st);
        wrong.extend(picture);
        for l in self.st.logs.iter().filter(|l| l.level == LogLevel::Warn) {
            println!("warning: {}", l.text);
        }
        for w in &wrong {
            println!("error: {w}");
        }
        println!(
            "check of {}: {} (scene {}, {} entities, graphics: {})",
            self.st.project_dir.display(),
            if wrong.is_empty() { "ok" } else { "FAILED" },
            self.st.scene_path,
            self.st.scene.entities.len(),
            self.gpu
        );
        EXIT.store(!wrong.is_empty() as i32, Ordering::Relaxed);
        self.check = None;
        ctx.send_viewport_cmd(egui::ViewportCommand::Close);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use egui::Color32;

    #[test]
    fn a_black_or_empty_screen_is_a_problem_and_a_dark_scene_is_not() {
        assert!(problem_with(&[]).is_some());
        assert!(problem_with(&vec![Color32::from_rgb(3, 2, 6); 1000]).unwrap().contains("black"));
        assert!(problem_with(&vec![Color32::from_rgb(90, 120, 200); 1000]).unwrap().contains("single colour"));
        let mut night = vec![Color32::from_rgb(3, 2, 6); 1000];
        for (i, p) in night.iter_mut().enumerate().take(60) {
            *p = Color32::from_rgb(i as u8 * 4, 40, 30);
        }
        assert_eq!(problem_with(&night), None);
    }
}
