//! The UV window of Edit Mesh mode: the picture of a material with the faces lying on it, to
//! unfold them, move, turn and scale them by hand, and save the outline as a picture to paint.

use crate::app::State;
use crate::assets::TextureData;
use crate::mesh_edit::{EditMesh, MeshMaterial};
use crate::meshmode::SelectMode;
use crate::panels::num;
use eframe::egui::{self, Color32, Pos2, Rect, RichText, Stroke, StrokeKind};
use glam::Vec2;
use std::collections::{BTreeSet, HashMap};
use std::sync::Arc;

/// A corner of a face.
type Corner = (usize, usize);

/// What a click takes.
#[derive(Clone, Copy, PartialEq, Default)]
pub enum Pick {
    /// All the faces that lie together.
    #[default]
    Parts,
    Faces,
    Points,
}

#[derive(Clone, Copy, PartialEq)]
enum Hold {
    Move,
    /// A corner or side of the frame, by where it is in it (-1, 0 or 1).
    Scale(Vec2),
    Turn,
    Box,
}

struct Drag {
    how: Hold,
    start: Vec2,
    /// Where what is dragged was.
    was: Vec<(Corner, Vec2)>,
    frame: (Vec2, Vec2),
    moved: bool,
}

pub struct View {
    pub open: bool,
    pub pick: Pick,
    /// The points chosen, with `Pick::Points`.
    pub points: BTreeSet<Corner>,
    /// What is in the middle of the window, and how many pixels the picture is wide there (0 =
    /// so that all fits).
    middle: Vec2,
    zoom: f32,
    drag: Option<Drag>,
    /// What the drag did, for the person to read.
    said: String,
    /// The room between parts, in percent of the picture.
    margin: f32,
    /// How long one repeat of the picture is, in metres.
    metres: f32,
    /// How much the surface turns where "Seams at folds" cuts, in degrees.
    fold: f32,
    /// How wide the picture of the outline is.
    pixels: u32,
    /// A pattern in place of the pictures, to see how the texture lies.
    pub test: bool,
    /// The parts of the mesh as it was at a revision.
    parts: Option<(u64, Arc<Vec<Vec<usize>>>)>,
    picture: Option<(u64, egui::TextureHandle)>,
    /// Where the picture was drawn, for the tests.
    #[cfg(test)]
    pub shown: Option<(Rect, Vec2, f32)>,
}

impl Default for View {
    fn default() -> Self {
        View {
            open: false,
            pick: Pick::Parts,
            points: BTreeSet::new(),
            middle: Vec2::splat(0.5),
            zoom: 0.0,
            drag: None,
            said: String::new(),
            margin: 1.0,
            metres: 1.0,
            fold: 40.0,
            pixels: 1024,
            test: false,
            parts: None,
            picture: None,
            #[cfg(test)]
            shown: None,
        }
    }
}

impl View {
    /// Another mesh is going to be edited.
    pub fn begin(&mut self) {
        (self.points, self.drag, self.parts, self.zoom) = (BTreeSet::new(), None, None, 0.0);
        self.said.clear();
    }
}

const ORANGE: Color32 = Color32::from_rgb(255, 150, 20);
pub const SEAM: Color32 = Color32::from_rgb(240, 60, 50);
/// The name of the test pattern among the pictures.
const PATTERN: &str = "<test pattern>";

/// Squares of eight colours by eight shades, with an arrow up in each.
fn pattern() -> Arc<TextureData> {
    static MADE: std::sync::OnceLock<Arc<TextureData>> = std::sync::OnceLock::new();
    let make = || {
        const SIDE: usize = 512;
        let mut rgba = Vec::with_capacity(SIDE * SIDE * 4);
        for y in 0..SIDE {
            for x in 0..SIDE {
                let (col, row) = (x / 64, y / 64);
                let hue = egui::ecolor::Hsva::new(col as f32 / 8.0, 0.55, if (col + row) % 2 == 0 { 0.95 - row as f32 * 0.03 } else { 0.55 - row as f32 * 0.03 }, 1.0);
                let (u, v) = ((x % 64) as f32 / 64.0 - 0.5, (y % 64) as f32 / 64.0);
                let arrow = (0.2..0.45).contains(&v) && u.abs() < v - 0.2 || (0.45..0.8).contains(&v) && u.abs() < 0.08;
                let edge = x % 64 == 0 || y % 64 == 0;
                let c = if edge { [20, 20, 20, 255] } else if arrow { [250, 250, 250, 255] } else { Color32::from(hue).to_array() };
                rgba.extend(c);
            }
        }
        Arc::new(TextureData::new(SIDE as u32, SIDE as u32, rgba))
    };
    MADE.get_or_init(make).clone()
}

/// Whether a point is inside of a face lying in the picture.
fn inside(p: Vec2, face: &[Vec2]) -> bool {
    let mut odd = false;
    for i in 0..face.len() {
        let (a, b) = (face[i], face[(i + 1) % face.len()]);
        if (a.y > p.y) != (b.y > p.y) && p.x < a.x + (p.y - a.y) / (b.y - a.y) * (b.x - a.x) {
            odd = !odd;
        }
    }
    odd
}

fn turned(p: Vec2, center: Vec2, angle: f32) -> Vec2 {
    center + Vec2::from_angle(angle).rotate(p - center)
}

/// The outline of the faces as a picture: the parts white, their edges grey, their borders dark.
pub fn outline(mesh: &EditMesh, faces: &[usize], side: u32) -> image::RgbaImage {
    let mut img = image::RgbaImage::from_pixel(side, side, image::Rgba([176, 176, 184, 255]));
    let mut each = |lo: Vec2, hi: Vec2, change: &dyn Fn(Vec2) -> Option<(f32, [u8; 3])>| {
        for y in lo.y.floor() as i64..=hi.y.ceil() as i64 {
            for x in lo.x.floor() as i64..=hi.x.ceil() as i64 {
                if let Some((much, color)) = change(Vec2::new(x as f32 + 0.5, y as f32 + 0.5)) {
                    // (the picture repeats: what is outside it comes back in on the other side)
                    let at = img.get_pixel_mut(x.rem_euclid(side as i64) as u32, y.rem_euclid(side as i64) as u32);
                    for k in 0..3 {
                        at.0[k] = (at.0[k] as f32 + (color[k] as f32 - at.0[k] as f32) * much.clamp(0.0, 1.0)).round() as u8;
                    }
                }
            }
        }
    };
    let flat: Vec<Vec<Vec2>> = faces.iter().map(|f| mesh.uv_of(*f).into_iter().map(|p| p * side as f32).collect()).collect();
    for face in &flat {
        let (lo, hi) = face.iter().fold((Vec2::INFINITY, Vec2::NEG_INFINITY), |(lo, hi), p| (lo.min(*p), hi.max(*p)));
        each(lo, hi, &|p| inside(p, face).then_some((1.0, [255, 255, 255])));
    }
    // each edge once, those inside of a part first
    let shown: BTreeSet<usize> = faces.iter().copied().collect();
    let joined = mesh.uv_joined(&shown);
    let size = side as f32 / 1024.0;
    for border in [false, true] {
        for (f, face) in faces.iter().zip(&flat) {
            for i in 0..face.len() {
                if joined.contains(&(*f, i)) == border {
                    continue;
                }
                let (a, b) = (face[i], face[(i + 1) % face.len()]);
                let (wide, color) = if border { (1.6 * size, [40, 40, 48]) } else { (0.8 * size, [150, 160, 180]) };
                let room = Vec2::splat(wide + 1.0);
                each(a.min(b) - room, a.max(b) + room, &|p| {
                    let t = ((p - a).dot(b - a) / (b - a).length_squared().max(1e-9)).clamp(0.0, 1.0);
                    let much = wide + 0.5 - p.distance(a.lerp(b, t));
                    (much > 0.0).then_some((much, color))
                });
            }
        }
    }
    img
}

impl EditMesh {
    /// The sides of the faces where the picture goes on into another of them.
    pub fn uv_joined(&self, faces: &BTreeSet<usize>) -> BTreeSet<Corner> {
        let mut out = BTreeSet::new();
        for (e, list) in self.edge_faces() {
            for a in &list {
                if faces.contains(a) && list.iter().any(|b| a != b && faces.contains(b) && self.uv_goes_on(e, *a, *b)) {
                    let face = &self.faces[*a];
                    out.extend((0..face.len()).filter(|i| {
                        let (v, w) = (face[*i], face[(i + 1) % face.len()]);
                        (v.min(w), v.max(w)) == e
                    }).map(|i| (*a, i)));
                }
            }
        }
        out
    }

    fn set_corners(&mut self, corners: impl IntoIterator<Item = (Corner, Vec2)>) {
        self.sync();
        for ((f, c), p) in corners {
            if self.face_uv[f].is_none() {
                self.face_uv[f] = Some(self.uv_of(f).into_iter().map(|p| p.to_array()).collect());
            }
            if let Some(uv) = &mut self.face_uv[f] {
                uv[c] = p.to_array();
            }
        }
    }

    /// The mesh with the test pattern in place of its pictures.
    fn with_pattern(&self) -> EditMesh {
        let mut m = self.clone();
        if m.materials.is_empty() {
            m.materials.push(MeshMaterial::default());
        }
        for mat in &mut m.materials {
            (mat.texture, mat.color) = (PATTERN.into(), [1.0; 3]);
        }
        m
    }
}

impl State {
    /// The mesh being edited as a model to draw, with the test pattern when it is on.
    pub fn mesh_preview(&mut self, mesh: &EditMesh) -> crate::assets::ModelData {
        let assets = &mut self.assets;
        let id = crate::assets::next_id();
        if self.uv.open && self.uv.test {
            return mesh.with_pattern().to_model_with(id, &mut |_| Some(pattern()));
        }
        mesh.to_model_with(id, &mut |rel| assets.texture(rel))
    }

    /// The material whose picture shows: of the chosen faces, or the one chosen in the panel.
    fn uv_material(&self) -> u32 {
        let Some(s) = &self.mesh_edit else { return 0 };
        let of = |f: &usize| s.mesh.face_mat.get(*f).copied().unwrap_or(0);
        let last = (s.mesh.materials.len() as u32).saturating_sub(1);
        match s.selection.iter().next().filter(|_| s.mode == SelectMode::Face) {
            Some(first) if !s.selection.iter().any(|f| of(f) == s.material) => of(first).min(last),
            _ => s.material.min(last),
        }
    }

    /// The faces that show in the window.
    fn uv_faces(&self) -> Vec<usize> {
        let mat = self.uv_material();
        let Some(s) = &self.mesh_edit else { return vec![] };
        (0..s.mesh.faces.len()).filter(|f| s.mesh.face_mat.get(*f).copied().unwrap_or(0) == mat).collect()
    }

    /// The parts of the picture, found again only when the mesh changed.
    fn uv_parts(&mut self) -> Arc<Vec<Vec<usize>>> {
        let Some(s) = &self.mesh_edit else { return Default::default() };
        if self.uv.parts.as_ref().is_none_or(|p| p.0 != s.revision) {
            self.uv.parts = Some((s.revision, Arc::new(s.mesh.uv_parts())));
        }
        self.uv.parts.as_ref().map(|p| p.1.clone()).unwrap_or_default()
    }

    /// The faces the tools work on: the chosen ones, or all those that show.
    fn uv_chosen(&mut self) -> BTreeSet<usize> {
        let shown = self.uv_faces();
        let parts = self.uv_parts();
        let Some(s) = &self.mesh_edit else { return BTreeSet::new() };
        let mut chosen: BTreeSet<usize> = match self.uv.pick {
            Pick::Points => self.uv.points.iter().map(|p| p.0).filter(|f| shown.contains(f)).collect(),
            _ if s.mode == SelectMode::Face => s.selection.iter().copied().filter(|f| shown.contains(f)).collect(),
            _ => BTreeSet::new(),
        };
        if self.uv.pick == Pick::Parts && !chosen.is_empty() {
            chosen = parts.iter().filter(|p| p.iter().any(|f| chosen.contains(f))).flatten().copied().collect();
        }
        if chosen.is_empty() { shown.into_iter().collect() } else { chosen }
    }

    /// The corners that a drag moves.
    fn uv_active(&mut self) -> BTreeSet<Corner> {
        let nothing = self.mesh_edit.as_ref().is_none_or(|s| s.mode != SelectMode::Face || s.selection.is_empty());
        if self.uv.pick == Pick::Points {
            let Some(s) = &self.mesh_edit else { return BTreeSet::new() };
            return self.uv.points.iter().copied().filter(|(f, c)| s.mesh.faces.get(*f).is_some_and(|v| *c < v.len())).collect();
        }
        if nothing {
            return BTreeSet::new();
        }
        let faces = self.uv_chosen();
        let Some(s) = &self.mesh_edit else { return BTreeSet::new() };
        faces.into_iter().flat_map(|f| (0..s.mesh.faces[f].len()).map(move |c| (f, c))).collect()
    }

    /// Runs one of the tools of the window.
    pub fn uv_op(&mut self, op: &str) {
        let faces = self.uv_chosen();
        let active = self.uv_active();
        let (margin, metres, fold) = (self.uv.margin / 100.0, self.uv.metres, self.uv.fold);
        // (a box is mostly a cube that is scaled: it unfolds as large as it stands in the scene)
        let size = self.mesh_edit.as_ref().map(|s| self.scene.world_matrix(s.entity).to_scale_rotation_translation().0.abs().max(glam::Vec3::splat(1e-4))).unwrap_or(glam::Vec3::ONE);
        let Some(s) = &mut self.mesh_edit else { return };
        if faces.is_empty() {
            return;
        }
        s.checkpoint();
        let mut real = s.mesh.clone();
        real.positions.iter_mut().for_each(|p| *p *= size);
        let mut said = String::new();
        match op {
            "unfold" => {
                let parts = real.unfold(&faces, margin);
                s.mesh.face_uv = real.face_uv;
                self.uv.zoom = 0.0;
                said = tr!("Unfolded. Parts: {}", "Desdobrado. Partes: {}", parts);
            }
            "arrange" => {
                s.mesh.arrange_uv(&faces, margin);
                self.uv.zoom = 0.0;
            }
            "real_size" => {
                real.uv_real_size(&faces, metres);
                s.mesh.face_uv = real.face_uv;
                self.uv.zoom = 0.0;
            }
            "folds" => {
                let edges = real.sharp_edges(&faces, fold);
                s.mesh.set_seams(edges, true);
                said = tr!("Edges with a seam: {}", "Arestas com costura: {}", s.mesh.seams.len());
            }
            "no_seams" => {
                let edges: Vec<(u32, u32)> = s.mesh.edge_faces().into_iter().filter(|(_, f)| f.iter().any(|f| faces.contains(f))).map(|(e, _)| e).collect();
                s.mesh.set_seams(edges, false);
            }
            "turn" | "flip_x" | "flip_y" => {
                let corners: BTreeSet<Corner> = if active.is_empty() { faces.iter().flat_map(|f| (0..s.mesh.faces[*f].len()).map(move |c| (*f, c))).collect() } else { active };
                let was = at(&s.mesh, &corners);
                let (lo, hi) = frame(&was);
                let center = (lo + hi) * 0.5;
                let change = |p: Vec2| match op {
                    "turn" => turned(p, center, -std::f32::consts::FRAC_PI_2),
                    "flip_x" => Vec2::new(center.x * 2.0 - p.x, p.y),
                    _ => Vec2::new(p.x, center.y * 2.0 - p.y),
                };
                s.mesh.set_corners(was.into_iter().map(|(c, p)| (c, change(p))));
            }
            _ => {}
        }
        if s.mesh == s.undo.last().unwrap().0 {
            s.undo.pop();
        }
        self.refresh_mesh_preview();
        if !said.is_empty() {
            self.info(said);
        }
    }

    /// Saves the outline of the faces as a picture of the project, that is never written over,
    /// and gives it to the material when it has none.
    pub fn save_uv_outline(&mut self) -> Option<String> {
        let faces = self.uv_faces();
        let mat = self.uv_material() as usize;
        let s = self.mesh_edit.as_ref()?;
        let (lo, hi) = s.mesh.uv_box(faces.iter().copied())?;
        if (hi - lo).max_element() > 4.0 {
            self.info(tr!("The faces lie over several repeats of the picture: unfold or arrange them first.", "As faces ocupam várias repetições da imagem: desdobre ou arrume antes."));
            return None;
        }
        let img = outline(&s.mesh, &faces, self.uv.pixels);
        let base = std::path::Path::new(&s.path).file_stem().map(|n| n.to_string_lossy().to_string()).unwrap_or_else(|| "mesh".into());
        let rel = (1..).map(|i| if i == 1 { format!("textures/{base}_uv.png") } else { format!("textures/{base}_uv{i}.png") }).find(|r| !self.project_dir.join(r).exists())?;
        let file = self.project_dir.join(&rel);
        let mut bytes = std::io::Cursor::new(vec![]);
        let made = std::fs::create_dir_all(file.parent()?).map_err(|e| e.to_string());
        let made = made.and_then(|_| img.write_to(&mut bytes, image::ImageFormat::Png).map_err(|e| e.to_string()));
        if let Err(e) = made.and_then(|_| crate::project::write_atomic(&file, bytes.get_ref()).map_err(|e| e.to_string())) {
            self.error(format!("{rel}: {e}"));
            return None;
        }
        let s = self.mesh_edit.as_mut()?;
        let mut given = false;
        if let Some(m) = s.mesh.materials.get(mat) {
            if m.texture.is_empty() {
                s.checkpoint();
                s.mesh.materials[mat].texture = rel.clone();
                given = true;
            }
        } else if let Some(m) = self.scene.get_mut(s.entity).and_then(|e| e.mesh.as_mut()).filter(|m| m.texture.is_none()) {
            m.texture = Some(rel.clone());
            given = true;
        }
        self.info(if given {
            tr!("Outline saved and put on the model: {}. Paint over it in any image editor; the engine reads it again when it changes.", "Contorno salvo e aplicado no modelo: {}. Pinte por cima em qualquer editor de imagens; a engine lê de novo quando ele muda.", rel)
        } else {
            tr!("Outline saved: {}", "Contorno salvo: {}", rel)
        });
        self.refresh_mesh_preview();
        Some(rel)
    }

    /// The picture behind the faces.
    fn uv_picture(&mut self, ctx: &egui::Context) -> Option<egui::TextureHandle> {
        let mat = self.uv_material() as usize;
        let s = self.mesh_edit.as_ref()?;
        let rel = match s.mesh.materials.get(mat) {
            Some(m) => m.texture.clone(),
            None => self.scene.get(s.entity)?.mesh.as_ref()?.texture.clone().unwrap_or_default(),
        };
        let data = if self.uv.test { pattern() } else if rel.is_empty() { return None } else { self.assets.texture(&rel)? };
        if self.uv.picture.as_ref().is_none_or(|p| p.0 != data.id) {
            if data.rgba.len() != (data.width * data.height * 4) as usize {
                return None;
            }
            let img = egui::ColorImage::from_rgba_unmultiplied([data.width as usize, data.height as usize], &data.rgba);
            let how = egui::TextureOptions { wrap_mode: egui::TextureWrapMode::Repeat, ..egui::TextureOptions::LINEAR };
            self.uv.picture = Some((data.id, ctx.load_texture("uv picture", img, how)));
        }
        self.uv.picture.as_ref().map(|p| p.1.clone())
    }

    pub fn uv_window(&mut self, ctx: &egui::Context, rect: Rect) {
        if !self.uv.open || self.mesh_edit.is_none() {
            return;
        }
        let mut open = true;
        let mut op: Option<&'static str> = None;
        let mut save = false;
        let test = self.uv.test;
        egui::Window::new(tr!("UV: the faces on the picture", "UV: as faces sobre a imagem"))
            .id(egui::Id::new("uv window"))
            .open(&mut open)
            .default_pos(rect.left_top() + egui::vec2(12.0, 150.0))
            .default_size(egui::vec2(460.0, 470.0))
            .min_width(330.0)
            .show(ctx, |ui| {
                ui.horizontal_wrapped(|ui| {
                    let u = &mut self.uv;
                    for (pick, name, tip) in [
                        (Pick::Parts, tr!("Parts", "Partes"), tr!("A click takes all the faces that lie together", "Um clique pega todas as faces que estão juntas")),
                        (Pick::Faces, tr!("Faces", "Faces"), tr!("A click takes one face, which comes loose when it is moved", "Um clique pega uma face, que se solta das outras ao mover")),
                        (Pick::Points, tr!("Points", "Pontos"), tr!("A click takes a corner", "Um clique pega um canto")),
                    ] {
                        ui.selectable_value(&mut u.pick, pick, name).on_hover_text(tip);
                    }
                    ui.separator();
                    for (code, name, tip) in [
                        ("unfold", tr!("Unfold", "Desdobrar"), tr!("Opens the chosen faces (or all) like cardboard, cut at the seams, and puts the parts side by side", "Abre as faces escolhidas (ou todas) como papelão, cortando nas costuras, e põe as partes lado a lado")),
                        ("arrange", tr!("Arrange", "Arrumar"), tr!("Puts the parts side by side, without unfolding them again", "Põe as partes lado a lado, sem desdobrar de novo")),
                        ("turn", tr!("Turn 90°", "Girar 90°"), tr!("A quarter of a turn", "Um quarto de volta")),
                        ("flip_x", tr!("Mirror ↔", "Espelhar ↔"), tr!("Left and right change places", "Troca a esquerda pela direita")),
                        ("flip_y", tr!("Mirror ↕", "Espelhar ↕"), tr!("Up and down change places", "Troca o alto pelo baixo")),
                    ] {
                        if ui.button(name).on_hover_text(tip).clicked() {
                            op = Some(code);
                        }
                    }
                    if ui.button(tr!("See all", "Ver tudo")).on_hover_text(tr!("Everything in the window (F)", "Tudo na janela (F)")).clicked() {
                        self.uv.zoom = 0.0;
                    }
                });
                ui.horizontal_wrapped(|ui| {
                    let u = &mut self.uv;
                    if ui.button(tr!("Seams at folds", "Costuras nas dobras")).on_hover_text(tr!("Cuts at every edge where the surface turns by more than this", "Corta em toda aresta onde a superfície vira mais que isto")).clicked() {
                        op = Some("folds");
                    }
                    ui.add(num(&mut u.fold).range(1.0..=179.0).speed(0.5).suffix("°"));
                    if ui.button(tr!("No seams", "Sem costuras")).on_hover_text(tr!("Takes the seams off the chosen faces (or all)", "Tira as costuras das faces escolhidas (ou de todas)")).clicked() {
                        op = Some("no_seams");
                    }
                    ui.separator();
                    if ui.button(tr!("Real size", "Tamanho real")).on_hover_text(tr!("Scales each part so that one repeat of the picture has this length on the model: for bricks, wood and other pictures that repeat", "Ajusta cada parte para uma repetição da imagem ter este comprimento no modelo: para tijolo, madeira e outras imagens que se repetem")).clicked() {
                        op = Some("real_size");
                    }
                    ui.add(num(&mut u.metres).range(0.01..=1000.0).speed(0.02).suffix(" m"));
                });
                ui.horizontal_wrapped(|ui| {
                    let u = &mut self.uv;
                    ui.checkbox(&mut u.test, tr!("Test pattern", "Padrão de teste")).on_hover_text(tr!("Shows coloured squares in place of the pictures: where they are not square, the texture is stretched", "Mostra quadrados coloridos no lugar das imagens: onde não são quadrados, a textura está esticada"));
                    ui.separator();
                    ui.label(tr!("Space", "Espaço")).on_hover_text(tr!("Between the parts, of the width of the picture", "Entre as partes, da largura da imagem"));
                    ui.add(num(&mut u.margin).range(0.0..=10.0).speed(0.05).suffix("%"));
                    ui.separator();
                    if ui.button(tr!("Save outline", "Salvar contorno")).on_hover_text(tr!("Saves a picture with the outline of the faces in textures/, to paint over in an image editor", "Salva em textures/ uma imagem com o contorno das faces, para pintar por cima num editor de imagens")).clicked() {
                        save = true;
                    }
                    egui::ComboBox::from_id_salt("uv pixels").width(64.0).selected_text(format!("{} px", u.pixels)).show_ui(ui, |ui| {
                        for n in [512, 1024, 2048, 4096] {
                            ui.selectable_value(&mut u.pixels, n, format!("{n} px"));
                        }
                    });
                });
                self.uv_canvas(ui, &mut op);
            });
        self.uv.open = open;
        if let Some(op) = op {
            self.uv_op(op);
        }
        if save {
            self.save_uv_outline();
        }
        if self.uv.test != test || !open {
            self.refresh_mesh_preview();
        }
    }

    fn uv_canvas(&mut self, ui: &mut egui::Ui, op: &mut Option<&'static str>) {
        let parts = self.uv_parts();
        let shown = self.uv_faces();
        let said = self.uv.said.clone();
        let count = parts.iter().filter(|p| shown.contains(&p[0])).count();
        let size = egui::vec2(ui.available_width(), (ui.available_height() - 22.0).max(180.0));
        let (rect, resp) = ui.allocate_exact_size(size, egui::Sense::click_and_drag());
        let ctx = ui.ctx().clone();

        // --- where the picture is ---
        let Some(s) = &self.mesh_edit else { return };
        if self.uv.zoom <= 0.0 {
            let (lo, hi) = s.mesh.uv_box(shown.iter().copied()).unwrap_or((Vec2::ZERO, Vec2::ONE));
            let (lo, hi) = (lo.min(Vec2::ZERO), hi.max(Vec2::ONE));
            self.uv.middle = (lo + hi) * 0.5;
            self.uv.zoom = (rect.width() / (hi.x - lo.x)).min(rect.height() / (hi.y - lo.y)) * 0.94;
        }
        let pointer = ctx.input(|i| i.pointer.latest_pos());
        let u = &mut self.uv;
        if resp.hovered() {
            let (scroll, pinch) = ctx.input(|i| (i.smooth_scroll_delta.y, i.zoom_delta()));
            let closer = (scroll * 0.004).exp() * pinch;
            if let Some(p) = pointer.filter(|_| closer != 1.0) {
                let off = Vec2::new(p.x - rect.center().x, p.y - rect.center().y);
                let zoom = (u.zoom * closer).clamp(10.0, 40_000.0);
                u.middle += off / u.zoom - off / zoom;
                u.zoom = zoom;
            }
        }
        if resp.dragged_by(egui::PointerButton::Middle) || resp.dragged_by(egui::PointerButton::Secondary) {
            u.middle -= Vec2::new(resp.drag_delta().x, resp.drag_delta().y) / u.zoom;
        }
        let (middle, zoom) = (u.middle, u.zoom);
        #[cfg(test)]
        {
            u.shown = Some((rect, middle, zoom));
        }
        let to = |p: Vec2| rect.center() + egui::vec2((p.x - middle.x) * zoom, (p.y - middle.y) * zoom);
        let from = |p: Pos2| middle + Vec2::new(p.x - rect.center().x, p.y - rect.center().y) / zoom;

        // --- the mouse and the keys ---
        self.uv_mouse(&resp, &parts, &shown, &from, zoom);
        if resp.hovered() && !ctx.egui_wants_keyboard_input() {
            let keys = crate::input::Strokes::of(&ctx);
            if keys.cmd(egui::Key::Z) {
                self.mesh_undo();
            }
            if keys.plain(egui::Key::F) {
                self.uv.zoom = 0.0;
            }
            if keys.plain(egui::Key::A) {
                self.uv_take_all(&shown);
            }
            if keys.plain(egui::Key::R) {
                *op = Some("turn");
            }
        }

        // --- the picture, and its repeats, darker ---
        let painter = ui.painter_at(rect);
        painter.rect_filled(rect, 0.0, Color32::from_gray(24));
        let tile = Rect::from_min_max(to(Vec2::ZERO), to(Vec2::ONE));
        if let Some(tex) = self.uv_picture(&ctx) {
            let (a, b) = (from(rect.min), from(rect.max));
            painter.image(tex.id(), rect, Rect::from_min_max(egui::pos2(a.x, a.y), egui::pos2(b.x, b.y)), Color32::from_gray(60));
            painter.image(tex.id(), tile, Rect::from_min_max(Pos2::ZERO, egui::pos2(1.0, 1.0)), Color32::from_gray(150));
        } else {
            painter.rect_filled(tile, 0.0, Color32::from_gray(42));
            for i in 1..8 {
                let (at, line) = (i as f32 / 8.0, Stroke::new(1.0, Color32::from_gray(if i == 4 { 78 } else { 58 })));
                painter.vline(to(Vec2::new(at, 0.0)).x, tile.y_range(), line);
                painter.hline(tile.x_range(), to(Vec2::new(0.0, at)).y, line);
            }
        }
        painter.rect_stroke(tile, 0.0, Stroke::new(1.5, Color32::from_gray(230)), StrokeKind::Outside);

        // --- the faces ---
        let active = self.uv_active();
        let Some(s) = &self.mesh_edit else { return };
        let chosen: BTreeSet<usize> = if self.uv.pick == Pick::Points { BTreeSet::new() } else { active.iter().map(|c| c.0).collect() };
        let set: BTreeSet<usize> = shown.iter().copied().collect();
        let joined = s.mesh.uv_joined(&set);
        let mut fill = egui::Mesh::default();
        let mut lines = vec![];
        for f in &shown {
            let pts: Vec<Pos2> = s.mesh.uv_of(*f).into_iter().map(to).collect();
            let color = if chosen.contains(f) { Color32::from_rgba_unmultiplied(255, 150, 20, 90) } else { Color32::from_rgba_unmultiplied(120, 170, 255, 45) };
            let base = fill.vertices.len() as u32;
            pts.iter().for_each(|p| fill.colored_vertex(*p, color));
            (1..pts.len() as u32 - 1).for_each(|i| fill.add_triangle(base, base + i, base + i + 1));
            for i in 0..pts.len() {
                let line = if !joined.contains(&(*f, i)) {
                    Stroke::new(2.0, if chosen.contains(f) { ORANGE } else { Color32::from_rgb(200, 220, 255) })
                } else {
                    Stroke::new(1.0, Color32::from_rgba_unmultiplied(210, 225, 255, 130))
                };
                lines.push(egui::Shape::line_segment([pts[i], pts[(i + 1) % pts.len()]], line));
            }
        }
        painter.add(fill);
        painter.extend(lines);
        if self.uv.pick == Pick::Points {
            for f in &shown {
                for (c, p) in s.mesh.uv_of(*f).into_iter().enumerate() {
                    let on = active.contains(&(*f, c));
                    painter.circle(to(p), if on { 4.5 } else { 3.0 }, if on { ORANGE } else { Color32::from_gray(30) }, Stroke::new(1.0, Color32::WHITE));
                }
            }
        }

        // --- the frame of what is chosen, with its handles ---
        if let Some((frame, knobs)) = self.uv_knobs(&to) {
            painter.rect_stroke(frame, 0.0, Stroke::new(1.0, ORANGE), StrokeKind::Middle);
            let over = pointer.filter(|_| resp.hovered());
            for (hold, p) in knobs {
                let near = over.is_some_and(|q| q.distance(p) < 9.0);
                let color = if near { Color32::WHITE } else { ORANGE };
                if hold == Hold::Turn {
                    painter.line_segment([egui::pos2(p.x, frame.top()), p], Stroke::new(1.0, ORANGE));
                    painter.circle_filled(p, 5.5, color);
                } else {
                    painter.rect_filled(Rect::from_center_size(p, egui::Vec2::splat(9.0)), 1.0, color);
                }
            }
        }
        if let (Some(Drag { how: Hold::Box, start, moved: true, .. }), Some(p)) = (&self.uv.drag, pointer) {
            painter.rect(Rect::from_two_pos(to(*start), p), 0.0, Color32::from_rgba_unmultiplied(255, 150, 20, 30), Stroke::new(1.0, ORANGE), StrokeKind::Middle);
        }
        let text = if said.is_empty() {
            tr!("Parts: {} · faces: {} · the wheel zooms, the middle button moves the view", "Partes: {} · faces: {} · a roda aproxima, o botão do meio move a vista", count, shown.len())
        } else {
            said
        };
        ui.add(egui::Label::new(RichText::new(text).small().weak()).truncate());
    }

    /// The frame around what is chosen, on the screen, and the handles on it.
    fn uv_knobs(&mut self, to: &dyn Fn(Vec2) -> Pos2) -> Option<(Rect, Vec<(Hold, Pos2)>)> {
        let active = self.uv_active();
        let s = self.mesh_edit.as_ref()?;
        if active.len() < 2 || self.uv.drag.as_ref().is_some_and(|d| d.how == Hold::Box) {
            return None;
        }
        let (lo, hi) = frame(&at(&s.mesh, &active));
        let frame = Rect::from_min_max(to(lo), to(hi)).expand(7.0);
        if frame.width() < 20.0 && frame.height() < 20.0 {
            return None;
        }
        let mut out = vec![(Hold::Turn, frame.center_top() - egui::vec2(0.0, 20.0))];
        for y in [-1.0, 0.0, 1.0] {
            for x in [-1.0, 0.0, 1.0] {
                if x != 0.0 || y != 0.0 {
                    out.push((Hold::Scale(Vec2::new(x, y)), frame.center() + egui::vec2(x * frame.width(), y * frame.height()) * 0.5));
                }
            }
        }
        Some((frame, out))
    }

    fn uv_mouse(&mut self, resp: &egui::Response, parts: &[Vec<usize>], shown: &[usize], from: &dyn Fn(Pos2) -> Vec2, zoom: f32) {
        use egui::PointerButton::Primary;
        let ctx = &resp.ctx;
        let origin = from(Pos2::ZERO);
        let to = |p: Vec2| egui::pos2((p.x - origin.x) * zoom, (p.y - origin.y) * zoom);
        let held = ctx.input(|i| i.modifiers);
        let more = held.shift;
        if resp.drag_started_by(Primary) {
            if let Some(p) = ctx.input(|i| i.pointer.press_origin()) {
                let knob = self.uv_knobs(&to).and_then(|(_, k)| k.into_iter().map(|(h, q)| (q.distance(p), h)).filter(|k| k.0 < 9.0).min_by(|a, b| a.0.total_cmp(&b.0)));
                let how = match knob {
                    Some((_, how)) => how,
                    None => {
                        let hits = self.uv_hits(from(p), shown, zoom);
                        let active = self.uv_active();
                        if !hits.iter().any(|h| active.contains(h)) {
                            if let Some(h) = hits.first() {
                                self.uv_take(&[*h], parts, more, false);
                            }
                        }
                        if hits.is_empty() { Hold::Box } else { Hold::Move }
                    }
                };
                let active = self.uv_active();
                if let Some(s) = &self.mesh_edit {
                    let was = at(&s.mesh, &active);
                    self.uv.drag = Some(Drag { how, start: from(p), frame: frame(&was), was, moved: false });
                }
            }
        }
        if let (true, Some(p)) = (resp.dragged_by(Primary), ctx.input(|i| i.pointer.latest_pos())) {
            self.uv_drag(from(p), held.command);
        }
        if resp.drag_stopped_by(Primary) {
            self.uv.said.clear();
            if let (Some(Drag { how: Hold::Box, start, .. }), Some(p), Some(s)) = (self.uv.drag.take(), ctx.input(|i| i.pointer.latest_pos()), &self.mesh_edit) {
                let (a, b) = (start.min(from(p)), start.max(from(p)));
                let within = |p: Vec2| p.cmpge(a).all() && p.cmple(b).all();
                let hits: Vec<Corner> = shown.iter().flat_map(|f| s.mesh.uv_of(*f).into_iter().enumerate().filter(|(_, p)| within(*p)).map(|(c, _)| (*f, c)).collect::<Vec<_>>()).collect();
                self.uv_take(&hits, parts, more, false);
            }
        }
        if resp.clicked() {
            if let Some(p) = resp.interact_pointer_pos() {
                let hits = self.uv_hits(from(p), shown, zoom);
                // on faces that lie over each other, each click takes the next one
                let active = self.uv_active();
                let now = hits.iter().position(|h| active.contains(h)).filter(|_| !more && self.uv.pick != Pick::Points);
                let next = hits.get(now.map_or(0, |i| (i + 1) % hits.len())).copied();
                self.uv_take(next.as_slice(), parts, more, true);
            }
        }
    }

    /// What lies at a place of the picture: corners of the faces there, or the points near.
    fn uv_hits(&self, p: Vec2, shown: &[usize], zoom: f32) -> Vec<Corner> {
        let Some(s) = &self.mesh_edit else { return vec![] };
        if self.uv.pick != Pick::Points {
            return shown.iter().rev().filter(|f| inside(p, &s.mesh.uv_of(**f))).map(|f| (*f, 0)).collect();
        }
        let mut near: Vec<(f32, Corner)> = shown.iter().flat_map(|f| s.mesh.uv_of(*f).into_iter().enumerate().map(|(c, q)| (q.distance(p) * zoom, (*f, c))).collect::<Vec<_>>()).filter(|n| n.0 < 10.0).collect();
        near.sort_by(|a, b| a.0.total_cmp(&b.0));
        near.into_iter().map(|n| n.1).collect()
    }

    /// Chooses what was hit; `more` adds to what is chosen (and, for a click, takes away).
    fn uv_take(&mut self, hits: &[Corner], parts: &[Vec<usize>], more: bool, toggle: bool) {
        let pick = self.uv.pick;
        let Some(s) = &mut self.mesh_edit else { return };
        if pick == Pick::Points {
            // corners of several faces at one place are one point
            let same = |a: Corner, b: Corner| s.mesh.faces[a.0][a.1] == s.mesh.faces[b.0][b.1] && s.mesh.corner_uv(a.0, a.1).distance(s.mesh.corner_uv(b.0, b.1)) < 1e-4;
            let corners: HashMap<u32, Vec<Corner>> = s.mesh.faces.iter().enumerate().flat_map(|(f, face)| face.iter().enumerate().map(move |(c, v)| (*v, (f, c)))).fold(HashMap::new(), |mut all, (v, c)| {
                all.entry(v).or_insert_with(Vec::new).push(c);
                all
            });
            let taken: BTreeSet<Corner> = hits.iter().flat_map(|h| corners[&s.mesh.faces[h.0][h.1]].iter().copied().filter(|c| same(*c, *h)).collect::<Vec<_>>()).collect();
            if !more {
                self.uv.points = taken;
            } else if toggle && !taken.is_empty() && taken.iter().all(|c| self.uv.points.contains(c)) {
                self.uv.points.retain(|c| !taken.contains(c));
            } else {
                self.uv.points.extend(taken);
            }
            return;
        }
        if s.mode != SelectMode::Face {
            s.mode = SelectMode::Face;
            s.selection.clear();
        }
        let mut faces: BTreeSet<usize> = hits.iter().map(|h| h.0).collect();
        if pick == Pick::Parts {
            faces = parts.iter().filter(|p| p.iter().any(|f| faces.contains(f))).flatten().copied().collect();
        }
        if !more {
            s.selection = faces;
        } else if toggle && !faces.is_empty() && faces.is_subset(&s.selection) {
            s.selection.retain(|f| !faces.contains(f));
        } else {
            s.selection.extend(faces);
        }
    }

    /// Everything that shows, or nothing when it was all chosen.
    fn uv_take_all(&mut self, shown: &[usize]) {
        let Some(s) = &mut self.mesh_edit else { return };
        if self.uv.pick == Pick::Points {
            let all: BTreeSet<Corner> = shown.iter().flat_map(|f| (0..s.mesh.faces[*f].len()).map(move |c| (*f, c))).collect();
            self.uv.points = if self.uv.points == all { BTreeSet::new() } else { all };
            return;
        }
        let all: BTreeSet<usize> = shown.iter().copied().collect();
        s.selection = if s.mode == SelectMode::Face && s.selection == all { BTreeSet::new() } else { all };
        s.mode = SelectMode::Face;
    }

    /// Moves, scales or turns what is held, from where it was; `snap` in round steps.
    fn uv_drag(&mut self, p: Vec2, snap: bool) {
        let Some(d) = &mut self.uv.drag else { return };
        if !std::mem::replace(&mut d.moved, true) && d.how != Hold::Box {
            if let Some(s) = &mut self.mesh_edit {
                s.checkpoint();
            }
        }
        let ((lo, hi), start) = (d.frame, d.start);
        let center = (lo + hi) * 0.5;
        let change: Box<dyn Fn(Vec2) -> Vec2> = match d.how {
            Hold::Box => return,
            Hold::Move => {
                let mut by = p - start;
                if snap {
                    by = ((lo + by) * 16.0).round() / 16.0 - lo;
                }
                self.uv.said = format!("↔ {:+.3}   ↕ {:+.3}", by.x, by.y);
                Box::new(move |q| q + by)
            }
            Hold::Turn => {
                let mut angle = (p - center).to_angle() - (start - center).to_angle();
                if snap {
                    angle = (angle.to_degrees() / 15.0).round().to_radians() * 15.0;
                }
                self.uv.said = format!("{:+.1}°", (angle.to_degrees() + 540.0).rem_euclid(360.0) - 180.0);
                Box::new(move |q| turned(q, center, angle))
            }
            Hold::Scale(side) => {
                // the side across stays where it is
                let still = center - side * (hi - lo) * 0.5;
                let (was, now) = (start - still, p - still);
                let mut by = Vec2::ONE;
                if side.x != 0.0 && side.y != 0.0 {
                    by = Vec2::splat(now.dot(was) / was.length_squared().max(1e-12));
                } else if side.x != 0.0 {
                    by.x = now.x / if was.x.abs() < 1e-6 { 1.0 } else { was.x };
                } else {
                    by.y = now.y / if was.y.abs() < 1e-6 { 1.0 } else { was.y };
                }
                if snap {
                    by = (by * 10.0).round() / 10.0;
                }
                let by = by.max(Vec2::splat(0.01));
                self.uv.said = if by.x == by.y { format!("× {:.2}", by.x) } else { format!("↔ × {:.2}   ↕ × {:.2}", by.x, by.y) };
                Box::new(move |q| still + (q - still) * by)
            }
        };
        let new: Vec<(Corner, Vec2)> = d.was.iter().map(|(c, q)| (*c, change(*q))).collect();
        if let Some(s) = &mut self.mesh_edit {
            s.mesh.set_corners(new);
        }
        self.refresh_mesh_preview();
    }
}

/// Where corners are in the picture.
fn at(mesh: &EditMesh, corners: &BTreeSet<Corner>) -> Vec<(Corner, Vec2)> {
    corners.iter().map(|(f, c)| ((*f, *c), mesh.corner_uv(*f, *c))).collect()
}

fn frame(points: &[(Corner, Vec2)]) -> (Vec2, Vec2) {
    if points.is_empty() {
        return (Vec2::ZERO, Vec2::ZERO);
    }
    points.iter().fold((Vec2::INFINITY, Vec2::NEG_INFINITY), |(lo, hi), (_, p)| (lo.min(*p), hi.max(*p)))
}
