//! Timeline panel: create animation clips, set keyframes, place timed events and preview them.

use crate::anim::{read_property, Action, Clip, CopiedKey, Ease, Marker, Name, Property};
use crate::app::{State, ACCENT};
use crate::assets::SOUND_EXTS;
use crate::audio::{Channel, Way};
use crate::project;
use eframe::egui::{self, Align2, Color32, FontId, Pos2, Rect, RichText, Sense, Stroke};

#[derive(Default)]
pub struct TimelineState {
    /// Index of the clip being edited.
    pub clip: usize,
    /// Playhead, in seconds.
    pub time: f32,
    /// Previewing in the editor (outside Play mode).
    pub previewing: bool,
    pub selected_key: Option<(usize, usize)>,
    /// More keys picked with Shift+click (copied and moved together with `selected_key`).
    pub extra_keys: Vec<(usize, usize)>,
    pub selected_marker: Option<usize>,
    /// Curves view instead of the lanes.
    pub curves: bool,
    /// Keys copied with Ctrl+C.
    pub clipboard: Vec<CopiedKey>,
    /// Hides the path of the selected object in the Scene.
    pub hide_path: bool,
    /// What the preview changed in the scene, while it shows there.
    pub pose: Option<crate::preview::Pose>,
    /// The sounds of the clip, while the preview plays it.
    pub sound: Option<crate::audio::Audio>,
    /// The preview waits for the Timeline to be on the screen again.
    pub waiting: bool,
    /// The Timeline was drawn in this frame.
    pub drawn: bool,
}

impl TimelineState {
    fn picked(&self) -> Vec<(usize, usize)> {
        let mut v: Vec<(usize, usize)> = self.selected_key.into_iter().chain(self.extra_keys.iter().copied()).collect();
        v.sort_unstable();
        v.dedup();
        v
    }
}

const PLAYHEAD: Color32 = Color32::from_rgb(255, 90, 90);

pub fn property_name(p: Property) -> String {
    match p {
        Property::Position => tr!("Position", "Posição"),
        Property::Rotation => tr!("Rotation", "Rotação"),
        Property::Scale => tr!("Scale", "Escala"),
        Property::Color => tr!("Colour", "Cor"),
        Property::Fov => tr!("Field of view", "Campo de visão"),
        Property::Morph(name) => format!("☺ {}", name.text()),
    }
}

fn ease_name(e: Ease) -> String {
    match e {
        Ease::Linear => tr!("Linear", "Linear"),
        Ease::Smooth => tr!("Smooth", "Suave"),
        Ease::Step => tr!("Step (hold)", "Degrau (segura)"),
        Ease::EaseIn => tr!("Ease in (accelerate)", "Acelerar"),
        Ease::EaseOut => tr!("Ease out (brake)", "Frear"),
        Ease::Overshoot => tr!("Overshoot", "Passar e voltar"),
        Ease::Bounce => tr!("Bounce", "Quicar"),
        Ease::Curve => tr!("Curve (handles)", "Curva (alças)"),
    }
}

fn action_name(a: &Action) -> String {
    match a {
        Action::Send { .. } => tr!("Script event", "Evento de script"),
        Action::Sound { .. } => tr!("Sound", "Som"),
        Action::Camera { .. } => tr!("Camera cut", "Corte de câmera"),
        Action::Hud { .. } => tr!("Screen text", "Texto na tela"),
        Action::Broadcast { .. } => tr!("Event for everyone", "Evento para todos"),
        Action::Qte { .. } => tr!("Quick time event", "Quick time event"),
        Action::Play { .. } => tr!("Play animation", "Tocar animação"),
        Action::TimeScale { .. } => tr!("Game speed", "Velocidade do jogo"),
        Action::Video { .. } => tr!("Play video", "Tocar vídeo"),
        Action::Subtitle { .. } => tr!("Subtitle", "Legenda"),
        Action::Fade { .. } => tr!("Fade", "Fade (escurecer/clarear)"),
    }
}

fn action_color(a: &Action) -> Color32 {
    match a {
        Action::Send { .. } => Color32::from_rgb(120, 200, 255),
        Action::Sound { .. } => Color32::from_rgb(250, 190, 110),
        Action::Camera { .. } => Color32::from_rgb(190, 150, 255),
        Action::Hud { .. } => Color32::from_rgb(150, 230, 150),
        Action::Broadcast { .. } => Color32::from_rgb(90, 220, 220),
        Action::Qte { .. } => Color32::from_rgb(255, 120, 130),
        Action::Play { .. } => Color32::from_rgb(240, 230, 120),
        Action::TimeScale { .. } => Color32::from_rgb(200, 200, 210),
        Action::Video { .. } => Color32::from_rgb(255, 140, 220),
        Action::Subtitle { .. } => Color32::from_rgb(230, 230, 160),
        Action::Fade { .. } => Color32::from_rgb(140, 140, 150),
    }
}

/// The time written at a mark of the ruler, with the decimals its step needs.
fn tick_label(t: f32, step: f32) -> String {
    if step == 0.25 { format!("{t:.2}") } else { format!("{t:.1}") }
}

fn diamond(painter: &egui::Painter, c: Pos2, r: f32, fill: Color32, selected: bool) {
    let pts = vec![c + egui::vec2(0.0, -r), c + egui::vec2(r, 0.0), c + egui::vec2(0.0, r), c + egui::vec2(-r, 0.0)];
    let stroke = if selected { Stroke::new(2.0, Color32::WHITE) } else { Stroke::new(1.0, Color32::from_black_alpha(160)) };
    painter.add(egui::Shape::convex_polygon(pts, fill, stroke));
}

impl State {
    fn entity_label(&self, id: u64) -> String {
        self.scene.get(id).map(|e| e.name.clone()).unwrap_or_else(|| tr!("(deleted)", "(excluído)"))
    }

    /// Combo box that picks an entity. `only_cameras` restricts the list to cameras.
    fn entity_combo(&self, ui: &mut egui::Ui, salt: &str, current: &mut u64, only_cameras: bool) {
        egui::ComboBox::from_id_salt(salt).selected_text(self.entity_label(*current)).width(150.0).show_ui(ui, |ui| {
            for e in &self.scene.entities {
                if only_cameras && e.camera.is_none() {
                    continue;
                }
                if !only_cameras && e.script.is_none() {
                    continue;
                }
                ui.selectable_value(current, e.id, format!("{}  #{}", e.name, e.id));
            }
        });
    }

    /// Moves the playhead; outside Play mode the scene also shows that instant.
    pub fn timeline_seek(&mut self, t: f32) {
        let Some(clip) = self.scene.animations.get(self.timeline.clip) else { return };
        self.timeline.time = t.clamp(0.0, clip.duration.max(0.01));
        if !self.playing() {
            self.show_pose();
        }
    }

    /// Advances the editor preview (called every frame).
    pub fn timeline_tick(&mut self, dt: f32) {
        if self.playing() {
            self.timeline.previewing = false;
            // follow the clip while the game plays it
            if let Some(play) = &self.play {
                if let Some(p) = play.rt.playing.iter().find(|p| p.clip == self.timeline.clip) {
                    self.timeline.time = p.t;
                }
            }
            return;
        }
        if !self.timeline.previewing {
            return;
        }
        let Some(clip) = self.scene.animations.get(self.timeline.clip) else {
            self.timeline.previewing = false;
            return;
        };
        let (duration, looping) = (clip.duration.max(0.01), clip.looping);
        let before = self.timeline.time;
        let mut t = before + dt;
        if t >= duration {
            if looping {
                t %= duration;
            } else {
                t = duration;
                self.timeline.previewing = false;
            }
        }
        self.timeline_seek(t);
        self.sound_preview(before, t);
    }

    /// Plays the sounds that the preview went by; when it begins, also the ones that would be playing.
    fn sound_preview(&mut self, from: f32, to: f32) {
        let Some(clip) = self.scene.animations.get(self.timeline.clip) else { return };
        let began = if self.timeline.sound.is_none() { -1.0 } else { from };
        // (a clip that repeats went by its end)
        let mut passed = clip.markers_between(began, if to < from { f32::MAX } else { to }, false);
        if to < from {
            passed.extend(clip.markers_between(-1.0, to, false));
        }
        let audio = self.timeline.sound.get_or_insert_with(|| crate::audio::Audio::new(self.project_dir.clone()));
        // heard from where the scene is seen
        let (ear, scene) = (self.cam.view().inverse(), &self.scene);
        audio.update(0.0, vec![ear], crate::sound::echoes_at(scene, self.cam.pos), |id| scene.get(id).map(|_| scene.world_matrix(id).w_axis.truncate()));
        for m in passed {
            if let Action::Sound { file, volume, channel, on } = &m.action {
                let skip = if to < from { 0.0 } else { from - m.t };
                if let Err(e) = audio.play_as(file, Way { volume: *volume, channel: *channel, skip, ..Way::from(scene, *on) }) {
                    crate::runtime::log(&mut self.logs, crate::runtime::LogLevel::Error, e);
                }
            }
        }
        if let Some(warning) = audio.take_warning() {
            crate::runtime::log(&mut self.logs, crate::runtime::LogLevel::Warn, warning);
        }
    }

    pub fn timeline_panel(&mut self, ui: &mut egui::Ui) {
        self.timeline.drawn = true;
        if self.editing_prefab() {
            ui.label(tr!("Animations and cutscenes belong to a scene: go back to it to edit them.", "Animações e cutscenes são da cena: volte para ela para editá-las."));
            return;
        }
        if self.timeline.clip >= self.scene.animations.len() {
            self.timeline.clip = self.scene.animations.len().saturating_sub(1);
        }
        let playing_game = self.playing();
        // red where the scene shows the instant of the playhead
        let playhead = if playing_game || self.timeline.pose.is_some() { PLAYHEAD } else { Color32::from_gray(150) };

        // ------------------------------------------------------------ clip bar
        let mut new_clip = false;
        let mut delete_clip = false;
        ui.horizontal_wrapped(|ui| {
            let current = self.scene.animations.get(self.timeline.clip).map(|c| c.name.clone());
            egui::ComboBox::from_id_salt("clip")
                .selected_text(current.clone().unwrap_or_else(|| tr!("(no animation)", "(nenhuma animação)")))
                .show_ui(ui, |ui| {
                    for (i, c) in self.scene.animations.iter().enumerate() {
                        if ui.selectable_label(i == self.timeline.clip, &c.name).clicked() {
                            self.timeline.clip = i;
                            self.timeline.time = 0.0;
                            self.timeline.selected_key = None;
                            self.timeline.selected_marker = None;
                        }
                    }
                });
            if ui.add_enabled(!playing_game, egui::Button::new(tr!("+ New animation", "+ Nova animação"))).clicked() {
                new_clip = true;
            }
            if let Some(clip) = self.scene.animations.get_mut(self.timeline.clip) {
                ui.add_enabled_ui(!playing_game, |ui| {
                    ui.add(egui::TextEdit::singleline(&mut clip.name).desired_width(120.0))
                        .on_hover_text(tr!("Name used by scripts: anim.play(\"Name\")", "Nome usado pelos scripts: anim.play(\"Nome\")"));
                    ui.label(tr!("Length", "Duração"));
                    ui.add(crate::panels::num(&mut clip.duration).speed(0.05).range(0.1..=600.0).suffix(" s"));
                    ui.checkbox(&mut clip.looping, tr!("Loop", "Repetir"));
                    ui.checkbox(&mut clip.autoplay, tr!("Autoplay", "Tocar ao iniciar"))
                        .on_hover_text(tr!("Starts by itself when the game starts", "Começa sozinha quando o jogo inicia"));
                    ui.checkbox(&mut clip.cutscene, tr!("Cutscene", "Cutscene")).on_hover_text(tr!(
                        "Blocks the player's input and shows black bars while it plays (Enter skips)",
                        "Bloqueia os comandos do jogador e mostra faixas pretas enquanto toca (Enter pula)"
                    ));
                    if ui.small_button("🗑").on_hover_text(tr!("Delete this animation", "Excluir esta animação")).clicked() {
                        delete_clip = true;
                    }
                });
            }
        });
        if new_clip || delete_clip {
            self.leave_preview();
        }
        if new_clip {
            let mut n = self.scene.animations.len() + 1;
            let mut name = format!("Animation {n}");
            while self.scene.animations.iter().any(|c| c.name == name) {
                n += 1;
                name = format!("Animation {n}");
            }
            self.scene.animations.push(Clip::new(name));
            self.timeline = TimelineState { clip: self.scene.animations.len() - 1, ..Default::default() };
        }
        if delete_clip && self.timeline.clip < self.scene.animations.len() {
            self.scene.animations.remove(self.timeline.clip);
            self.timeline = TimelineState::default();
        }
        if self.scene.animations.is_empty() {
            ui.add_space(12.0);
            ui.vertical_centered(|ui| {
                ui.label(
                    RichText::new(tr!(
                        "No animation in this scene yet. Create one, select an object, move the playhead and add keys.",
                        "Ainda não há animação nesta cena. Crie uma, selecione um objeto, mova o cursor de tempo e adicione chaves."
                    ))
                    .weak(),
                );
            });
            return;
        }
        let ci = self.timeline.clip;
        let duration = self.scene.animations[ci].duration.max(0.01);

        // ------------------------------------------------------------ transport and keying
        let selected = self.selected.filter(|id| self.scene.get(*id).is_some());
        let mut seek: Option<f32> = None;
        let mut add_keys: Vec<Property> = vec![];
        let mut add_marker: Option<Action> = None;
        let mut key_all = false;
        let mut copy_keys = false;
        let mut paste_keys = false;
        if !playing_game && ui.ui_contains_pointer() && !ui.ctx().egui_wants_keyboard_input() {
            ui.input(|i| {
                for ev in &i.events {
                    match ev {
                        egui::Event::Copy => copy_keys = true,
                        egui::Event::Paste(_) => paste_keys = true,
                        _ => {}
                    }
                }
            });
        }
        ui.horizontal_wrapped(|ui| {
            // buttons that do not fit go to the next row whole
            ui.style_mut().wrap_mode = Some(egui::TextWrapMode::Extend);
            let free = !playing_game;
            ui.add_enabled_ui(free, |ui| {
                if ui.button("⏮").on_hover_text(tr!("Back to the start", "Voltar ao início")).clicked() {
                    seek = Some(0.0);
                    self.timeline.previewing = false;
                }
                let label = if self.timeline.previewing { tr!("⏸ Pause", "⏸ Pausar") } else { tr!("▶ Preview", "▶ Prévia") };
                if ui.button(label).on_hover_text(tr!("Plays the animation in the editor", "Toca a animação no editor")).clicked() {
                    if !self.timeline.previewing && self.timeline.time >= duration - 1e-3 {
                        seek = Some(0.0);
                    }
                    self.timeline.previewing = !self.timeline.previewing;
                    self.timeline.sound = None;
                }
                let shown = self.timeline.pose.is_some();
                let tip = tr!(
                    "Leaves the preview: every object goes back to where it was. So does playing the game, or another tab over this one.",
                    "Sai da prévia: cada objeto volta para onde estava. Jogar, ou pôr outra aba sobre esta, faz o mesmo."
                );
                if ui.add_enabled(shown, egui::Button::new("⏹")).on_hover_text(tip).clicked() {
                    self.leave_preview();
                }
            });
            ui.label(RichText::new(format!("{:.2} / {:.2} s", self.timeline.time, duration)).monospace());
            ui.separator();
            {
                let button = egui::Button::selectable(self.timeline.curves, tr!("〰 Curves", "〰 Curvas"));
                let tip = tr!(
                    "Shows the values of a track as curves: drag keys up and down, and the handles of a Curve key",
                    "Mostra os valores de uma trilha como curvas: arraste as chaves para cima e para baixo, e as alças de uma chave Curva"
                );
                if ui.add_enabled(free, button).on_hover_text(tip).clicked() {
                    self.timeline.curves = !self.timeline.curves;
                }
                let picked = self.timeline.picked();
                if ui.add_enabled(free && !picked.is_empty(), egui::Button::new(tr!("Copy", "Copiar"))).on_hover_text(tr!("Copies the selected keys (Ctrl+C). Shift+click picks more keys.", "Copia as chaves selecionadas (Ctrl+C). Shift+clique seleciona mais chaves.")).clicked() {
                    copy_keys = true;
                }
                if ui.add_enabled(free && !self.timeline.clipboard.is_empty(), egui::Button::new(tr!("Paste", "Colar"))).on_hover_text(tr!("Pastes at the playhead (Ctrl+V), on the selected object if there is one", "Cola no cursor de tempo (Ctrl+V), no objeto selecionado se houver um")).clicked() {
                    paste_keys = true;
                }
            }
            ui.separator();
            match selected {
                Some(id) => {
                    ui.label(tr!("Key for {}:", "Chave para {}:", self.entity_label(id)));
                    if ui
                        .add_enabled(free, egui::Button::new(tr!("+ All", "+ Tudo")))
                        .on_hover_text(tr!("Records position, rotation and scale at once", "Grava posição, rotação e escala de uma vez"))
                        .clicked()
                    {
                        key_all = true;
                    }
                    for p in Property::ALL {
                        if read_property(&self.scene, id, p).is_some()
                            && ui
                                .add_enabled(free, egui::Button::new(format!("+ {}", property_name(p))))
                                .on_hover_text(tr!(
                                    "Records the current value at the playhead",
                                    "Grava o valor atual na posição do cursor de tempo"
                                ))
                                .clicked()
                        {
                            add_keys.push(p);
                        }
                    }
                    let morphs = self.morphs_now(id);
                    if !morphs.is_empty() {
                        let by_hand = self.morphs_without_key(id);
                        let button = ui.add_enabled(free, egui::Button::new(tr!("+ Morph…", "+ Morph…")));
                        let button = button.on_hover_text(tr!(
                            "Records how much there is now of a shape that the model turns into: a smile, a blink",
                            "Grava quanto há agora de uma forma em que o modelo se transforma: um sorriso, uma piscada"
                        ));
                        egui::Popup::menu(&button).close_behavior(egui::PopupCloseBehavior::CloseOnClickOutside).show(|ui| {
                            add_keys.extend(crate::anim_ui::morph_menu(ui, &morphs, &by_hand).into_iter().map(Property::Morph));
                        });
                    }
                }
                None => {
                    ui.label(RichText::new(tr!("Select an object to add keys", "Selecione um objeto para adicionar chaves")).weak());
                }
            }
            ui.separator();
            let event = ui.add_enabled(free, egui::Button::new(tr!("+ Event", "+ Evento"))).on_hover_text(tr!(
                "Something that happens at the exact instant of the playhead",
                "Algo que acontece no instante exato do cursor de tempo"
            ));
            egui::Popup::menu(&event).show(|ui| {
                let scripted = self.scene.entities.iter().find(|e| e.script.is_some()).map(|e| e.id).unwrap_or(0);
                let camera = self.scene.entities.iter().find(|e| e.camera.is_some()).map(|e| e.id).unwrap_or(0);
                let target = selected.filter(|id| self.scene.get(*id).map(|e| e.script.is_some()).unwrap_or(false)).unwrap_or(scripted);
                let cam = selected.filter(|id| self.scene.get(*id).map(|e| e.camera.is_some()).unwrap_or(false)).unwrap_or(camera);
                for action in [
                    Action::Send { entity: target, event: "my_event".into(), arg: String::new() },
                    Action::Sound { file: String::new(), volume: 1.0, channel: Channel::Effects, on: None },
                    Action::Camera { entity: cam },
                    Action::Hud { text: String::new() },
                    Action::Broadcast { event: "my_event".into(), arg: String::new() },
                    Action::Qte {
                        id: "qte".into(),
                        kind: crate::qte::QteKind::Press,
                        keys: "e".into(),
                        count: 10,
                        hold: 1.0,
                        seconds: 2.0,
                    },
                    Action::Play { clip: String::new() },
                    Action::TimeScale { scale: 0.3 },
                    Action::Video { file: crate::project::list_files(&self.project_dir.join("videos"), crate::video::EXT).into_iter().next().map(|f| format!("videos/{f}")).unwrap_or_default() },
                    Action::Subtitle { text: String::new(), seconds: 3.0 },
                    Action::Fade { to: 1.0, seconds: 0.5 },
                ] {
                    if ui.button(action_name(&action)).clicked() {
                        add_marker = Some(action);
                        ui.close();
                    }
                }
            });
        });
        if let Some(id) = selected {
            for p in add_keys {
                if let Some(key) = self.record_key(id, p) {
                    self.timeline.selected_key = Some(key);
                    self.timeline.selected_marker = None;
                }
            }
        }
        if let (true, Some(id)) = (key_all, selected) {
            for p in [Property::Position, Property::Rotation, Property::Scale] {
                self.record_key(id, p);
            }
            self.timeline.extra_keys.clear();
        }
        if copy_keys {
            let picked = self.timeline.picked();
            self.timeline.clipboard = self.scene.animations[ci].copy_keys(&picked);
            // the system only sends Ctrl+V to the program when its clipboard holds some text
            let n = self.timeline.clipboard.len();
            if n > 0 {
                ui.ctx().copy_text(tr!("{n} animation keys", "{n} chaves de animação"));
            }
        }
        if paste_keys && !self.timeline.clipboard.is_empty() {
            // on the selected object when the keys came from a single one
            let one_entity = self.timeline.clipboard.iter().all(|c| c.entity == self.timeline.clipboard[0].entity);
            let target = selected.filter(|_| one_entity);
            let placed = self.scene.animations[ci].paste_keys(&self.timeline.clipboard.clone(), self.timeline.time, target);
            self.timeline.selected_key = placed.first().copied();
            self.timeline.extra_keys = placed.into_iter().skip(1).collect();
            self.timeline.selected_marker = None;
        }
        if let Some(action) = add_marker {
            let t = self.timeline.time;
            let clip = &mut self.scene.animations[ci];
            clip.markers.push(Marker { t, action });
            self.timeline.selected_marker = Some(clip.markers.len() - 1);
            self.timeline.selected_key = None;
        }
        ui.separator();

        // ------------------------------------------------------------ lanes
        let label_w = 190.0;
        let row_h = 20.0;
        let mut remove_track: Option<usize> = None;
        let mut key_moved: Option<(usize, usize, f32)> = None;
        let mut marker_moved: Option<(usize, f32)> = None;
        let mut resort = false;
        let clip = self.scene.animations[ci].clone();
        if self.timeline.curves {
            if let Some(t) = self.curve_view(ui, ci, duration, playhead) {
                seek = Some(t);
            }
        } else {
        egui::ScrollArea::vertical().auto_shrink([false, false]).max_height((ui.available_height() - 40.0).max(60.0)).show(ui, |ui| {
            let width = ui.available_width();
            let lane_w = (width - label_w - 14.0).max(80.0);
            let x_of = |lane: Rect, t: f32| lane.left() + (t / duration).clamp(0.0, 1.0) * lane.width();

            // ruler (drag to scrub)
            let (ruler, ruler_resp) = ui.allocate_exact_size(egui::vec2(width, row_h), Sense::click_and_drag());
            let lane0 = Rect::from_min_size(ruler.left_top() + egui::vec2(label_w, 0.0), egui::vec2(lane_w, row_h));
            let painter = ui.painter().clone();
            painter.rect_filled(lane0, 2.0, Color32::from_rgb(30, 30, 34));
            let step = [0.1, 0.25, 0.5, 1.0, 2.0, 5.0, 10.0, 30.0, 60.0]
                .into_iter()
                .find(|s| lane_w / (duration / s) >= 46.0)
                .unwrap_or(60.0);
            let mut t = 0.0;
            while t <= duration + 1e-4 {
                let x = x_of(lane0, t);
                painter.line_segment([Pos2::new(x, lane0.bottom() - 6.0), Pos2::new(x, lane0.bottom())], Stroke::new(1.0, Color32::GRAY));
                let (at, align) = if x + 26.0 > lane0.right() { (x - 3.0, Align2::RIGHT_TOP) } else { (x + 3.0, Align2::LEFT_TOP) };
                painter.text(Pos2::new(at, lane0.top() + 2.0), align, tick_label(t, step), FontId::monospace(10.0), Color32::GRAY);
                t += step;
            }
            if let Some(p) = ruler_resp.interact_pointer_pos() {
                if (ruler_resp.dragged() || ruler_resp.clicked()) && !playing_game {
                    seek = Some(((p.x - lane0.left()) / lane0.width()).clamp(0.0, 1.0) * duration);
                    self.timeline.previewing = false;
                }
            }

            // events lane
            let (row, _) = ui.allocate_exact_size(egui::vec2(width, row_h), Sense::hover());
            let lane = Rect::from_min_size(row.left_top() + egui::vec2(label_w, 0.0), egui::vec2(lane_w, row_h));
            painter.text(row.left_center() + egui::vec2(4.0, 0.0), Align2::LEFT_CENTER, tr!("Events", "Eventos"), FontId::proportional(12.5), Color32::from_gray(210));
            painter.rect_filled(lane.shrink2(egui::vec2(0.0, 1.0)), 2.0, Color32::from_rgb(40, 38, 48));
            for (mi, m) in clip.markers.iter().enumerate() {
                let c = Pos2::new(x_of(lane, m.t), lane.center().y);
                let resp = ui
                    .interact(Rect::from_center_size(c, egui::vec2(14.0, row_h)), ui.id().with(("marker", mi)), Sense::click_and_drag())
                    .on_hover_text(format!("{} · {:.2} s", action_name(&m.action), m.t));
                let selected = self.timeline.selected_marker == Some(mi);
                painter.rect_filled(Rect::from_center_size(c, egui::vec2(8.0, 14.0)), 2.0, action_color(&m.action));
                if selected {
                    painter.rect_stroke(Rect::from_center_size(c, egui::vec2(10.0, 16.0)), 2.0, Stroke::new(2.0, Color32::WHITE), egui::StrokeKind::Outside);
                }
                if resp.clicked() || resp.drag_started() {
                    self.timeline.selected_marker = Some(mi);
                    self.timeline.selected_key = None;
                }
                if resp.dragged() && !playing_game {
                    marker_moved = Some((mi, resp.drag_delta().x / lane.width() * duration));
                }
            }

            // one lane per animated property
            for (ti, track) in clip.tracks.iter().enumerate() {
                let (row, _) = ui.allocate_exact_size(egui::vec2(width, row_h), Sense::hover());
                let lane = Rect::from_min_size(row.left_top() + egui::vec2(label_w, 0.0), egui::vec2(lane_w, row_h));
                let x_btn = Rect::from_min_size(row.left_top() + egui::vec2(2.0, 2.0), egui::vec2(16.0, 16.0));
                if ui.put(x_btn, egui::Button::new("✖").small().frame(false)).on_hover_text(tr!("Remove this track", "Remover esta trilha")).clicked() {
                    remove_track = Some(ti);
                }
                let label = format!("{} · {}", self.entity_label(track.entity), property_name(track.property));
                let missing = self.scene.get(track.entity).is_none();
                painter.with_clip_rect(Rect::from_min_max(row.left_top(), Pos2::new(lane.left() - 4.0, row.bottom()))).text(
                    row.left_center() + egui::vec2(22.0, 0.0),
                    Align2::LEFT_CENTER,
                    label,
                    FontId::proportional(12.5),
                    if missing { Color32::from_rgb(240, 110, 110) } else { Color32::from_gray(210) },
                );
                painter.rect_filled(lane.shrink2(egui::vec2(0.0, 1.0)), 2.0, Color32::from_rgb(34, 36, 42));
                if let (Some(a), Some(b)) = (track.keys.first(), track.keys.last()) {
                    let y = lane.center().y;
                    painter.line_segment([Pos2::new(x_of(lane, a.t), y), Pos2::new(x_of(lane, b.t), y)], Stroke::new(2.0, Color32::from_gray(90)));
                }
                for (ki, key) in track.keys.iter().enumerate() {
                    let c = Pos2::new(x_of(lane, key.t), lane.center().y);
                    let resp = ui
                        .interact(Rect::from_center_size(c, egui::vec2(14.0, row_h)), ui.id().with(("key", ti, ki)), Sense::click_and_drag())
                        .on_hover_text(format!("{:.2} s", key.t));
                    let selected = self.timeline.selected_key == Some((ti, ki)) || self.timeline.extra_keys.contains(&(ti, ki));
                    diamond(&painter, c, 6.0, if selected { ACCENT } else { Color32::from_rgb(230, 190, 90) }, selected);
                    let shift = crate::input::click_modifiers(ui.ctx()).shift;
                    if resp.clicked() && shift {
                        if let Some(p) = self.timeline.extra_keys.iter().position(|k| *k == (ti, ki)) {
                            self.timeline.extra_keys.remove(p);
                        } else if self.timeline.selected_key.is_none() {
                            self.timeline.selected_key = Some((ti, ki));
                        } else if self.timeline.selected_key != Some((ti, ki)) {
                            self.timeline.extra_keys.push((ti, ki));
                        }
                        self.timeline.selected_marker = None;
                    } else if (resp.clicked() || resp.drag_started()) && !selected {
                        self.timeline.selected_key = Some((ti, ki));
                        self.timeline.extra_keys.clear();
                        self.timeline.selected_marker = None;
                    } else if resp.clicked() {
                        self.timeline.selected_key = Some((ti, ki));
                        self.timeline.extra_keys.clear();
                    }
                    if resp.dragged() && !playing_game {
                        key_moved = Some((ti, ki, resp.drag_delta().x / lane.width() * duration));
                    }
                    if resp.drag_stopped() {
                        resort = true;
                    }
                    if resp.double_clicked() && !playing_game {
                        seek = Some(key.t);
                    }
                }
            }

            // playhead across all lanes
            let x = x_of(lane0, self.timeline.time);
            let bottom = ui.min_rect().bottom();
            painter.line_segment([Pos2::new(x, lane0.top()), Pos2::new(x, bottom)], Stroke::new(1.5, playhead));
            painter.add(egui::Shape::convex_polygon(
                vec![Pos2::new(x - 5.0, lane0.top()), Pos2::new(x + 5.0, lane0.top()), Pos2::new(x, lane0.top() + 8.0)],
                playhead,
                Stroke::NONE,
            ));
        });
        }

        if let Some(ti) = remove_track {
            self.scene.animations[ci].tracks.remove(ti);
            self.timeline.selected_key = None;
        }
        if let Some((ti, ki, dt)) = key_moved {
            let mut picked = self.timeline.picked();
            if !picked.contains(&(ti, ki)) {
                picked = vec![(ti, ki)];
            }
            for (ti, ki) in picked {
                if let Some(k) = self.scene.animations[ci].tracks.get_mut(ti).and_then(|t| t.keys.get_mut(ki)) {
                    k.t = (k.t + dt).clamp(0.0, duration);
                }
            }
        }
        if let Some((mi, dt)) = marker_moved {
            if let Some(m) = self.scene.animations[ci].markers.get_mut(mi) {
                m.t = (m.t + dt).clamp(0.0, duration);
            }
        }
        if resort {
            // keep all tracks' keys in time order, and the selection on the same key
            self.timeline.extra_keys.clear();
            let sel = self.timeline.selected_key;
            for (ti, track) in self.scene.animations[ci].tracks.iter_mut().enumerate() {
                if sel.map(|(st, _)| st == ti).unwrap_or(false) {
                    let ki = sel.unwrap().1;
                    let t = track.keys.get(ki).map(|k| k.t);
                    track.sort();
                    self.timeline.selected_key = t.and_then(|t| track.keys.iter().position(|k| k.t == t)).map(|k| (ti, k));
                } else {
                    track.sort();
                }
            }
        }
        if let Some(t) = seek {
            self.tell_lost_changes();
            self.timeline_seek(t);
            self.timeline.sound = None;
        }

        // ------------------------------------------------------------ details of the selection
        ui.separator();
        let sounds: Vec<String> = SOUND_EXTS.iter().flat_map(|x| project::list_files(&self.project_dir, x)).collect();
        if let Some((ti, ki)) = self.timeline.selected_key {
            let mut delete = false;
            let mut clip = std::mem::replace(&mut self.scene.animations[ci], Clip::new(""));
            if let Some(track) = clip.tracks.get_mut(ti) {
                let property = track.property;
                if let Some(key) = track.keys.get_mut(ki) {
                    ui.add_enabled_ui(!playing_game, |ui| {
                        ui.horizontal_wrapped(|ui| {
                            ui.label(RichText::new(property_name(property)).strong());
                            ui.label(tr!("Time", "Tempo"));
                            ui.add(crate::panels::num(&mut key.t).speed(0.01).range(0.0..=duration).suffix(" s"));
                            ui.label(tr!("Value", "Valor"));
                            if property == Property::Color {
                                crate::panels::color_edit(ui, &mut key.value);
                            } else {
                                let speed = if matches!(property, Property::Morph(_)) { 0.01 } else { 0.05 };
                                for value in key.value.iter_mut().take(property.parts().len()) {
                                    ui.add(crate::panels::num(value).speed(speed).max_decimals(3));
                                }
                            }
                            ui.label(tr!("Then", "Depois"));
                            egui::ComboBox::from_id_salt("ease").selected_text(ease_name(key.ease)).show_ui(ui, |ui| {
                                for e in Ease::ALL {
                                    ui.selectable_value(&mut key.ease, e, ease_name(e));
                                }
                            });
                            if key.ease == Ease::Curve {
                                for (i, h) in key.handles.iter_mut().enumerate() {
                                    let range = if i % 2 == 0 { 0.0..=1.0 } else { -1.0..=2.0 };
                                    ui.add(crate::panels::num(h).speed(0.01).range(range).max_decimals(2));
                                }
                                if !self.timeline.curves && ui.small_button(tr!("Edit in Curves", "Editar em Curvas")).clicked() {
                                    self.timeline.curves = true;
                                }
                            }
                            if ui.button(tr!("🗑 Delete key", "🗑 Excluir chave")).clicked() {
                                delete = true;
                            }
                        });
                    });
                }
                if delete {
                    track.keys.remove(ki);
                    self.timeline.selected_key = None;
                    self.timeline.extra_keys.clear();
                }
            }
            self.scene.animations[ci] = clip;
        } else if let Some(mi) = self.timeline.selected_marker {
            let mut delete = false;
            let clip_names: Vec<String> =
                self.scene.animations.iter().enumerate().filter(|(i, _)| *i != ci).map(|(_, c)| c.name.clone()).collect();
            let mut mouth: Option<(u64, Name)> = None;
            let mut clip = std::mem::replace(&mut self.scene.animations[ci], Clip::new(""));
            if let Some(marker) = clip.markers.get_mut(mi) {
                ui.add_enabled_ui(!playing_game, |ui| {
                    ui.horizontal_wrapped(|ui| {
                        ui.label(RichText::new(action_name(&marker.action)).strong().color(action_color(&marker.action)));
                        ui.label(tr!("Time", "Tempo"));
                        ui.add(crate::panels::num(&mut marker.t).speed(0.01).range(0.0..=duration).suffix(" s"));
                        match &mut marker.action {
                            Action::Send { entity, event, arg } => {
                                ui.label(tr!("Send to", "Enviar para"));
                                self.entity_combo(ui, "send_to", entity, false);
                                ui.label(tr!("event", "evento"));
                                ui.add(egui::TextEdit::singleline(event).desired_width(110.0))
                                    .on_hover_text(tr!("Runs `on <event>()` in that object's script", "Executa `on <evento>()` no script daquele objeto"));
                                ui.label(tr!("argument", "argumento"));
                                ui.add(egui::TextEdit::singleline(arg).desired_width(90.0));
                            }
                            Action::Sound { file, volume, channel, on } => {
                                let shown = if file.is_empty() { tr!("(choose)", "(escolha)") } else { file.clone() };
                                egui::ComboBox::from_id_salt("sound").selected_text(shown).show_ui(ui, |ui| {
                                    for f in &sounds {
                                        ui.selectable_value(file, f.clone(), f);
                                    }
                                });
                                ui.label(tr!("Volume", "Volume"));
                                ui.add(crate::panels::num(volume).speed(0.02).range(0.0..=2.0));
                                crate::sound::channel_combo(ui, "marker_channel", channel);
                                ui.label(tr!("From", "De"));
                                let from = on.map_or_else(|| tr!("(everywhere)", "(todo lugar)"), |id| self.entity_label(id));
                                egui::ComboBox::from_id_salt("sound_from").selected_text(from).width(130.0).show_ui(ui, |ui| {
                                    ui.selectable_value(on, None, tr!("(everywhere)", "(todo lugar)"));
                                    for e in &self.scene.entities {
                                        ui.selectable_value(on, Some(e.id), format!("{}  #{}", e.name, e.id));
                                    }
                                });
                                let button = ui.add_enabled(!file.is_empty(), egui::Button::new(tr!("☺ Mouth…", "☺ Boca…")));
                                let button = button.on_hover_text(tr!(
                                    "A mouth that follows this voice: gives keys to the morph that opens it, from how loud the recording is",
                                    "Uma boca que acompanha esta voz: dá chaves ao morph que a abre, pelo volume da gravação"
                                ));
                                egui::Popup::menu(&button).close_behavior(egui::PopupCloseBehavior::CloseOnClickOutside).show(|ui| {
                                    mouth = self.mouth_menu(ui);
                                });
                            }
                            Action::Camera { entity } => {
                                ui.label(tr!("Switch to", "Trocar para"));
                                self.entity_combo(ui, "cam_to", entity, true);
                            }
                            Action::Hud { text } => {
                                ui.label(tr!("Text", "Texto"));
                                ui.add(egui::TextEdit::singleline(text).desired_width(260.0));
                            }
                            Action::Broadcast { event, arg } => {
                                ui.label(tr!("event", "evento"));
                                ui.add(egui::TextEdit::singleline(event).desired_width(110.0))
                                    .on_hover_text(tr!("Runs `on <event>()` in every script of the scene", "Executa `on <evento>()` em todos os scripts da cena"));
                                ui.label(tr!("argument", "argumento"));
                                ui.add(egui::TextEdit::singleline(arg).desired_width(90.0));
                            }
                            Action::Qte { id, kind, keys, count, hold, seconds } => {
                                use crate::qte::QteKind;
                                let kind_name = |k: QteKind| match k {
                                    QteKind::Press => tr!("Press once", "Apertar uma vez"),
                                    QteKind::Mash => tr!("Press many times", "Apertar várias vezes"),
                                    QteKind::Hold => tr!("Hold", "Segurar"),
                                    QteKind::Sequence => tr!("Sequence", "Sequência"),
                                };
                                ui.label(tr!("Name", "Nome"));
                                ui.add(egui::TextEdit::singleline(id).desired_width(80.0))
                                    .on_hover_text(tr!(
                                        "Scripts receive `on qte_success(name)` or `on qte_fail(name)`. The clip waits for the answer.",
                                        "Os scripts recebem `on qte_success(nome)` ou `on qte_fail(nome)`. O clipe espera a resposta."
                                    ));
                                egui::ComboBox::from_id_salt("qte_kind").selected_text(kind_name(*kind)).show_ui(ui, |ui| {
                                    for k in QteKind::ALL {
                                        ui.selectable_value(kind, k, kind_name(k));
                                    }
                                });
                                ui.label(if *kind == QteKind::Sequence { tr!("Keys", "Teclas") } else { tr!("Key", "Tecla") });
                                ui.add(egui::TextEdit::singleline(keys).desired_width(90.0))
                                    .on_hover_text(tr!(
                                        "Key names: e, space, enter, up, mouse_left... For a sequence, separate them with spaces: w a d",
                                        "Nomes das teclas: e, space, enter, up, mouse_left... Em uma sequência, separe com espaços: w a d"
                                    ));
                                match kind {
                                    QteKind::Mash => {
                                        ui.label(tr!("Presses", "Apertos"));
                                        ui.add(crate::panels::num(count).range(1..=200));
                                    }
                                    QteKind::Hold => {
                                        ui.label(tr!("Hold for", "Segurar por"));
                                        ui.add(crate::panels::num(hold).speed(0.05).range(0.1..=30.0).suffix(" s"));
                                    }
                                    _ => {}
                                }
                                ui.label(tr!("Time limit", "Tempo limite"));
                                ui.add(crate::panels::num(seconds).speed(0.05).range(0.2..=60.0).suffix(" s"));
                            }
                            Action::Play { clip: target } => {
                                let shown = if target.is_empty() { tr!("(choose)", "(escolha)") } else { target.clone() };
                                egui::ComboBox::from_id_salt("play_clip").selected_text(shown).show_ui(ui, |ui| {
                                    for name in &clip_names {
                                        ui.selectable_value(target, name.clone(), name);
                                    }
                                });
                            }
                            Action::TimeScale { scale } => {
                                ui.label(tr!("Speed", "Velocidade"));
                                ui.add(crate::panels::num(scale).speed(0.02).range(0.0..=4.0).suffix("x"))
                                    .on_hover_text(tr!("1 is normal, 0.3 is slow motion. Add another event to bring it back to 1.", "1 é normal, 0.3 é câmera lenta. Adicione outro evento para voltar a 1."));
                            }
                            Action::Video { file } => {
                                ui.label(tr!("File", "Arquivo"));
                                ui.add(egui::TextEdit::singleline(file).desired_width(220.0).hint_text("videos/intro.cryovid"))
                                    .on_hover_text(tr!(
                                        "A video of the project (File > Import video converts .mp4, .mov, .webm...). The game and this clip wait until it ends; Enter skips it.",
                                        "Um vídeo do projeto (Arquivo > Importar vídeo converte .mp4, .mov, .webm...). O jogo e este clipe esperam até ele acabar; Enter pula."
                                    ));
                                let videos = crate::project::list_files(&self.project_dir.join("videos"), crate::video::EXT);
                                if !videos.is_empty() {
                                    ui.menu_button("▾", |ui| {
                                        for v in videos {
                                            if ui.button(&v).clicked() {
                                                *file = format!("videos/{v}");
                                                ui.close();
                                            }
                                        }
                                    });
                                }
                            }
                            Action::Subtitle { text, seconds } => {
                                ui.label(tr!("Text", "Texto"));
                                ui.add(egui::TextEdit::singleline(text).desired_width(280.0));
                                ui.add(crate::panels::num(seconds).speed(0.05).range(0.2..=30.0).suffix(" s"));
                            }
                            Action::Fade { to, seconds } => {
                                let mut black = *to > 0.5;
                                egui::ComboBox::from_id_salt("fade_to")
                                    .selected_text(if black { tr!("to black", "para preto") } else { tr!("from black", "de volta do preto") })
                                    .show_ui(ui, |ui| {
                                        ui.selectable_value(&mut black, true, tr!("to black", "para preto"));
                                        ui.selectable_value(&mut black, false, tr!("from black", "de volta do preto"));
                                    });
                                *to = if black { 1.0 } else { 0.0 };
                                ui.add(crate::panels::num(seconds).speed(0.05).range(0.0..=10.0).suffix(" s"));
                            }
                        }
                        if ui.button(tr!("🗑 Delete event", "🗑 Excluir evento")).clicked() {
                            delete = true;
                        }
                    });
                });
            }
            if let (Some((id, morph)), Some(Marker { t, action: Action::Sound { file, .. } })) = (mouth, clip.markers.get(mi).cloned()) {
                self.follow_voice(&mut clip, t, &file, id, morph);
            }
            if delete && mi < clip.markers.len() {
                clip.markers.remove(mi);
                self.timeline.selected_marker = None;
            }
            self.scene.animations[ci] = clip;
        } else {
            ui.label(
                RichText::new(tr!(
                    "Drag the ruler to move through time. Click a key or an event to edit it; drag it to change its time.",
                    "Arraste a régua para percorrer o tempo. Clique em uma chave ou evento para editar; arraste para mudar o tempo."
                ))
                .weak()
                .small(),
            );
        }
    }
}

const COMPONENT_COLORS: [Color32; 3] = [Color32::from_rgb(235, 95, 95), Color32::from_rgb(110, 210, 110), Color32::from_rgb(100, 150, 245)];

impl State {
    /// The Curves view: the values of one track over time. Keys drag in time and value, and
    /// a key with a Curve ease shows the two handles of its stretch. Returns a time to seek to.
    fn curve_view(&mut self, ui: &mut egui::Ui, ci: usize, duration: f32, playhead: Color32) -> Option<f32> {
        let playing_game = self.playing();
        let clip = &self.scene.animations[ci];
        if clip.tracks.is_empty() {
            ui.label(RichText::new(tr!("No track yet: add a key first.", "Nenhuma trilha ainda: adicione uma chave primeiro.")).weak());
            return None;
        }
        let mut ti = self.timeline.selected_key.map(|k| k.0).unwrap_or(0).min(clip.tracks.len() - 1);
        let mut seek = None;
        ui.horizontal(|ui| {
            ui.label(tr!("Track", "Trilha"));
            egui::ComboBox::from_id_salt("curve_track")
                .selected_text(format!("{} · {}", self.entity_label(clip.tracks[ti].entity), property_name(clip.tracks[ti].property)))
                .show_ui(ui, |ui| {
                    for (i, t) in clip.tracks.iter().enumerate() {
                        if ui.selectable_label(i == ti, format!("{} · {}", self.entity_label(t.entity), property_name(t.property))).clicked() {
                            ti = i;
                        }
                    }
                });
            for (name, color) in clip.tracks[ti].property.parts().iter().zip(COMPONENT_COLORS).filter(|(name, _)| !name.is_empty()) {
                ui.label(RichText::new(*name).color(color).strong());
            }
            ui.label(RichText::new(tr!("Drag keys · the round handles shape a Curve key", "Arraste as chaves · as alças redondas moldam uma chave Curva")).weak().small());
        });
        if self.timeline.selected_key.map(|k| k.0) != Some(ti) {
            self.timeline.selected_key = (!clip.tracks[ti].keys.is_empty()).then_some((ti, 0));
            self.timeline.extra_keys.clear();
        }
        let track = clip.tracks[ti].clone();
        let n = track.property.parts().len();

        let size = egui::vec2(ui.available_width(), (ui.available_height() - 34.0).max(90.0));
        let (rect, bg) = ui.allocate_exact_size(size, Sense::click_and_drag());
        let p = ui.painter_at(rect);
        p.rect_filled(rect, 3.0, Color32::from_rgb(26, 27, 32));
        let plot = rect.shrink2(egui::vec2(36.0, 12.0));

        // value range: the keys and the curve between them
        let samples: Vec<[f32; 3]> = (0..=160).map(|i| track.sample(i as f32 / 160.0 * duration).unwrap_or([0.0; 3])).collect();
        let (mut lo, mut hi) = (f32::INFINITY, f32::NEG_INFINITY);
        for v in samples.iter().chain(track.keys.iter().map(|k| &k.value)) {
            for c in 0..n {
                lo = lo.min(v[c]);
                hi = hi.max(v[c]);
            }
        }
        if !lo.is_finite() || hi - lo < 1e-3 {
            lo -= 1.0;
            hi += 1.0;
        }
        let pad = (hi - lo) * 0.12;
        let (lo, hi) = (lo - pad, hi + pad);
        let x_of = |t: f32| plot.left() + t / duration * plot.width();
        let y_of = |v: f32| plot.bottom() - (v - lo) / (hi - lo) * plot.height();
        let t_of = |x: f32| ((x - plot.left()) / plot.width() * duration).clamp(0.0, duration);
        let dv_of = |dy: f32| -dy / plot.height() * (hi - lo);

        // grid
        for i in 0..=4 {
            let v = lo + (hi - lo) * i as f32 / 4.0;
            let y = y_of(v);
            p.line_segment([Pos2::new(plot.left(), y), Pos2::new(plot.right(), y)], Stroke::new(1.0, Color32::from_gray(40)));
            p.text(Pos2::new(rect.left() + 2.0, y), Align2::LEFT_CENTER, format!("{v:.2}"), FontId::monospace(9.5), Color32::GRAY);
        }
        let mut t = 0.0;
        let step = [0.1, 0.25, 0.5, 1.0, 2.0, 5.0, 10.0, 30.0].into_iter().find(|s| plot.width() / (duration / s) >= 50.0).unwrap_or(60.0);
        while t <= duration + 1e-4 {
            let x = x_of(t);
            p.line_segment([Pos2::new(x, plot.top()), Pos2::new(x, plot.bottom())], Stroke::new(1.0, Color32::from_gray(36)));
            let (at, align) = if x + 26.0 > plot.right() { (x - 2.0, Align2::RIGHT_TOP) } else { (x + 2.0, Align2::LEFT_TOP) };
            p.text(Pos2::new(at, plot.bottom() + 1.0), align, tick_label(t, step), FontId::monospace(9.5), Color32::GRAY);
            t += step;
        }
        // curves
        for c in 0..n {
            let pts: Vec<Pos2> = samples.iter().enumerate().map(|(i, v)| Pos2::new(x_of(i as f32 / 160.0 * duration), y_of(v[c]))).collect();
            p.add(egui::Shape::line(pts, Stroke::new(1.8, COMPONENT_COLORS[c])));
        }

        // keys
        let mut edits: Vec<(usize, Option<f32>, Option<(usize, f32)>)> = vec![];
        for (ki, k) in track.keys.iter().enumerate() {
            for c in 0..n {
                let pos = Pos2::new(x_of(k.t), y_of(k.value[c]));
                let resp = ui.interact(Rect::from_center_size(pos, egui::vec2(12.0, 12.0)), ui.id().with(("ck", ti, ki, c)), Sense::click_and_drag()).on_hover_text(format!("{:.2} s · {:.3}", k.t, k.value[c]));
                let sel = self.timeline.selected_key == Some((ti, ki));
                diamond(&p, pos, 5.5, if sel { ACCENT } else { COMPONENT_COLORS[c] }, sel);
                if resp.clicked() || resp.drag_started() {
                    self.timeline.selected_key = Some((ti, ki));
                    self.timeline.extra_keys.clear();
                }
                if resp.double_clicked() {
                    seek = Some(k.t);
                }
                if resp.dragged() && !playing_game {
                    let d = resp.drag_delta();
                    let free_time = !ui.input(|i| i.modifiers.shift); // Shift: value only
                    edits.push((ki, free_time.then(|| d.x / plot.width() * duration), Some((c, dv_of(d.y)))));
                }
            }
        }
        // handles of the selected Curve key
        let mut handle_edit: Option<(usize, [f32; 4])> = None;
        if let Some((sti, ki)) = self.timeline.selected_key.filter(|k| k.0 == ti) {
            if let (Some(a), Some(b)) = (track.keys.get(ki), track.keys.get(ki + 1)) {
                if a.ease == Ease::Curve {
                    // shown on the component that changes the most
                    let c = (0..n).max_by(|x, y| (b.value[*x] - a.value[*x]).abs().total_cmp(&(b.value[*y] - a.value[*y]).abs())).unwrap_or(0);
                    let dv = b.value[c] - a.value[c];
                    let span = (b.t - a.t).max(1e-4);
                    let h = a.handles;
                    let to_screen = |hx: f32, hy: f32| Pos2::new(x_of(a.t + hx * span), y_of(a.value[c] + hy * if dv.abs() < 1e-4 { 1.0 } else { dv }));
                    let (p0, p3) = (to_screen(0.0, 0.0), to_screen(1.0, 1.0));
                    let (h1, h2) = (to_screen(h[0], h[1]), to_screen(h[2], h[3]));
                    let mut nh = h;
                    for (i, (from, pos)) in [(p0, h1), (p3, h2)].into_iter().enumerate() {
                        p.line_segment([from, pos], Stroke::new(1.0, Color32::from_gray(200)));
                        p.circle_filled(pos, 5.0, Color32::WHITE);
                        let resp = ui.interact(Rect::from_center_size(pos, egui::vec2(14.0, 14.0)), ui.id().with(("handle", sti, ki, i)), Sense::drag());
                        if resp.dragged() && !playing_game {
                            let d = resp.drag_delta();
                            nh[i * 2] = (nh[i * 2] + d.x / plot.width() * duration / span).clamp(0.0, 1.0);
                            let unit = if dv.abs() < 1e-4 { 1.0 } else { dv };
                            nh[i * 2 + 1] = (nh[i * 2 + 1] + dv_of(d.y) / unit).clamp(-1.0, 2.0);
                        }
                    }
                    if nh != h {
                        handle_edit = Some((ki, nh));
                    }
                }
            }
        }
        // playhead
        let x = x_of(self.timeline.time);
        p.line_segment([Pos2::new(x, plot.top()), Pos2::new(x, plot.bottom())], Stroke::new(1.5, playhead));
        if (bg.clicked() || bg.dragged()) && !playing_game {
            if let Some(pp) = bg.interact_pointer_pos() {
                seek = Some(t_of(pp.x));
                self.timeline.previewing = false;
            }
        }

        let edited = !edits.is_empty() || handle_edit.is_some();
        let tr = &mut self.scene.animations[ci].tracks[ti];
        for (ki, dt, dv) in edits {
            if let Some(k) = tr.keys.get_mut(ki) {
                if let Some(dt) = dt {
                    k.t = (k.t + dt).clamp(0.0, duration);
                }
                if let Some((c, dv)) = dv {
                    k.value[c] += dv;
                }
            }
        }
        if let Some((ki, h)) = handle_edit {
            if let Some(k) = tr.keys.get_mut(ki) {
                k.handles = h;
            }
        }
        if bg.drag_stopped() || ui.input(|i| i.pointer.any_released()) {
            let t = self.timeline.selected_key.and_then(|(_, ki)| tr.keys.get(ki).map(|k| k.t));
            tr.sort();
            if let Some(t) = t {
                self.timeline.selected_key = tr.keys.iter().position(|k| k.t == t).map(|k| (ti, k));
            }
        }
        // the scene shows what is edited
        seek.or((edited && !playing_game).then_some(self.timeline.time))
    }

    /// The path the selected object follows in the Timeline's clip, drawn in the Scene view.
    pub fn motion_path(&self, painter: &egui::Painter, vp: glam::Mat4, rect: Rect) {
        if self.timeline.hide_path {
            return;
        }
        let (Some(id), Some(clip)) = (self.selected, self.scene.animations.get(self.timeline.clip)) else { return };
        let Some(track) = clip.tracks.iter().find(|t| t.entity == id && t.property == Property::Position) else { return };
        if track.keys.len() < 2 {
            return;
        }
        let parent = self.scene.parent_matrix(id);
        let to_screen = |v: [f32; 3]| crate::viewport::project(vp, rect, parent.transform_point3(glam::Vec3::from_array(v)));
        let d = clip.duration.max(0.01);
        let n = 120;
        let pts: Vec<Option<Pos2>> = (0..=n).map(|i| track.sample(i as f32 / n as f32 * d).and_then(to_screen)).collect();
        for (i, w) in pts.windows(2).enumerate() {
            if let (Some(a), Some(b)) = (w[0], w[1]) {
                // brighter up to the playhead
                let done = (i as f32 / n as f32) * d <= self.timeline.time;
                let col = if done { Color32::from_rgb(255, 200, 90) } else { Color32::from_rgba_unmultiplied(255, 200, 90, 110) };
                painter.line_segment([a, b], Stroke::new(2.0, col));
            }
        }
        // a tick every tenth of a second shows where the motion is fast or slow
        let mut t = 0.0;
        while t <= d {
            if let Some(p) = track.sample(t).and_then(to_screen) {
                painter.circle_filled(p, 1.6, Color32::from_rgb(255, 230, 170));
            }
            t += 0.1;
        }
        for k in &track.keys {
            if let Some(p) = to_screen(k.value) {
                diamond(painter, p, 5.0, Color32::from_rgb(230, 190, 90), false);
            }
        }
    }
}
