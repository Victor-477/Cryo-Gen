//! Decals in the editor: making them, putting them on surfaces, choosing how they look, and finding
//! them under the pointer.

use crate::app::{State, Tab};
use crate::assets::Assets;
use crate::decal::{self, Decal};
use crate::panels::{color_edit, row};
use eframe::egui::{self, Align2, Color32, FontId, Key, PointerButton, RichText};
use glam::{Mat4, Vec2, Vec3};

/// A decal that follows the pointer until a click leaves it.
pub struct Placing {
    id: u64,
    /// Where it was, and how it was turned. A new one was nowhere.
    before: Option<(Vec3, Vec3)>,
}

/// Whether a picture is the relief of another one.
fn is_relief(file: &str) -> bool {
    file.rsplit_once('.').is_some_and(|(stem, _)| stem.ends_with("_n"))
}

/// What a decal is called in the lists.
fn picture_name(picture: &str) -> String {
    if picture.is_empty() {
        return tr!("(only a colour)", "(só uma cor)");
    }
    decal::ready_name(picture.rsplit('/').next().unwrap_or(picture))
}

/// The pictures that a decal may have, to choose one.
pub fn picture_menu(ui: &mut egui::Ui, images: &[String], now: Option<&str>) -> Option<String> {
    let mut chosen = None;
    let mut entry = |ui: &mut egui::Ui, picture: &str, name: String| {
        if ui.selectable_label(now == Some(picture), name).clicked() {
            chosen = Some(picture.to_string());
        }
    };
    decal::READY.iter().for_each(|p| entry(ui, p, picture_name(p)));
    entry(ui, "", picture_name(""));
    ui.separator();
    images.iter().filter(|f| !is_relief(f)).for_each(|f| entry(ui, f, f.clone()));
    chosen
}

/// The width and the height of a picture whose longest side has this size.
fn sides(assets: &mut Assets, picture: &str, longest: f32) -> Vec2 {
    let size = assets.decal(picture).0.map_or(Vec2::ONE, |t| Vec2::new(t.width as f32, t.height as f32));
    size / size.max_element().max(1.0) * longest
}

/// Makes a decal as wide and as tall as its picture asks, with its longest side as it is.
pub fn keep_shape(assets: &mut Assets, picture: &str, scale: &mut Vec3) {
    *scale = sides(assets, picture, scale.x.abs().max(scale.y.abs())).extend(scale.z);
}

/// The decal of the Inspector. Returns whether it is to be placed with the pointer.
pub fn inspector(ui: &mut egui::Ui, d: &mut Decal, images: &[String]) -> bool {
    row(ui, tr!("Picture", "Imagem"), |ui| {
        egui::ComboBox::from_id_salt("decal_picture").selected_text(picture_name(&d.picture)).show_ui(ui, |ui| {
            if let Some(picture) = picture_menu(ui, images, Some(&d.picture)) {
                *d = Decal { opacity: d.opacity, glow: d.glow, ..decal::with_picture(&picture).0 };
            }
        });
    });
    row(ui, tr!("Colour", "Cor"), |ui| color_edit(ui, &mut d.color));
    row(ui, tr!("Opacity", "Opacidade"), |ui| ui.add(egui::Slider::new(&mut d.opacity, 0.0..=1.0)));
    row(ui, tr!("Shininess", "Brilho"), |ui| ui.add(egui::Slider::new(&mut d.shininess, 0.0..=1.0))).on_hover_text(tr!("From dull, like dirt, to wet, like a puddle", "De fosco, como sujeira, a molhado, como uma poça"));
    row(ui, tr!("Glow", "Luz própria"), |ui| ui.add(egui::Slider::new(&mut d.glow, 0.0..=8.0)));
    let place = ui.button(tr!("Place on a surface", "Colocar em uma superfície")).on_hover_text(tr!("It follows the pointer in the Scene until you click", "Ele segue o ponteiro na Cena até você clicar")).clicked();
    ui.label(RichText::new(tr!(
        "Its Scale is the size of the picture; the last number (Z) is how deep it reaches, along its forward. Scripts leave marks like it: fx.mark(\"hole\", hit)",
        "A Escala é o tamanho da imagem; o último número (Z) é até que profundidade ela chega, na direção da frente dele. Scripts deixam marcas assim: fx.mark(\"hole\", hit)"
    )).weak().small());
    place
}

impl State {
    /// A new decal, on the surface in the middle of the view. From there it follows the pointer.
    pub fn add_decal(&mut self, picture: &str) {
        let id = self.new_decal(picture);
        self.place_new(id);
        let ahead = self.cam.forward();
        // (without perspective the camera may be past what it shows)
        let from = self.cam.pos - ahead * if self.cam.ortho { 1000.0 } else { 0.0 };
        self.put_decal(id, from, ahead);
        self.follow_pointer(Placing { id, before: None });
    }

    /// A picture dragged onto the Scene, left as a decal where the pointer is.
    pub fn drop_decal(&mut self, picture: &str, from: Vec3, toward: Vec3) {
        if decal::surface(&self.scene, &mut self.assets, from, toward).is_none() {
            return self.info(tr!("There is nothing there to put a decal on.", "Não há nada ali para receber um decalque."));
        }
        let id = self.new_decal(picture);
        self.put_decal(id, from, toward);
        self.selected = Some(id);
    }

    fn new_decal(&mut self, picture: &str) -> u64 {
        let (look, size) = decal::with_picture(picture);
        let name = if picture.is_empty() { tr!("Decal", "Decalque") } else { picture_name(picture) };
        let id = self.scene.add_empty(name.rsplit_once('.').map_or(&name, |(stem, _)| stem));
        let e = self.scene.get_mut(id).unwrap();
        e.scale = sides(&mut self.assets, picture, size).extend(decal::depth(size));
        e.decal = Some(look);
        id
    }

    /// The decal will go wherever the pointer is in the Scene, until a click.
    pub fn start_placing(&mut self, id: u64) {
        let before = self.scene.get(id).map(|e| (e.position, e.rotation));
        self.follow_pointer(Placing { id, before });
    }

    fn follow_pointer(&mut self, placing: Placing) {
        self.selected = Some(placing.id);
        self.placing = Some(placing);
        self.focus_tab = Some(Tab::Scene);
    }

    /// Puts a decal on the surface that a ray meets, turned to it. Returns whether there is one.
    fn put_decal(&mut self, id: u64, from: Vec3, toward: Vec3) -> bool {
        let Some((_, away, normal)) = decal::surface(&self.scene, &mut self.assets, from, toward) else { return false };
        // upright on walls; on the ground, its top is the farthest side from who looks
        let up = if normal.y.abs() < 0.8 { Vec3::Y } else { self.cam.rotation() * Vec3::Y };
        let (_, turn, at) = decal::on_surface(from + toward * away, normal, up, Vec3::ONE, 0.0).to_scale_rotation_translation();
        self.scene.set_world_pose(id, at, turn);
        true
    }

    /// While a decal is being placed: it goes where the pointer is, a click leaves it there (with
    /// Shift, another one like it goes on), and Esc puts it back, or takes a new one away. `ray`:
    /// from the camera through the pointer, if it is over what the Scene shows.
    pub fn place_decal(&mut self, resp: &egui::Response, ray: Option<(Vec3, Vec3)>) {
        let Some(Placing { id, before }) = self.placing.take() else { return };
        if self.playing() || self.selected != Some(id) || self.scene.get(id).is_none_or(|e| e.decal.is_none()) {
            return;
        }
        if resp.ctx.input(|i| i.key_pressed(Key::Escape)) {
            match (before, self.scene.get_mut(id)) {
                (Some(before), Some(e)) => (e.position, e.rotation) = before,
                _ => self.scene.remove(id),
            }
            return;
        }
        let held = crate::input::click_modifiers(&resp.ctx);
        if let Some((from, toward)) = ray {
            self.put_decal(id, from, toward);
            // (Alt and a drag turn the camera)
            if resp.clicked() || resp.drag_stopped_by(PointerButton::Primary) && !held.alt {
                if let Some(id) = held.shift.then(|| self.scene.duplicate(id)).flatten() {
                    self.follow_pointer(Placing { id, before: None });
                }
                return;
            }
        }
        self.placing = Some(Placing { id, before });
    }

    /// Says how a decal is placed, while one follows the pointer or a picture is being dragged.
    pub fn placing_hint(&self, painter: &egui::Painter, rect: egui::Rect, picture_dragged: bool) {
        let text = if self.placing.is_some() {
            tr!("Click where the decal goes   ·   Shift+click: leave several   ·   Esc: cancel", "Clique onde o decalque vai ficar   ·   Shift+clique: deixar vários   ·   Esc: cancelar")
        } else if picture_dragged {
            tr!("On an object: its texture   ·   With Shift: a decal", "Sobre um objeto: a textura dele   ·   Com Shift: um decalque")
        } else {
            return;
        };
        let text = painter.layout(text, FontId::proportional(13.0), Color32::WHITE, rect.width() - 60.0);
        let place = Align2::CENTER_TOP.anchor_size(rect.center_top() + egui::vec2(0.0, 40.0), text.size());
        painter.rect_filled(place.expand2(egui::vec2(10.0, 5.0)), 4.0, Color32::from_black_alpha(190));
        painter.galley(place.min, text, Color32::WHITE);
    }

    /// The decal that is seen along a ray, and how far away.
    pub fn decal_seen(&mut self, from: Vec3, toward: Vec3) -> Option<(f32, u64)> {
        let through = |world: Mat4| {
            let inv = crate::scene::inverse_of(world)?;
            crate::viewport::ray_box(inv.transform_point3(from), inv.transform_vector3(toward), Vec3::splat(0.5)).map(|_| inv)
        };
        // (most rays go through none, and need no more than this)
        let decals = self.scene.entities.iter().filter(|e| e.decal.is_some() && self.scene.is_visible(e.id));
        let decals: Vec<(u64, Mat4)> = decals.filter_map(|e| Some((e.id, through(self.scene.world_matrix(e.id))?))).collect();
        if decals.is_empty() {
            return None;
        }
        let (_, away, _) = decal::surface(&self.scene, &mut self.assets, from, toward)?;
        let point = from + toward * away;
        // the last ones cover the others
        let on_it = decals.iter().rev().find(|(_, inv)| inv.transform_point3(point).abs().max_element() <= 0.5);
        on_it.map(|(id, _)| (away, *id))
    }
}
