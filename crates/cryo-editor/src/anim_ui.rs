//! Editor UI for skeletal animation: the Inspector rows (mix, layers, Animator, IK) and the
//! Animator graph window.

use crate::anim::Name;
use crate::animator::{Animator, BlendPoint, Cond, Op, Param, ParamKind, State as AState, Transition};
use crate::app::{State, ACCENT};
use crate::scene::{AnimLayer, MeshRenderer};
use eframe::egui::{self, Align2, Color32, FontId, Pos2, Rect, RichText, Sense, Stroke, Vec2};

/// The Animator graph being edited.
#[derive(Default)]
pub struct GraphUi {
    pub entity: u64,
    pub selected: Sel,
    /// Drawing a new transition from this state: the next state clicked is its target.
    pub linking: Option<Option<usize>>,
    pub pan: Vec2,
}

#[derive(Default, Clone, Copy, PartialEq)]
pub enum Sel {
    #[default]
    None,
    State(usize),
    Transition(usize),
}

fn combo_text(ui: &mut egui::Ui, salt: impl std::hash::Hash + std::fmt::Debug, value: &mut String, options: &[String], none: &str) {
    let shown = if value.is_empty() { none.to_string() } else { value.clone() };
    egui::ComboBox::from_id_salt(salt).selected_text(shown).width(130.0).show_ui(ui, |ui| {
        if ui.selectable_label(value.is_empty(), none).clicked() {
            value.clear();
        }
        for o in options {
            if ui.selectable_label(value == o, o).clicked() {
                *value = o.clone();
            }
        }
    });
}

fn row(ui: &mut egui::Ui, label: impl Into<String>, add: impl FnOnce(&mut egui::Ui)) {
    ui.horizontal(|ui| {
        ui.add_sized([92.0, 18.0], egui::Label::new(RichText::new(label.into()).weak()).truncate());
        add(ui);
    });
}

/// With more morphs than this, a field picks the ones to see.
const MANY: usize = 12;

/// The field that picks names by a piece of them. What is written lives as long as the interface.
fn sieve(ui: &mut egui::Ui, count: usize) -> String {
    let id = ui.id().with("sieve");
    let mut text: String = ui.data(|d| d.get_temp(id)).unwrap_or_default();
    if count > MANY {
        ui.add(egui::TextEdit::singleline(&mut text).hint_text(tr!("Filter…", "Filtrar…")).desired_width(f32::INFINITY));
        ui.data_mut(|d| d.insert_temp(id, text.clone()));
    }
    text.trim().to_lowercase()
}

/// The morphs of a model, each one with how much of it there is now. What is set here wins over the
/// clips, until it is given back to them.
pub fn morph_rows(ui: &mut egui::Ui, m: &mut MeshRenderer, sk: &crate::skel::Skeleton) {
    let count = sk.morphs.len();
    let tip = tr!(
        "Shapes that the mesh turns into: a smile, a blink, a dent. Blender calls them shape keys. Scripts: self.set_morph(\"Smile\", 1, 0.3); the Timeline has them too.",
        "Formas em que a malha se transforma: um sorriso, uma piscada, um amassado. O Blender as chama de shape keys. Scripts: self.set_morph(\"Smile\", 1, 0.3); a Linha do tempo também as tem."
    );
    let title = RichText::new(tr!("Morphs ({count})", "Morphs ({count})")).strong();
    let open = egui::CollapsingHeader::new(title).id_salt("morphs").default_open(count <= MANY).show(ui, |ui| {
        let wanted = sieve(ui, count);
        let clips = if sk.clips.is_empty() { tr!("Back to rest", "Volta ao repouso") } else { tr!("Leaves it to the clips", "Deixa para as animações") };
        let now = crate::pose::morphs(sk, m);
        for (morph, now) in sk.morphs.iter().zip(now).filter(|(morph, _)| morph.name.to_lowercase().contains(&wanted)) {
            let by_hand = m.morphs.contains_key(&morph.name);
            ui.horizontal(|ui| {
                let name = RichText::new(&morph.name);
                let name = egui::Label::new(if by_hand { name.strong() } else { name.weak() }).truncate();
                ui.add_sized([78.0, 18.0], name).on_hover_text(&morph.name);
                // (room for the number, and for the button that comes after it)
                ui.spacing_mut().slider_width = (ui.available_width() - 82.0).clamp(24.0, 160.0);
                let mut weight = now;
                let slider = egui::Slider::new(&mut weight, 0.0..=1.0).clamping(egui::SliderClamping::Never).max_decimals(2);
                if ui.add(slider).changed() {
                    m.anim.turns.retain(|t| t.morph != morph.name);
                    m.morphs.insert(morph.name.clone(), weight);
                }
                if by_hand && ui.small_button("✖").on_hover_text(&clips).clicked() {
                    m.morphs.remove(&morph.name);
                }
            });
        }
        // (names of another model, left from before)
        m.morphs.retain(|name, _| sk.morph(name).is_some());
        if m.morphs.len() > 1 && ui.small_button(tr!("✖ All", "✖ Todos")).on_hover_text(clips).clicked() {
            m.morphs.clear();
        }
    });
    open.header_response.on_hover_text(tip);
}

/// Picks morphs to record keys of: one, or all those that were set by hand and have none.
pub fn morph_menu(ui: &mut egui::Ui, morphs: &[(Name, f32)], by_hand: &[Name]) -> Vec<Name> {
    ui.set_min_width(170.0);
    let mut picked = vec![];
    if by_hand.len() > 1 && ui.button(tr!("The {} set by hand", "Os {} postos à mão", by_hand.len())).clicked() {
        picked.extend(by_hand);
    }
    let wanted = sieve(ui, morphs.len());
    egui::ScrollArea::vertical().max_height(280.0).show(ui, |ui| {
        for (name, weight) in morphs.iter().filter(|(name, _)| name.text().to_lowercase().contains(&wanted)) {
            let text = RichText::new(name.text());
            let text = if by_hand.contains(name) { text.color(ACCENT) } else { text };
            if ui.add(egui::Button::new(text).shortcut_text(format!("{weight:.2}"))).clicked() {
                picked.push(*name);
            }
        }
    });
    if !picked.is_empty() {
        ui.close();
    }
    picked
}

/// Rows of the Mesh component for a rigged model. Returns true when "Edit graph" is clicked.
pub fn rig_rows(ui: &mut egui::Ui, m: &mut MeshRenderer, clips: &[String], bones: &[String]) -> bool {
    let mut open_graph = false;
    let rest = tr!("(rest pose)", "(pose parada)");
    if m.animator.is_none() {
        row(ui, tr!("Animation", "Animação"), |ui| {
            let mut clip = m.animation.clone();
            combo_text(ui, "skel_anim", &mut clip, clips, &rest);
            if clip != m.animation {
                m.play_animation(&clip, false);
            }
        });
        row(ui, tr!("Speed", "Velocidade"), |ui| {
            ui.add(crate::panels::num(&mut m.anim_speed).speed(0.02).range(-4.0..=4.0).suffix("x"));
            ui.checkbox(&mut m.anim_loop, tr!("Loop", "Repetir"));
        });
        row(ui, tr!("Mix with", "Misturar com"), |ui| {
            combo_text(ui, "blend_clip", &mut m.blend_clip, clips, &tr!("(nothing)", "(nada)"));
            if !m.blend_clip.is_empty() {
                ui.add(egui::Slider::new(&mut m.blend, 0.0..=1.0).show_value(true))
                    .on_hover_text(tr!("0 = only the main clip, 1 = only this one. Both play in step (walk / run).", "0 = só o clipe principal, 1 = só este. Os dois tocam no mesmo passo (andar / correr)."));
            }
        });
    }

    ui.checkbox(&mut m.root_motion, tr!("Root motion", "Root motion (o clipe move o personagem)")).on_hover_text(tr!(
        "The clip moves the character: how far the hips travel on the ground moves the entity (or its first parent with Physics) instead of the model drifting away from it",
        "O clipe move o personagem: o quanto o quadril anda no chão move a entidade (ou o primeiro pai com Física), em vez de o modelo se afastar dela"
    ));

    // ---- layers
    ui.horizontal(|ui| {
        ui.label(RichText::new(tr!("Layers", "Camadas")).strong()).on_hover_text(tr!(
            "Clips played over the main one, on the whole body or on one branch (an attack on the arms while the legs keep walking). Scripts: self.layer(\"Attack1\", 1, \"Chest\").",
            "Clipes tocados por cima do principal, no corpo todo ou em um ramo (um ataque nos braços enquanto as pernas continuam andando). Scripts: self.layer(\"Attack1\", 1, \"Chest\")."
        ));
        if ui.small_button(tr!("+ Layer", "+ Camada")).clicked() {
            m.layers.push(AnimLayer::new(clips.first().map(|s| s.as_str()).unwrap_or("")));
        }
    });
    let mut remove = None;
    for (i, l) in m.layers.iter_mut().enumerate() {
        egui::Frame::group(ui.style()).inner_margin(4.0).show(ui, |ui| {
            ui.horizontal(|ui| {
                combo_text(ui, ("layer_clip", i), &mut l.clip, clips, &tr!("(choose)", "(escolha)"));
                if ui.small_button("🗑").clicked() {
                    remove = Some(i);
                }
            });
            row(ui, tr!("Weight", "Peso"), |ui| {
                ui.add(egui::Slider::new(&mut l.weight, 0.0..=1.0));
            });
            row(ui, tr!("Only on", "Só em"), |ui| {
                combo_text(ui, ("layer_mask", i), &mut l.mask, bones, &tr!("(whole body)", "(corpo todo)"));
            });
            ui.horizontal(|ui| {
                ui.checkbox(&mut l.additive, tr!("Add", "Somar")).on_hover_text(tr!(
                    "Adds the layer's motion on top (breathing, recoil, leaning) instead of replacing the pose",
                    "Soma o movimento da camada (respiração, recuo, inclinação) em vez de substituir a pose"
                ));
                ui.checkbox(&mut l.looping, tr!("Loop", "Repetir"));
                ui.add(crate::panels::num(&mut l.speed).speed(0.02).range(-4.0..=4.0).suffix("x"));
            });
        });
    }
    if let Some(i) = remove {
        m.layers.remove(i);
    }

    // ---- animator
    ui.horizontal(|ui| {
        ui.label(RichText::new("Animator").strong()).on_hover_text(tr!(
            "A state machine chooses the clip from parameters set by scripts: self.set_param(\"speed\", 3), self.trigger(\"attack\").",
            "Uma máquina de estados escolhe o clipe pelos parâmetros dos scripts: self.set_param(\"speed\", 3), self.trigger(\"attack\")."
        ));
        match &m.animator {
            None => {
                if ui.small_button(tr!("+ Create from the clips", "+ Criar a partir dos clipes")).clicked() {
                    m.animator = Some(Animator::from_clips(clips));
                    m.anim.machine = Default::default();
                    open_graph = true;
                }
            }
            Some(a) => {
                ui.label(RichText::new(tr!("{} states", "{} estados", a.states.len())).weak());
                if ui.small_button(tr!("Edit graph…", "Editar grafo…")).clicked() {
                    open_graph = true;
                }
                if ui.small_button("🗑").on_hover_text(tr!("Remove the Animator", "Remover o Animator")).clicked() {
                    m.animator = None;
                    m.anim.machine = Default::default();
                }
            }
        }
    });
    if m.animator.is_some() && m.anim.machine.started {
        ui.label(RichText::new(tr!("Now: {}", "Agora: {}", crate::animator::state_name(m))).color(ACCENT).small());
    }

    // ---- inverse kinematics
    egui::CollapsingHeader::new(tr!("Inverse kinematics (IK)", "Cinemática inversa (IK)")).id_salt("ik").default_open(!m.ik.is_off()).show(ui, |ui| {
        let ik = &mut m.ik;
        ui.checkbox(&mut ik.feet, tr!("Feet on the ground", "Pés no chão")).on_hover_text(tr!(
            "Each foot finds the ground under it (slopes, steps) and the hips drop for the lower one",
            "Cada pé encontra o chão embaixo dele (rampas, degraus) e o quadril desce para o pé mais baixo"
        ));
        if ik.feet {
            let auto = tr!("(automatic)", "(automático)");
            row(ui, tr!("Left foot", "Pé esquerdo"), |ui| combo_text(ui, "ik_lf", &mut ik.left_foot, bones, &auto));
            row(ui, tr!("Right foot", "Pé direito"), |ui| combo_text(ui, "ik_rf", &mut ik.right_foot, bones, &auto));
            row(ui, tr!("Ankle height", "Altura do tornozelo"), |ui| {
                ui.add(crate::panels::num(&mut ik.foot_height).speed(0.005).range(0.0..=0.5).suffix(" m"));
            });
            row(ui, tr!("Largest step", "Maior degrau"), |ui| {
                ui.add(crate::panels::num(&mut ik.max_step).speed(0.01).range(0.05..=2.0).suffix(" m"));
            });
        }
        ui.checkbox(&mut ik.look, tr!("Head looks at the target", "Cabeça olha para o alvo")).on_hover_text(tr!(
            "Scripts set the target: self.ik_look(player) or self.ik_look(nil)",
            "Os scripts definem o alvo: self.ik_look(player) ou self.ik_look(nil)"
        ));
        if ik.look {
            row(ui, tr!("Head", "Cabeça"), |ui| combo_text(ui, "ik_head", &mut ik.head, bones, &tr!("(automatic)", "(automático)")));
            row(ui, tr!("Turn limit", "Limite de giro"), |ui| {
                ui.add(crate::panels::num(&mut ik.look_limit).speed(0.5).range(0.0..=180.0).suffix("°"));
            });
        }
        row(ui, tr!("Strength", "Intensidade"), |ui| {
            ui.add(egui::Slider::new(&mut ik.weight, 0.0..=1.0));
        });
        ui.label(RichText::new(tr!("Hands: self.ik_reach(\"left\", point) in a script.", "Mãos: self.ik_reach(\"left\", ponto) em um script.")).weak().small());
    });
    open_graph
}

const BOX: Vec2 = Vec2::new(130.0, 40.0);

fn param_kind_name(k: ParamKind) -> String {
    match k {
        ParamKind::Float => tr!("Number", "Número"),
        ParamKind::Bool => tr!("Yes/no", "Sim/não"),
        ParamKind::Trigger => tr!("Trigger", "Gatilho"),
    }
}

fn op_name(o: Op) -> String {
    match o {
        Op::Greater => ">".into(),
        Op::Less => "<".into(),
        Op::IsTrue => tr!("is true", "é verdadeiro"),
        Op::IsFalse => tr!("is false", "é falso"),
        Op::Triggered => tr!("triggered", "disparado"),
    }
}

fn arrow(p: &egui::Painter, a: Pos2, b: Pos2, color: Color32, width: f32) {
    p.line_segment([a, b], Stroke::new(width, color));
    let d = (b - a).normalized();
    let n = Vec2::new(-d.y, d.x);
    let mid = a + (b - a) * 0.5;
    p.add(egui::Shape::convex_polygon(vec![mid + d * 7.0, mid - d * 5.0 + n * 5.0, mid - d * 5.0 - n * 5.0], color, Stroke::NONE));
}

/// The two ends of a transition's arrow (shifted sideways so A->B and B->A don't overlap).
fn ends(a: Rect, b: Rect) -> (Pos2, Pos2) {
    let (ca, cb) = (a.center(), b.center());
    let d = (cb - ca).normalized();
    let n = Vec2::new(-d.y, d.x) * 6.0;
    let clip = |r: Rect, from: Pos2, dir: Vec2| {
        let tx = if dir.x.abs() > 1e-4 { (r.width() / 2.0) / dir.x.abs() } else { f32::INFINITY };
        let ty = if dir.y.abs() > 1e-4 { (r.height() / 2.0) / dir.y.abs() } else { f32::INFINITY };
        from + dir * tx.min(ty)
    };
    (clip(a, ca, d) + n, clip(b, cb, -d) + n)
}

fn dist_to_segment(p: Pos2, a: Pos2, b: Pos2) -> f32 {
    let ab = b - a;
    let t = ((p - a).dot(ab) / ab.length_sq().max(1e-6)).clamp(0.0, 1.0);
    (a + ab * t).distance(p)
}

impl State {
    /// The Animator graph window of the entity being edited.
    pub fn animator_ui(&mut self, ctx: &egui::Context) {
        let Some(mut g) = self.anim_graph.take() else { return };
        let clips = match self.scene.get(g.entity).and_then(|e| e.mesh.as_ref()).and_then(|m| m.model.clone()) {
            Some(p) => self.assets.clip_names(&p),
            None => vec![],
        };
        let playing = self.playing();
        let name = self.scene.get(g.entity).map(|e| e.name.clone()).unwrap_or_default();
        let mut open = true;
        let mut save_to: Option<Animator> = None;
        let mut load_from: Option<String> = None;
        let files = crate::project::list_files(&self.project_dir.join("animators"), crate::animator::EXT);
        let Some(m) = self.scene.get_mut(g.entity).and_then(|e| e.mesh.as_mut()) else { return };
        let Some(mut a) = m.animator.take() else { return };
        let live = m.anim.machine.clone();
        egui::Window::new(format!("Animator · {name}"))
            .id(egui::Id::new("animator_window"))
            .open(&mut open)
            .default_size([860.0, 560.0])
            .resizable(true)
            .show(ctx, |ui| {
                ui.horizontal(|ui| {
                    if ui.button(tr!("+ State", "+ Estado")).clicked() {
                        let n = a.states.len();
                        let pos = [40.0 + (n % 4) as f32 * 160.0, 60.0 + (n / 4) as f32 * 90.0];
                        a.states.push(AState::new(&format!("State {}", n + 1), clips.first().map(|s| s.as_str()).unwrap_or(""), pos));
                        g.selected = Sel::State(n);
                    }
                    if ui.button(tr!("+ Transition from Any", "+ Transição de Qualquer")).on_hover_text(tr!("Then click the target state", "Depois clique no estado de destino")).clicked() {
                        g.linking = Some(None);
                    }
                    if g.linking.is_some() {
                        ui.label(RichText::new(tr!("Click the target state (Esc cancels)", "Clique no estado de destino (Esc cancela)")).color(ACCENT));
                        if ui.input(|i| i.key_pressed(egui::Key::Escape)) {
                            g.linking = None;
                        }
                    }
                    ui.separator();
                    if ui.button(tr!("💾 Save as file", "💾 Salvar como arquivo")).on_hover_text(tr!("animators/<name>.cryoanim, to reuse on other models", "animators/<nome>.cryoanim, para reutilizar em outros modelos")).clicked() {
                        save_to = Some(a.clone());
                    }
                    if !files.is_empty() {
                        ui.menu_button(tr!("📂 Load", "📂 Carregar"), |ui| {
                            for f in &files {
                                if ui.button(f).clicked() {
                                    load_from = Some(f.clone());
                                    ui.close();
                                }
                            }
                        });
                    }
                });
                ui.separator();
                let side_w = 290.0;
                ui.horizontal_top(|ui| {
                    // ------------------------------------------------ canvas
                    let size = Vec2::new((ui.available_width() - side_w - 10.0).max(200.0), ui.available_height().max(240.0));
                    let (canvas, bg) = ui.allocate_exact_size(size, Sense::click_and_drag());
                    let p = ui.painter_at(canvas);
                    p.rect_filled(canvas, 4.0, Color32::from_rgb(24, 25, 30));
                    let mut gx = canvas.left() + g.pan.x.rem_euclid(24.0);
                    while gx < canvas.right() {
                        p.line_segment([Pos2::new(gx, canvas.top()), Pos2::new(gx, canvas.bottom())], Stroke::new(1.0, Color32::from_gray(32)));
                        gx += 24.0;
                    }
                    let mut gy = canvas.top() + g.pan.y.rem_euclid(24.0);
                    while gy < canvas.bottom() {
                        p.line_segment([Pos2::new(canvas.left(), gy), Pos2::new(canvas.right(), gy)], Stroke::new(1.0, Color32::from_gray(32)));
                        gy += 24.0;
                    }
                    if bg.dragged_by(egui::PointerButton::Middle) || (bg.dragged() && ui.input(|i| i.modifiers.alt)) {
                        g.pan += bg.drag_delta();
                    }
                    let origin = canvas.left_top() + g.pan;
                    let rect_of = |s: &AState| Rect::from_min_size(origin + Vec2::new(s.pos[0], s.pos[1]), BOX);
                    let any_rect = Rect::from_min_size(origin + Vec2::new(12.0, 12.0), Vec2::new(80.0, 30.0));

                    // transitions
                    let mut clicked_transition = None;
                    for (ti, t) in a.transitions.iter().enumerate() {
                        let Some(to) = a.states.get(t.to) else { continue };
                        let from = match t.from {
                            Some(f) => match a.states.get(f) {
                                Some(s) => rect_of(s),
                                None => continue,
                            },
                            None => any_rect,
                        };
                        let (s, e) = ends(from, rect_of(to));
                        let sel = g.selected == Sel::Transition(ti);
                        let color = if sel { ACCENT } else if t.from.is_none() { Color32::from_rgb(200, 150, 90) } else { Color32::from_gray(170) };
                        arrow(&p, s, e, color, if sel { 2.5 } else { 1.5 });
                        if bg.clicked() {
                            if let Some(pp) = bg.interact_pointer_pos() {
                                if dist_to_segment(pp, s, e) < 6.0 {
                                    clicked_transition = Some(ti);
                                }
                            }
                        }
                    }
                    if let Some(ti) = clicked_transition {
                        g.selected = Sel::Transition(ti);
                    } else if bg.clicked() && g.linking.is_none() {
                        g.selected = Sel::None;
                    }

                    // "Any state" box
                    p.rect_filled(any_rect, 6.0, Color32::from_rgb(70, 52, 34));
                    p.text(any_rect.center(), Align2::CENTER_CENTER, tr!("Any", "Qualquer"), FontId::proportional(13.0), Color32::from_rgb(240, 200, 150));

                    // states
                    let mut link_to = None;
                    for (si, s) in a.states.iter_mut().enumerate() {
                        let r = rect_of(s);
                        let resp = ui.interact(r, ui.id().with(("state", si)), Sense::click_and_drag());
                        if resp.dragged() && g.linking.is_none() {
                            s.pos[0] += resp.drag_delta().x;
                            s.pos[1] += resp.drag_delta().y;
                        }
                        if resp.clicked() {
                            if let Some(from) = g.linking {
                                link_to = Some((from, si));
                            } else {
                                g.selected = Sel::State(si);
                            }
                        }
                        let current = live.started && live.state == si;
                        let fill = if current { Color32::from_rgb(40, 90, 60) } else if si == a.entry { Color32::from_rgb(52, 62, 90) } else { Color32::from_rgb(48, 50, 58) };
                        p.rect_filled(r, 6.0, fill);
                        let sel = g.selected == Sel::State(si);
                        p.rect_stroke(r, 6.0, Stroke::new(if sel { 2.0 } else { 1.0 }, if sel { ACCENT } else { Color32::from_gray(90) }), egui::StrokeKind::Inside);
                        p.text(r.center() - Vec2::new(0.0, 7.0), Align2::CENTER_CENTER, &s.name, FontId::proportional(13.5), Color32::WHITE);
                        let sub = if s.blend_clip.is_empty() { s.clip.clone() } else { format!("{} ↔ {}", s.clip, s.blend_clip) };
                        p.text(r.center() + Vec2::new(0.0, 9.0), Align2::CENTER_CENTER, sub, FontId::proportional(10.5), Color32::from_gray(170));
                        if si == a.entry {
                            p.text(r.left_top() + Vec2::new(4.0, -2.0), Align2::LEFT_BOTTOM, tr!("entry", "entrada"), FontId::proportional(10.0), Color32::from_rgb(140, 160, 230));
                        }
                        if current {
                            // how far the clip has played
                            let len = m.model.as_deref().and_then(|mm| crate::assets::clip_duration(mm, &s.clip)).unwrap_or(1.0).max(1e-3);
                            let k = (m.anim.time / len).fract().clamp(0.0, 1.0);
                            let bar = Rect::from_min_size(r.left_bottom() - Vec2::new(0.0, 3.0), Vec2::new(r.width() * k, 3.0));
                            p.rect_filled(bar, 0.0, Color32::from_rgb(110, 220, 140));
                        }
                    }
                    if let Some((from, to)) = link_to {
                        if from != Some(to) {
                            a.transitions.push(Transition { from, to, conditions: vec![], exit_time: Some(0.9), duration: 0.2 });
                            g.selected = Sel::Transition(a.transitions.len() - 1);
                        }
                        g.linking = None;
                    }
                    if let (Some(from), Some(pp)) = (g.linking, ui.input(|i| i.pointer.hover_pos())) {
                        let start = match from {
                            Some(f) => a.states.get(f).map(rect_of).map(|r| r.center()).unwrap_or(pp),
                            None => any_rect.center(),
                        };
                        arrow(&p, start, pp, ACCENT, 1.5);
                    }
                    p.text(canvas.left_bottom() + Vec2::new(6.0, -4.0), Align2::LEFT_BOTTOM, tr!("Drag states to arrange · Alt+drag pans · click an arrow to edit it", "Arraste os estados · Alt+arrastar move a vista · clique em uma seta para editar"), FontId::proportional(10.5), Color32::from_gray(120));

                    // ------------------------------------------------ side panel
                    ui.vertical(|ui| {
                        ui.set_width(side_w);
                        egui::ScrollArea::vertical().id_salt("anim_side").show(ui, |ui| {
                            side_panel(ui, &mut a, &mut g, &clips, &live, playing);
                        });
                    });
                });
            });
        if let Some(path) = load_from {
            match std::fs::read_to_string(self.project_dir.join("animators").join(&path)).map_err(|e| e.to_string()).and_then(|t| crate::format::read::<Animator>(&t, "format", crate::format::ANIMATOR)) {
                Ok(loaded) => {
                    a = loaded;
                    g.selected = Sel::None;
                }
                Err(e) => self.error(format!("animators/{path}: {e}")),
            }
        }
        if let Some(m) = self.scene.get_mut(g.entity).and_then(|e| e.mesh.as_mut()) {
            if m.animator.is_none() {
                m.animator = Some(a);
            }
        }
        if let Some(copy) = save_to {
            let base: String = name.chars().map(|c| if c.is_alphanumeric() { c } else { '_' }).collect();
            let dir = self.project_dir.join("animators");
            let mut rel = format!("{base}.{}", crate::animator::EXT);
            let mut n = 2;
            while dir.join(&rel).exists() {
                rel = format!("{base}_{n}.{}", crate::animator::EXT);
                n += 1;
            }
            let res = std::fs::create_dir_all(&dir).map_err(|e| e.to_string()).and_then(|_| std::fs::write(dir.join(&rel), crate::format::write(&copy, crate::format::ANIMATOR)?).map_err(|e| e.to_string()));
            match res {
                Ok(()) => self.info(tr!("Saved animators/{}", "Salvo animators/{}", rel)),
                Err(e) => self.error(e),
            }
        }
        if open {
            self.anim_graph = Some(g);
        }
    }
}

fn side_panel(ui: &mut egui::Ui, a: &mut Animator, g: &mut GraphUi, clips: &[String], live: &crate::animator::MachineState, playing: bool) {
    // parameters
    ui.horizontal(|ui| {
        ui.label(RichText::new(tr!("Parameters", "Parâmetros")).strong());
        ui.menu_button("+", |ui| {
            for k in [ParamKind::Float, ParamKind::Bool, ParamKind::Trigger] {
                if ui.button(param_kind_name(k)).clicked() {
                    let mut n = a.params.len() + 1;
                    while a.params.iter().any(|p| p.name == format!("param{n}")) {
                        n += 1;
                    }
                    a.params.push(Param { name: format!("param{n}"), kind: k, value: 0.0 });
                    ui.close();
                }
            }
        });
    });
    let mut remove = None;
    let mut rename = None;
    let names: Vec<String> = a.params.iter().map(|p| p.name.clone()).collect();
    for (i, p) in a.params.iter_mut().enumerate() {
        ui.horizontal(|ui| {
            // the new name counts when it is finished: conditions and mixes follow it
            let id = ui.id().with(("param_name", i));
            let mut typed = ui.data(|d| d.get_temp::<String>(id)).unwrap_or_else(|| p.name.clone());
            let r = ui.add(egui::TextEdit::singleline(&mut typed).desired_width(90.0));
            if r.has_focus() {
                ui.data_mut(|d| d.insert_temp(id, typed));
            } else if ui.data_mut(|d| d.remove_temp::<String>(id)).is_some() {
                let typed = typed.trim().to_string();
                if !typed.is_empty() && !names.contains(&typed) {
                    rename = Some((i, typed));
                }
            }
            ui.label(RichText::new(param_kind_name(p.kind)).weak().small());
            match p.kind {
                ParamKind::Float => {
                    ui.add(crate::panels::num(&mut p.value).speed(0.05));
                }
                ParamKind::Bool => {
                    let mut b = p.value > 0.5;
                    ui.checkbox(&mut b, "");
                    p.value = b as i32 as f32;
                }
                ParamKind::Trigger => {}
            }
            if playing {
                ui.label(RichText::new(format!("= {:.2}", live.params.get(&p.name).copied().unwrap_or(p.value))).color(ACCENT).small());
            }
            if ui.small_button("🗑").clicked() {
                remove = Some(i);
            }
        });
    }
    if let Some((i, name)) = rename {
        a.rename_param(i, &name);
    }
    if let Some(i) = remove {
        a.params.remove(i);
    }
    let names: Vec<String> = a.params.iter().map(|p| p.name.clone()).collect();
    let floats: Vec<String> = a.params.iter().filter(|p| p.kind == ParamKind::Float).map(|p| p.name.clone()).collect();
    let defaults: Vec<(String, f32)> = a.params.iter().map(|p| (p.name.clone(), p.value)).collect();
    ui.separator();

    match g.selected {
        Sel::State(si) if si < a.states.len() => {
            let mut make_entry = false;
            let mut delete = false;
            let mut link = false;
            {
                let s = &mut a.states[si];
                ui.label(RichText::new(tr!("State", "Estado")).strong());
                row(ui, tr!("Name", "Nome"), |ui| {
                    ui.add(egui::TextEdit::singleline(&mut s.name).desired_width(140.0));
                });
                row(ui, tr!("Clip", "Clipe"), |ui| combo_text(ui, "st_clip", &mut s.clip, clips, &tr!("(rest pose)", "(pose parada)")));
                row(ui, tr!("Speed", "Velocidade"), |ui| {
                    ui.add(crate::panels::num(&mut s.speed).speed(0.02).range(-4.0..=4.0).suffix("x"));
                    ui.checkbox(&mut s.looping, tr!("Loop", "Repetir"));
                });
                row(ui, tr!("Mix with", "Misturar com"), |ui| combo_text(ui, "st_blend", &mut s.blend_clip, clips, &tr!("(nothing)", "(nada)")));
                if !s.blend_clip.is_empty() {
                    row(ui, tr!("by", "por"), |ui| combo_text(ui, "st_param", &mut s.blend_param, &floats, &tr!("(choose)", "(escolha)")));
                    row(ui, tr!("from / to", "de / até"), |ui| {
                        ui.add(crate::panels::num(&mut s.blend_min).speed(0.05));
                        ui.add(crate::panels::num(&mut s.blend_max).speed(0.05));
                    })
                }
                blend_2d_ui(ui, s, clips, &floats, live, &defaults);
            }
            ui.horizontal_wrapped(|ui| {
                if si != a.entry && ui.button(tr!("Make entry", "Tornar entrada")).clicked() {
                    make_entry = true;
                }
                if ui.button(tr!("→ Transition", "→ Transição")).on_hover_text(tr!("Then click the target state", "Depois clique no estado de destino")).clicked() {
                    link = true;
                }
                if a.states.len() > 1 && ui.button(tr!("🗑 Delete", "🗑 Excluir")).clicked() {
                    delete = true;
                }
            });
            if make_entry {
                a.entry = si;
            }
            if link {
                g.linking = Some(Some(si));
            }
            if delete {
                a.remove_state(si);
                g.selected = Sel::None;
            }
        }
        Sel::Transition(ti) if ti < a.transitions.len() => {
            let state_names: Vec<String> = a.states.iter().map(|s| s.name.clone()).collect();
            let t = &mut a.transitions[ti];
            let from = t.from.and_then(|f| state_names.get(f).cloned()).unwrap_or_else(|| tr!("Any", "Qualquer"));
            ui.label(RichText::new(format!("{from} → {}", state_names.get(t.to).cloned().unwrap_or_default())).strong());
            let mut wait = t.exit_time.is_some();
            ui.horizontal(|ui| {
                ui.checkbox(&mut wait, tr!("Wait for the clip", "Esperar o clipe")).on_hover_text(tr!(
                    "Only leaves after this part of the current clip has played",
                    "Só sai depois que esta parte do clipe atual tocar"
                ));
                if wait {
                    let mut e = t.exit_time.unwrap_or(0.9) * 100.0;
                    ui.add(crate::panels::num(&mut e).speed(1.0).range(0.0..=400.0).suffix(" %"));
                    t.exit_time = Some(e / 100.0);
                } else {
                    t.exit_time = None;
                }
            });
            row(ui, tr!("Fade", "Transição"), |ui| {
                ui.add(crate::panels::num(&mut t.duration).speed(0.01).range(0.0..=3.0).suffix(" s"));
            });
            ui.label(tr!("When (all of):", "Quando (todas):"));
            let mut remove = None;
            for (ci, c) in t.conditions.iter_mut().enumerate() {
                ui.horizontal(|ui| {
                    combo_text(ui, ("c_param", ci), &mut c.param, &names, &tr!("(choose)", "(escolha)"));
                    egui::ComboBox::from_id_salt(("c_op", ci)).width(70.0).selected_text(op_name(c.op)).show_ui(ui, |ui| {
                        for o in Op::ALL {
                            ui.selectable_value(&mut c.op, o, op_name(o));
                        }
                    });
                    if matches!(c.op, Op::Greater | Op::Less) {
                        ui.add(crate::panels::num(&mut c.value).speed(0.05));
                    }
                    if ui.small_button("🗑").clicked() {
                        remove = Some(ci);
                    }
                });
            }
            if let Some(ci) = remove {
                t.conditions.remove(ci);
            }
            if ui.small_button(tr!("+ Condition", "+ Condição")).clicked() {
                let p = a.params.first().map(|p| (p.name.clone(), p.kind));
                let (param, op) = match p {
                    Some((n, ParamKind::Float)) => (n, Op::Greater),
                    Some((n, ParamKind::Bool)) => (n, Op::IsTrue),
                    Some((n, ParamKind::Trigger)) => (n, Op::Triggered),
                    None => (String::new(), Op::Greater),
                };
                a.transitions[ti].conditions.push(Cond { param, op, value: 0.0 });
            }
            let t = &a.transitions[ti];
            if t.conditions.is_empty() && t.exit_time.is_none() {
                ui.colored_label(Color32::from_rgb(240, 180, 90), tr!("⚠ Needs a condition or \"Wait for the clip\"", "⚠ Precisa de uma condição ou \"Esperar o clipe\""));
            }
            if ui.button(tr!("🗑 Delete transition", "🗑 Excluir transição")).clicked() {
                a.transitions.remove(ti);
                g.selected = Sel::None;
            }
        }
        _ => {
            ui.label(RichText::new(tr!(
                "Click a state or an arrow to edit it. The green state is the one playing; the blue one is where the model starts.",
                "Clique em um estado ou em uma seta para editar. O estado verde é o que está tocando; o azul é onde o modelo começa."
            )).weak());
        }
    }
}

/// The 2D mix of a state: its points, the two parameters and a small map of where the
/// parameters are now.
fn blend_2d_ui(ui: &mut egui::Ui, s: &mut AState, clips: &[String], floats: &[String], live: &crate::animator::MachineState, defaults: &[(String, f32)]) {
    ui.separator();
    ui.horizontal(|ui| {
        ui.label(RichText::new(tr!("2D mix", "Mistura 2D")).strong()).on_hover_text(tr!(
            "Clips placed on a plane of two parameters (e.g. move_x and move_y for walking in 8 directions). The closer the parameters are to a clip, the more it shows.",
            "Clipes colocados num plano de dois parâmetros (ex.: move_x e move_y para andar em 8 direções). Quanto mais perto os parâmetros estão de um clipe, mais ele aparece."
        ));
        if ui.small_button(tr!("+ Point", "+ Ponto")).clicked() {
            let n = s.blend2d.len() as f32;
            let clip = if s.blend2d.is_empty() { s.clip.clone() } else { clips.first().cloned().unwrap_or_default() };
            s.blend2d.push(BlendPoint { clip, x: (n * 1.3).sin().round(), y: (n * 1.3).cos().round() });
        }
    });
    if s.blend2d.is_empty() {
        return;
    }
    row(ui, "X", |ui| combo_text(ui, "b2_x", &mut s.blend_param, floats, &tr!("(choose)", "(escolha)")));
    row(ui, "Y", |ui| combo_text(ui, "b2_y", &mut s.param_y, floats, &tr!("(choose)", "(escolha)")));
    let mut remove = None;
    for (i, p) in s.blend2d.iter_mut().enumerate() {
        ui.horizontal(|ui| {
            combo_text(ui, ("b2_clip", i), &mut p.clip, clips, &tr!("(choose)", "(escolha)"));
            ui.add(crate::panels::num(&mut p.x).speed(0.05).prefix("x "));
            ui.add(crate::panels::num(&mut p.y).speed(0.05).prefix("y "));
            if ui.small_button("🗑").clicked() {
                remove = Some(i);
            }
        });
    }
    if let Some(i) = remove {
        s.blend2d.remove(i);
    }
    // the map
    let value = |name: &str| live.params.get(name).copied().or_else(|| defaults.iter().find(|d| d.0 == name).map(|d| d.1)).unwrap_or(0.0);
    let now = [value(&s.blend_param), value(&s.param_y)];
    let (mut lo, mut hi) = (egui::vec2(now[0], now[1]), egui::vec2(now[0], now[1]));
    for p in &s.blend2d {
        lo = lo.min(egui::vec2(p.x, p.y));
        hi = hi.max(egui::vec2(p.x, p.y));
    }
    let span = (hi - lo).max(egui::vec2(1.0, 1.0));
    let (lo, span) = (lo - span * 0.15, span * 1.3);
    let (rect, _) = ui.allocate_exact_size(egui::vec2(ui.available_width().min(240.0), 150.0), Sense::hover());
    let painter = ui.painter_at(rect);
    painter.rect_filled(rect, 4.0, Color32::from_rgb(28, 29, 35));
    let at = |x: f32, y: f32| Pos2::new(rect.left() + (x - lo.x) / span.x * rect.width(), rect.bottom() - (y - lo.y) / span.y * rect.height());
    let o = at(0.0, 0.0);
    painter.line_segment([Pos2::new(rect.left(), o.y), Pos2::new(rect.right(), o.y)], Stroke::new(1.0, Color32::from_gray(50)));
    painter.line_segment([Pos2::new(o.x, rect.top()), Pos2::new(o.x, rect.bottom())], Stroke::new(1.0, Color32::from_gray(50)));
    let weights = crate::animator::weights_2d(&s.blend2d, now);
    for (p, w) in s.blend2d.iter().zip(&weights) {
        let c = at(p.x, p.y);
        painter.circle_filled(c, 3.0 + 6.0 * w, Color32::from_rgb(110, 170, 250));
        painter.text(c + Vec2::new(0.0, -9.0), Align2::CENTER_BOTTOM, &p.clip, FontId::proportional(10.0), Color32::from_gray(200));
    }
    painter.circle_stroke(at(now[0], now[1]), 5.0, Stroke::new(2.0, ACCENT));
}
