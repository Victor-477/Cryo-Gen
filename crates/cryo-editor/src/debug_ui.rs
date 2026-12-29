//! The script debugger and the profiler windows.

use crate::app::{State, ACCENT};
use eframe::egui::{self, Align2, Color32, FontId, Pos2, Rect, RichText, Sense, Stroke, Vec2};

/// Colours of the parts of a frame in the profiler.
const PARTS: [(&str, &str, Color32); 6] = [
    ("Scripts", "Scripts", Color32::from_rgb(110, 170, 250)),
    ("Physics", "Física", Color32::from_rgb(240, 160, 80)),
    ("Animation", "Animação", Color32::from_rgb(170, 120, 240)),
    ("Navigation", "Navegação", Color32::from_rgb(90, 210, 140)),
    ("Particles", "Partículas", Color32::from_rgb(240, 110, 150)),
    ("Drawing (CPU)", "Desenho (CPU)", Color32::from_rgb(200, 200, 110)),
];

fn parts(f: &crate::runtime::FrameProfile) -> [f32; 6] {
    [f.scripts, f.physics, f.animation, f.navigation, f.particles, f.render]
}

impl State {
    /// Called every frame: keeps the game's breakpoints in step with the editor's and jumps
    /// to the script when one is reached.
    pub fn debug_sync(&mut self) {
        if self.play.is_none() {
            return;
        }
        // (the game has the lines of the files, not of what is being written)
        let breakpoints = self.saved_breakpoints();
        let Some(play) = &mut self.play else { return };
        play.rt.set_breakpoints(&breakpoints);
        match &play.rt.debug_hit {
            Some(_) if !self.debug_open => {
                self.debug_open = true;
                self.debug_step = 0;
                self.debug_scrolled = None;
                self.focus_tab = Some(crate::app::Tab::Script);
            }
            None => self.debug_open = false,
            _ => {}
        }
    }

    /// While the game runs in the editor, scripts saved here or in another program go into it.
    pub fn reload_tick(&mut self) {
        let Some(play) = &mut self.play else { return };
        if self.game_only || self.reloaded.is_some_and(|t| t.elapsed().as_secs_f32() < 0.5) {
            return;
        }
        self.reloaded = Some(std::time::Instant::now());
        play.rt.reload_scripts(&mut self.scene, &mut self.logs);
    }

    /// The line the debugger is showing in the given script, if stopped in it.
    pub fn debug_line(&self, script: &str) -> Option<usize> {
        let (file, line) = self.play.as_ref()?.rt.debug_hit.as_ref()?.place(self.debug_step)?;
        if file == script { self.line_in_editor(file, line) } else { None }
    }

    /// The debugger window, while the game is stopped at a breakpoint.
    pub fn debugger_ui(&mut self, ctx: &egui::Context) {
        let Some(hit) = self.play.as_ref().and_then(|p| p.rt.debug_hit.clone()) else { return };
        let mut go_on = false;
        let mut clear = false;
        let n = hit.trace.len();
        egui::Window::new(tr!("🐞 Debugger", "🐞 Depurador"))
            .id(egui::Id::new("debugger"))
            .default_pos([760.0, 110.0])
            .default_size([360.0, 460.0])
            .max_width(460.0)
            .show(ctx, |ui| {
                ui.label(RichText::new(tr!(
                    "Stopped in {} · `on {}` of {}",
                    "Parado em {} · `on {}` de {}",
                    hit.script, hit.event, hit.entity_name
                )).strong());
                if let Some(note) = &hit.note {
                    ui.label(RichText::new(format!("⚠ {note}")).color(Color32::from_rgb(240, 180, 80)));
                }
                ui.label(RichText::new(tr!(
                    "The game waits. Every statement from the breakpoint to the end of this event was recorded: step through them.",
                    "O jogo espera. Cada instrução do ponto de parada até o fim deste evento foi gravada: avance por elas."
                )).weak().small());
                ui.horizontal(|ui| {
                    if ui.add_enabled(self.debug_step > 0, egui::Button::new("⏮")).on_hover_text(tr!("First step", "Primeiro passo")).clicked() {
                        self.debug_step = 0;
                    }
                    if ui.add_enabled(self.debug_step > 0, egui::Button::new(tr!("◀ Back", "◀ Voltar"))).clicked() {
                        self.debug_step -= 1;
                    }
                    if ui.add_enabled(self.debug_step + 1 < n, egui::Button::new(tr!("Step ▶", "Avançar ▶"))).on_hover_text("F10").clicked()
                        || (ui.input(|i| i.key_pressed(egui::Key::F10)) && self.debug_step + 1 < n)
                    {
                        self.debug_step += 1;
                    }
                    ui.label(RichText::new(format!("{}/{}", self.debug_step + 1, n.max(1))).monospace());
                    ui.separator();
                    if ui.button(tr!("▶ Continue", "▶ Continuar")).on_hover_text("F5").clicked() || ui.input(|i| i.key_pressed(egui::Key::F5)) {
                        go_on = true;
                    }
                });
                if n > 1 {
                    let mut k = self.debug_step;
                    ui.add(egui::Slider::new(&mut k, 0..=n - 1).show_value(false));
                    self.debug_step = k;
                }
                let Some(snap) = hit.trace.get(self.debug_step.min(n.saturating_sub(1))) else { return };
                ui.separator();
                ui.horizontal(|ui| {
                    ui.label(RichText::new(tr!("Line {}", "Linha {}", snap.line)).color(ACCENT).strong());
                    if let Some(file) = &snap.file {
                        ui.label(RichText::new(file.as_ref()).weak()); // (a file the script uses)
                    }
                    if !snap.state.is_empty() {
                        ui.label(RichText::new(tr!("state {}", "estado {}", snap.state)).weak());
                    }
                });
                ui.label(RichText::new(format!("{} › {}", tr!("in", "em"), snap.stack.join(" › "))).small());
                egui::ScrollArea::vertical().max_height(300.0).show(ui, |ui| {
                    let prev = self.debug_step.checked_sub(1).and_then(|i| hit.trace.get(i));
                    let table = |ui: &mut egui::Ui, title: String, rows: &[(String, String)], before: Option<&[(String, String)]>| {
                        ui.label(RichText::new(title).strong());
                        if rows.is_empty() {
                            ui.label(RichText::new("—").weak());
                        }
                        egui::Grid::new(ui.next_auto_id()).striped(true).num_columns(2).show(ui, |ui| {
                            for (k, v) in rows {
                                // what changed since the step before is highlighted
                                let changed = before.map(|b| !b.iter().any(|(bk, bv)| bk == k && bv == v)).unwrap_or(false);
                                ui.label(RichText::new(k).monospace());
                                let t = RichText::new(v).monospace();
                                ui.add(egui::Label::new(if changed { t.color(Color32::from_rgb(250, 210, 100)) } else { t }).truncate()).on_hover_text(v);
                                ui.end_row();
                            }
                        });
                    };
                    table(ui, tr!("Local variables", "Variáveis locais"), &snap.locals, prev.map(|p| &p.locals[..]));
                    ui.add_space(6.0);
                    table(ui, tr!("Fields of the script", "Campos do script"), &snap.fields, prev.map(|p| &p.fields[..]));
                });
                ui.separator();
                if ui.small_button(tr!("Select {} in the Hierarchy", "Selecionar {} na Hierarquia", hit.entity_name)).clicked() {
                    self.selected = Some(hit.entity);
                }
                if ui.small_button(tr!("Remove every breakpoint and continue", "Remover todos os pontos de parada e continuar")).clicked() {
                    clear = true;
                    go_on = true;
                }
            });
        if !go_on && self.debug_scrolled != Some(self.debug_step) {
            if let Some((file, line)) = hit.place(self.debug_step) {
                self.open_script(file);
                self.scroll_to_line = self.line_in_editor(file, line);
            }
            self.debug_scrolled = Some(self.debug_step);
        }
        if clear {
            self.breakpoints.clear();
        }
        if go_on {
            if let Some(p) = &mut self.play {
                p.rt.debug_continue();
                if clear {
                    p.rt.set_breakpoints(&Default::default());
                }
            }
            self.debug_step = 0;
            self.debug_open = false;
            self.debug_scrolled = None;
        }
    }

    /// Toggles a breakpoint on a line of a script.
    pub fn toggle_breakpoint(&mut self, script: &str, line: usize) {
        let set = self.breakpoints.entry(script.to_string()).or_default();
        if set.remove(&line).is_none() {
            set.insert(line, String::new());
        }
        if set.is_empty() {
            self.breakpoints.remove(script);
        }
    }

    /// Window > Profiler: where each frame's time goes.
    pub fn profiler_ui(&mut self, ctx: &egui::Context) {
        if !self.show_profiler {
            return;
        }
        let mut open = true;
        egui::Window::new(tr!("📊 Profiler", "📊 Desempenho"))
            .id(egui::Id::new("profiler"))
            .open(&mut open)
            .default_size([560.0, 420.0])
            .show(ctx, |ui| {
                let Some(play) = &self.play else {
                    ui.label(RichText::new(tr!("Press Play: the profiler measures the running game.", "Aperte Play: o medidor mede o jogo rodando.")).weak());
                    return;
                };
                let prof = &play.rt.prof;
                let avg = prof.average(120);
                let fps = 1.0 / ctx.input(|i| i.stable_dt).max(1e-3);
                ui.horizontal(|ui| {
                    ui.label(RichText::new(format!("{fps:.0} FPS")).strong().color(ACCENT));
                    ui.label(tr!(
                        "game {:.2} ms · drawing {:.2} ms (graphics card {:.2} ms)",
                        "jogo {:.2} ms · desenho {:.2} ms (placa de vídeo {:.2} ms)",
                        avg.total, avg.render, avg.gpu
                    ));
                });
                ui.label(RichText::new(tr!(
                    "{} objects in {} draw calls, {} triangles (shadows included)",
                    "{} objetos em {} chamadas de desenho, {} triângulos (com as sombras)",
                    self.objects_drawn, self.drawn.calls, self.drawn.triangles
                )).small().weak())
                .on_hover_text(tr!(
                    "Copies of the same mesh are drawn by one call for each of its materials, even with different colours.",
                    "As cópias da mesma malha são desenhadas por uma chamada para cada material, mesmo com cores diferentes."
                ));
                let (plain, packed, count) = self.tex_mem;
                ui.label(RichText::new(tr!(
                    "Textures: {count} on the graphics card, {:.1} MB ({:.1} MB compressed, {:.1} MB plain)",
                    "Texturas: {count} na placa de vídeo, {:.1} MB ({:.1} MB comprimidos, {:.1} MB sem compressão)",
                    (plain + packed) as f32 / 1048576.0,
                    packed as f32 / 1048576.0,
                    plain as f32 / 1048576.0
                )).small().weak());
                // stacked bars of the last frames
                let (rect, resp) = ui.allocate_exact_size(Vec2::new(ui.available_width(), 170.0), Sense::hover());
                let p = ui.painter_at(rect);
                p.rect_filled(rect, 3.0, Color32::from_rgb(24, 25, 30));
                let frames: Vec<_> = prof.frames.iter().rev().take(300).collect();
                let peak = frames.iter().map(|f| parts(f).iter().sum::<f32>()).fold(16.7f32, f32::max) * 1.15;
                let y = |ms: f32| rect.bottom() - ms / peak * rect.height();
                for (label, ms) in [("16.7 ms (60 FPS)", 16.7f32), ("33 ms (30 FPS)", 33.3)] {
                    if ms < peak {
                        p.line_segment([Pos2::new(rect.left(), y(ms)), Pos2::new(rect.right(), y(ms))], Stroke::new(1.0, Color32::from_gray(70)));
                        p.text(Pos2::new(rect.left() + 4.0, y(ms) - 2.0), Align2::LEFT_BOTTOM, label, FontId::proportional(10.0), Color32::from_gray(140));
                    }
                }
                let bw = rect.width() / 300.0;
                for (i, f) in frames.iter().enumerate() {
                    let x = rect.right() - (i as f32 + 1.0) * bw;
                    let mut base = 0.0;
                    for (k, ms) in parts(f).iter().enumerate() {
                        if *ms <= 0.0 {
                            continue;
                        }
                        p.rect_filled(Rect::from_min_max(Pos2::new(x, y(base + ms)), Pos2::new(x + bw.max(1.0), y(base))), 0.0, PARTS[k].2);
                        base += ms;
                    }
                }
                if let Some(pos) = resp.hover_pos() {
                    let i = ((rect.right() - pos.x) / bw) as usize;
                    if let Some(f) = frames.get(i) {
                        let ms = parts(f);
                        let text: Vec<String> = PARTS.iter().zip(ms).map(|((en, pt, _), v)| format!("{}: {v:.2} ms", crate::i18n::pick(en, pt))).collect();
                        egui::Tooltip::always_open(ui.ctx().clone(), ui.layer_id(), egui::Id::new("prof_tip"), egui::PopupAnchor::Pointer).show(|ui| {
                            ui.label(text.join("\n"));
                        });
                    }
                }
                // legend and averages
                ui.horizontal_wrapped(|ui| {
                    for ((en, pt, c), v) in PARTS.iter().zip(parts(&avg)) {
                        ui.label(RichText::new("■").color(*c));
                        ui.label(format!("{} {v:.2} ms", crate::i18n::pick(en, pt)));
                    }
                });
                ui.separator();
                ui.label(RichText::new(tr!("Slowest scripts (ms per frame)", "Scripts mais lentos (ms por quadro)")).strong());
                let mut scripts: Vec<(&String, &f32)> = prof.scripts.iter().collect();
                scripts.sort_by(|a, b| b.1.total_cmp(a.1));
                egui::Grid::new("prof_scripts").striped(true).num_columns(2).show(ui, |ui| {
                    for (name, ms) in scripts.iter().take(10) {
                        ui.label(RichText::new(name.as_str()).monospace());
                        ui.label(format!("{:.3}", ms));
                        ui.end_row();
                    }
                });
            });
        if !open {
            self.show_profiler = false;
        }
    }
}
