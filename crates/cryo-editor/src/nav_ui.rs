//! Navigation in the editor: its settings, the walkable area drawn over the scene (and kept right
//! while the scene is edited, or the game runs), and the links that agents jump through.

use crate::app::State;
use crate::navbake::Keeper;
use crate::navmesh::NavLink;
use crate::panels::{num, row};
use crate::scene::Scene;
use crate::viewport::project;
use eframe::egui::{self, Color32, Pos2, RichText, Stroke};
use glam::{Mat4, Vec3};

/// The walkable area shown in the Scene tab.
#[derive(Default)]
pub struct View {
    pub show: bool,
    /// The one of the scene that is being edited; the game has its own.
    of_scene: Option<(Keeper, crate::navmesh::NavSettings)>,
    looked: Option<std::time::Instant>,
}

/// How often the scene is looked at while its walkable area shows, in seconds.
const LOOK: f32 = 0.2;
/// How far from the camera every spot shows; farther, only some of them.
const NEAR: f32 = 45.0;
const FAR: f32 = 200.0;

/// The points of a jump, for a line.
fn arc(a: Vec3, b: Vec3) -> impl Iterator<Item = Vec3> {
    let top = 0.3 + a.distance(b) * 0.15;
    (0..=8).map(move |i| {
        let t = i as f32 / 8.0;
        a.lerp(b, t) + Vec3::Y * (top * 4.0 * t * (1.0 - t) + 0.05)
    })
}

/// A field for how far agents leap; zero is not at all.
fn far(v: &mut f32) -> egui::DragValue<'_> {
    num(v).speed(0.05).range(0.0..=20.0).custom_formatter(|v, _| if v <= 0.0 { tr!("no", "não") } else { format!("{v:.1} m") })
}

impl State {
    pub fn navigation_settings(&mut self, ui: &mut egui::Ui) {
        ui.label(RichText::new(tr!(
            "Where Nav Agents can walk, baked from the static colliders. Scripts: self.move_to(point), self.chase(entity), scene.path(a, b).",
            "Onde os Nav Agents podem andar, calculado dos colisores estáticos. Scripts: self.move_to(ponto), self.chase(entidade), scene.path(a, b)."
        )).weak().small());
        let n = &mut self.scene.navigation;
        row(ui, tr!("Agent radius", "Raio do agente"), |ui| ui.add(num(&mut n.agent_radius).speed(0.01).range(0.0..=3.0).suffix(" m")));
        row(ui, tr!("Agent height", "Altura do agente"), |ui| ui.add(num(&mut n.agent_height).speed(0.02).range(0.2..=10.0).suffix(" m")));
        row(ui, tr!("Steepest slope", "Rampa máxima"), |ui| ui.add(num(&mut n.max_slope).speed(0.5).range(0.0..=89.0).suffix("°")));
        row(ui, tr!("Highest step", "Degrau máximo"), |ui| ui.add(num(&mut n.step).speed(0.01).range(0.0..=3.0).suffix(" m")));
        row(ui, tr!("Drop down", "Descer"), |ui| ui.add(far(&mut n.drop)))
            .on_hover_text(tr!("Agents let themselves fall from edges up to this high, when it is the best way", "Os agentes se deixam cair de beiradas até esta altura, quando é o melhor caminho"));
        row(ui, tr!("Jump over", "Saltar"), |ui| ui.add(far(&mut n.jump)))
            .on_hover_text(tr!("Agents jump over gaps up to this wide", "Os agentes saltam vãos até esta largura"));
        row(ui, tr!("Detail", "Detalhe"), |ui| ui.add(num(&mut n.cell).speed(0.01).range(0.1..=2.0).suffix(" m")))
            .on_hover_text(tr!("Size of a column of the grid: smaller follows walls more closely but bakes slower.", "Tamanho de uma coluna da grade: menor segue as paredes de perto, mas calcula mais devagar."));
        if ui.checkbox(&mut self.nav.show, tr!("Show where they walk", "Mostrar onde andam")).changed() && self.nav.show && !self.playing() {
            let t = std::time::Instant::now();
            self.nav.of_scene = None;
            self.follow_navigation();
            let count = self.nav.of_scene.as_ref().map_or(0, |(k, _)| k.mesh().count());
            self.info(tr!("Navigation baked: {} walkable spots in {:.0} ms", "Navegação calculada: {} pontos de chão em {:.0} ms", count, t.elapsed().as_secs_f32() * 1000.0));
        }
    }

    /// The scene with the shapes that its colliders have in the game.
    fn solid_scene(&mut self) -> Scene {
        let mut copy = self.scene.clone();
        self.assets.colliders(&mut copy);
        copy
    }

    /// Keeps what is shown of the walkable area as the scene is. Says if there is more to come.
    fn follow_navigation(&mut self) -> bool {
        if !self.nav.show || self.playing() {
            self.nav.of_scene = None;
            return false;
        }
        if self.nav.of_scene.as_ref().is_some_and(|(_, set)| *set != self.scene.navigation) {
            self.nav.of_scene = None;
        }
        if self.nav.of_scene.is_none() || self.nav.looked.is_none_or(|t| t.elapsed().as_secs_f32() >= LOOK) {
            self.nav.looked = Some(std::time::Instant::now());
            let copy = self.solid_scene();
            match &mut self.nav.of_scene {
                Some((k, _)) => k.follow(&copy, LOOK),
                None => self.nav.of_scene = Some((Keeper::new(&copy), copy.navigation.clone())),
            }
        }
        self.nav.of_scene.as_ref().is_some_and(|(k, _)| k.busy())
    }

    pub fn watch_navigation(&mut self, ctx: &egui::Context) {
        if self.follow_navigation() {
            ctx.request_repaint_after(std::time::Duration::from_secs_f32(LOOK));
        }
    }

    /// The walkable area that the Scene tab shows: of the scene, or of the game that runs.
    pub fn navigation_shown(&self) -> Option<&std::sync::Arc<crate::navmesh::NavMesh>> {
        let mesh = match &self.play {
            Some(p) => p.rt.navigation(),
            None => self.nav.of_scene.as_ref().map(|(k, _)| k.mesh()),
        };
        mesh.filter(|_| self.nav.show)
    }

    /// A new jump link in front of the camera, and its end some metres ahead.
    pub fn add_nav_link(&mut self) {
        let id = self.scene.add_empty(&tr!("Jump link", "Ligação de salto"));
        let end = self.scene.add_empty(&tr!("End", "Fim"));
        let e = self.scene.get_mut(end).unwrap();
        (e.parent, e.position) = (Some(id), Vec3::NEG_Z * 3.0);
        self.scene.get_mut(id).unwrap().nav_link = Some(NavLink { to: end, both_ways: true });
        self.place_new(id);
    }

    /// The walkable area, where agents are heading, and the jump links.
    pub fn draw_navigation(&self, painter: &egui::Painter, vp: Mat4, rect: egui::Rect) {
        let line = |points: &mut dyn Iterator<Item = Vec3>, width: f32, color: Color32| {
            let points: Vec<Option<Pos2>> = points.map(|p| project(vp, rect, p)).collect();
            for p in points.windows(2) {
                if let [Some(a), Some(b)] = p {
                    painter.line_segment([*a, *b], Stroke::new(width, color));
                }
            }
        };
        for e in self.scene.entities.iter().filter(|e| self.nav.show || self.is_selected(e.id)) {
            let Some(to) = e.nav_link.as_ref().and_then(|l| self.scene.get(l.to)) else { continue };
            let place = |id: u64| self.scene.world_matrix(id).w_axis.truncate();
            line(&mut arc(place(e.id), place(to.id)), 3.0, Color32::from_rgb(90, 200, 255));
        }
        let Some(nav) = self.navigation_shown() else { return };
        let eye = self.cam.pos;
        let dot = (nav.cell * 0.35).max(0.05);
        // (twice as far, half as many each way)
        let shows = |p: &Vec3| {
            let every = ((p.distance(eye) / NEAR).max(1.0) as i32 as u32).next_power_of_two() as i32;
            let column = |v: f32| (v / nav.cell).floor() as i32;
            column(p.x).rem_euclid(every) == 0 && column(p.z).rem_euclid(every) == 0
        };
        for p in nav.points(eye, FAR).filter(shows).take(60_000) {
            if let Some(c) = project(vp, rect, p + Vec3::Y * 0.03) {
                // nearer spots are drawn bigger
                let far = project(vp, rect, p + Vec3::Y * 0.03 + Vec3::X * dot).map(|q| (q - c).length()).unwrap_or(1.0);
                painter.circle_filled(c, far.clamp(0.8, 4.0), Color32::from_rgba_unmultiplied(60, 220, 120, 150));
            }
        }
        for (a, b) in nav.leaps(eye, NEAR).take(6000) {
            line(&mut arc(a, b), 1.0, Color32::from_rgba_unmultiplied(90, 200, 255, 130));
        }
        for a in self.scene.entities.iter().filter_map(|e| e.agent.as_ref()) {
            line(&mut a.state.path.iter().map(|p| *p + Vec3::Y * 0.1), 2.0, Color32::from_rgb(250, 200, 80));
        }
    }
}

/// The rows of a jump link in the Inspector.
pub fn link_rows(ui: &mut egui::Ui, l: &mut NavLink, others: &[(u64, String)]) {
    row(ui, tr!("Goes to", "Vai até"), |ui| {
        let shown = others.iter().find(|o| o.0 == l.to).map_or_else(|| tr!("(choose)", "(escolha)"), |o| o.1.clone());
        egui::ComboBox::from_id_salt("nav_link_to").selected_text(shown).show_ui(ui, |ui| {
            for (id, name) in others {
                ui.push_id(id, |ui| ui.selectable_value(&mut l.to, *id, name));
            }
        });
    });
    ui.checkbox(&mut l.both_ways, tr!("Both ways", "Nos dois sentidos"));
    ui.label(RichText::new(tr!(
        "Agents jump from this object to the other one, when it is on their way. Both ends must be near where they walk.",
        "Os agentes saltam deste objeto para o outro, quando fica no caminho deles. As duas pontas têm de estar perto de onde andam."
    )).weak().small());
}
