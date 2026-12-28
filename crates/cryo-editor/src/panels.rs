//! Editor panels: Hierarchy, Inspector, Content, Console and Script Editor.

use crate::app::{PropCache, State, ACCENT};
use crate::project::{self, SCENE_EXT, SCRIPT_EXT};
use crate::runtime::{value_to_prop, LogLevel};
use crate::scene::*;
use eframe::egui::{self, Color32, RichText, ScrollArea, Sense};
use glam::Vec3;
use std::time::Instant;

fn entity_icon(e: &Entity) -> &'static str {
    if e.camera.is_some() {
        "🎥"
    } else if e.light.is_some() {
        "☀"
    } else if e.emitter.is_some() {
        "✨"
    } else if e.decal.is_some() {
        "🖼"
    } else if e.mesh.is_some() {
        "■"
    } else if e.sound.is_some() {
        "🔊"
    } else if e.echo.is_some() {
        "📣"
    } else if e.area.is_some() {
        "🗺"
    } else {
        "○"
    }
}

/// A field for a number. What is typed must be a real number: egui alone takes `nan`, and
/// `1e999` as infinity, and an object placed there is lost.
pub fn num<N: egui::emath::Numeric>(value: &mut N) -> egui::DragValue<'_> {
    egui::DragValue::new(value).custom_parser(typed_number)
}

fn typed_number(text: &str) -> Option<f64> {
    let text: String = text.chars().filter(|c| !c.is_whitespace()).map(|c| if c == '−' { '-' } else { c }).collect();
    // a comma is the decimal point in Portuguese (`1,5`)
    let text = if text.contains('.') { text } else { text.replacen(',', ".", 1) };
    text.parse::<f64>().ok().filter(|n| n.is_finite()).map(|n| n.clamp(-1e9, 1e9))
}

fn vec3_row(ui: &mut egui::Ui, label: impl AsRef<str>, v: &mut Vec3, speed: f32) -> bool {
    let mut changed = false;
    ui.horizontal(|ui| {
        ui.add_sized([62.0, 18.0], egui::Label::new(label.as_ref()).truncate());
        let colors = [
            Color32::from_rgb(235, 90, 90),
            Color32::from_rgb(120, 210, 80),
            Color32::from_rgb(90, 150, 250),
        ];
        let w = ((ui.available_width() - 3.0 * 22.0) / 3.0).clamp(36.0, 90.0);
        for (i, name) in ["X", "Y", "Z"].iter().enumerate() {
            ui.label(RichText::new(*name).color(colors[i]).strong());
            let mut f = v[i];
            if ui.add_sized([w, 18.0], num(&mut f).speed(speed).max_decimals(3)).changed() {
                v[i] = f;
                changed = true;
            }
        }
    });
    changed
}

/// Colour button that only writes back when the user actually changes it
/// (egui's internal colour conversion introduces small rounding differences).
pub fn color_edit(ui: &mut egui::Ui, color: &mut [f32; 3]) -> egui::Response {
    let mut tmp = *color;
    let resp = ui.color_edit_button_rgb(&mut tmp);
    if resp.changed() {
        *color = tmp;
    }
    resp
}

pub fn row<R>(ui: &mut egui::Ui, label: impl AsRef<str>, add: impl FnOnce(&mut egui::Ui) -> R) -> R {
    // in a narrow panel the name and the slider give way, and buttons go on in the next line
    let name = (ui.available_width() * 0.36).clamp(60.0, 110.0);
    ui.horizontal_wrapped(|ui| {
        ui.add_sized([name, 18.0], egui::Label::new(label.as_ref()).truncate());
        ui.spacing_mut().slider_width = (ui.available_width() - 72.0).clamp(40.0, 100.0);
        add(ui)
    })
    .inner
}

/// Component header with a remove button. Returns `true` if the user removed it.
fn component(ui: &mut egui::Ui, id_key: &str, title: impl AsRef<str>, body: impl FnOnce(&mut egui::Ui)) -> bool {
    let mut remove = false;
    ui.add_space(2.0);
    egui::Frame::new()
        .fill(Color32::from_rgb(44, 44, 48))
        .corner_radius(4.0)
        .inner_margin(egui::Margin::same(6))
        .show(ui, |ui| {
            ui.set_width(ui.available_width());
            let id = ui.make_persistent_id(("comp", id_key));
            egui::collapsing_header::CollapsingState::load_with_default_open(ui.ctx(), id, true)
                .show_header(ui, |ui| {
                    ui.label(RichText::new(title.as_ref()).strong());
                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        if ui.small_button("✖").on_hover_text(tr!("Remove component", "Remover componente")).clicked() {
                            remove = true;
                        }
                    });
                })
                .body(|ui| body(ui));
        });
    remove
}

/// A file of the project being dragged from Content.
pub struct ContentFile(pub String);

impl ContentFile {
    pub fn is_image(&self) -> bool {
        crate::assets::IMAGE_EXTS.contains(&crate::assets::ext_of(&self.0).as_str())
    }
}

impl State {
    // ------------------------------------------------------------------
    // Hierarchy
    // ------------------------------------------------------------------
    pub fn hierarchy(&mut self, ui: &mut egui::Ui) {
        let filter_id = ui.make_persistent_id("hierarchy_filter");
        let mut filter = ui.data_mut(|d| d.get_temp::<String>(filter_id)).unwrap_or_default();
        ui.horizontal(|ui| {
            ui.menu_button("+", |ui| self.create_menu(ui)).response.on_hover_text(tr!("Create object", "Criar objeto"));
            ui.label(RichText::new(self.scene_path.rsplit('/').next().unwrap_or("")).weak());
        });
        ui.horizontal(|ui| {
            let w = ui.available_width() - if filter.is_empty() { 0.0 } else { 24.0 };
            let changed = ui
                .add(
                    egui::TextEdit::singleline(&mut filter)
                        .hint_text(tr!("🔍 Filter entities...", "🔍 Filtrar entidades..."))
                        .desired_width(w),
                )
                .changed();
            if !filter.is_empty() && ui.small_button("✖").on_hover_text(tr!("Clear filter", "Limpar filtro")).clicked() {
                filter.clear();
                ui.data_mut(|d| d.insert_temp(filter_id, filter.clone()));
            } else if changed {
                ui.data_mut(|d| d.insert_temp(filter_id, filter.clone()));
            }
        });
        ui.separator();

        // When filtering, include matching entities and their ancestors so the hierarchy remains navigable.
        let needle = filter.trim().to_lowercase();
        let visible_ids: Option<std::collections::HashSet<u64>> = if needle.is_empty() {
            None
        } else {
            let mut set = std::collections::HashSet::new();
            for e in &self.scene.entities {
                if e.name.to_lowercase().contains(&needle)
                    || e.tag.to_lowercase().contains(&needle)
                    || e.script.as_ref().map(|s| s.path.to_lowercase().contains(&needle)).unwrap_or(false)
                {
                    let mut cur = Some(e.id);
                    while let Some(id) = cur {
                        if !set.insert(id) {
                            break;
                        }
                        cur = self.scene.get(id).and_then(|x| x.parent);
                    }
                }
            }
            Some(set)
        };

        // Build parent -> children map once so Hierarchy renders in O(N) instead of O(N^2).
        let mut child_map: std::collections::HashMap<Option<u64>, Vec<u64>> =
            std::collections::HashMap::with_capacity(self.scene.entities.len());
        for e in &self.scene.entities {
            // (one whose parent is not there, in a scene edited by hand, is shown at the top)
            child_map.entry(e.parent.filter(|p| self.scene.get(*p).is_some())).or_default().push(e.id);
        }

        let mut reparent: Option<(u64, Option<u64>)> = None;
        let mut action: Option<(u64, &'static str)> = None;
        let mut clicked: Option<u64> = None;
        // the objects in the order they are listed, for Shift+click
        let mut listed: Vec<u64> = vec![];

        ScrollArea::vertical().auto_shrink([false, false]).show(ui, |ui| {
            let mut stack: Vec<(u64, usize)> = child_map
                .get(&None)
                .map(|v| v.iter().rev().map(|&id| (id, 0)).collect())
                .unwrap_or_default();
            while let Some((id, depth)) = stack.pop() {
                if let Some(vis) = &visible_ids {
                    if !vis.contains(&id) {
                        continue;
                    }
                }
                if let Some(kids) = child_map.get(&Some(id)) {
                    for &c in kids.iter().rev() {
                        stack.push((c, depth + 1));
                    }
                }
                let Some(e) = self.scene.get(id) else { continue };
                listed.push(id);
                let selected = self.is_selected(id);
                let mut text = RichText::new(format!("{} {}", entity_icon(e), e.name));
                if !self.scene.is_visible(id) {
                    text = text.weak().italics();
                }
                if e.script.is_some() {
                    text = text.color(if selected { Color32::WHITE } else { Color32::from_rgb(150, 205, 255) });
                }
                // copies of prefabs in blue, their top entity marked
                let linked = e.prefab.clone();
                if let Some(l) = &linked {
                    let icon = if l.root { "🔗 " } else { "" };
                    let mut t = RichText::new(format!("{icon}{} {}", entity_icon(e), e.name)).color(if selected { Color32::WHITE } else { crate::prefab_ui::PREFAB_BLUE });
                    if !self.scene.is_visible(id) {
                        t = t.weak().italics();
                    }
                    text = t;
                }
                let resp = ui
                    .horizontal(|ui| {
                        ui.add_space(depth as f32 * 14.0 + 2.0);
                        ui.selectable_label(selected, text)
                    })
                    .inner;
                let resp = resp.interact(Sense::click_and_drag());
                if resp.clicked() {
                    clicked = Some(id);
                }
                resp.dnd_set_drag_payload(id);
                if let Some(dragged) = resp.dnd_release_payload::<u64>() {
                    reparent = Some((*dragged, Some(id)));
                }
                resp.context_menu(|ui| {
                    if let Some(l) = &linked {
                        for (label, act) in [
                            (tr!("Apply to prefab", "Aplicar no prefab"), "apply"),
                            (tr!("Revert to prefab", "Reverter ao prefab"), "revert"),
                            (tr!("Unpack prefab", "Desvincular prefab"), "unpack"),
                        ] {
                            if ui.button(label).clicked() {
                                action = Some((id, act));
                                ui.close();
                            }
                        }
                        if l.root && ui.button(tr!("Create variant", "Criar variante")).clicked() {
                            action = Some((id, "prefab"));
                            ui.close();
                        }
                        ui.separator();
                    }
                    for (label, act) in [
                        (tr!("Duplicate", "Duplicar"), "dup"),
                        (tr!("Group", "Agrupar"), "group"),
                        (tr!("Save as prefab", "Salvar como prefab"), "prefab"),
                        (tr!("Create empty child", "Criar filho vazio"), "child"),
                        (tr!("Unparent", "Soltar do pai"), "unparent"),
                        (tr!("Delete", "Excluir"), "del"),
                    ] {
                        if ui.button(label).clicked() {
                            action = Some((id, act));
                            ui.close();
                        }
                    }
                });
            }
            // dropping on empty space = unparent
            let rest = ui.allocate_response(ui.available_size(), Sense::click());
            if rest.clicked() {
                self.selected = None;
            }
            if let Some(dragged) = rest.dnd_release_payload::<u64>() {
                reparent = Some((*dragged, None));
            }
        });

        if let Some(id) = clicked {
            let held = crate::input::click_modifiers(ui.ctx());
            let (add, range) = (held.command, held.shift);
            let place = |id: u64| listed.iter().position(|x| *x == id);
            match (self.selected.and_then(place), place(id)) {
                (Some(a), Some(b)) if range => {
                    // everything between the main one, which stays so, and this
                    let mut ids: Vec<u64> = listed[a.min(b)..=a.max(b)].to_vec();
                    ids.retain(|x| Some(*x) != self.selected);
                    ids.extend(self.selected);
                    self.select_all(ids);
                }
                _ if add => self.select_toggle(id),
                _ => self.select_all(vec![id]),
            }
        }
        if let Some((child, parent)) = reparent {
            // dragging one of the selected objects takes them all
            let all = if self.is_selected(child) { self.selection_tops() } else { vec![child] };
            for id in all {
                self.set_parent(id, parent);
            }
        }
        if let Some((id, act)) = action {
            // what can be done to several is done to all that are selected
            let several = self.is_selected(id) && self.selection().len() > 1;
            match act {
                "dup" if several => self.duplicate_selected(),
                "del" if several => self.delete_selected(),
                "unparent" if several => {
                    for id in self.selection_tops() {
                        self.set_parent(id, None);
                    }
                }
                "group" => {
                    if !several {
                        self.select_all(vec![id]);
                    }
                    self.group_selected();
                }
                "dup" => self.selected = self.scene.duplicate(id),
                "prefab" => {
                    self.selected = Some(id);
                    self.save_prefab();
                }
                "child" => {
                    let c = self.scene.add_empty("Empty");
                    self.scene.get_mut(c).unwrap().parent = Some(id);
                    self.selected = Some(c);
                }
                "unparent" => self.set_parent(id, None),
                "apply" => self.apply_prefab(id),
                "revert" => self.revert_prefab(id, None),
                "unpack" => self.unpack_prefab(id),
                "del" => {
                    self.scene.remove(id);
                    if self.selected.map(|s| self.scene.get(s).is_none()).unwrap_or(false) {
                        self.selected = None;
                    }
                }
                _ => {}
            }
        }
    }

    /// Changes the parent while keeping the object's world position.
    pub fn set_parent(&mut self, child: u64, parent: Option<u64>) {
        self.at_rest(|st| st.put_under(child, parent));
    }

    fn put_under(&mut self, child: u64, parent: Option<u64>) {
        if Some(child) == parent || self.scene.get(child).map(|e| e.parent) == Some(parent) {
            return;
        }
        if let Some(p) = parent {
            if self.scene.is_descendant(p, child) {
                return; // would create a cycle
            }
        }
        let world = self.scene.world_matrix(child);
        let parent_world = parent.map(|p| self.scene.world_matrix(p)).unwrap_or(glam::Mat4::IDENTITY);
        let Some(inv) = inverse_of(parent_world) else { return };
        if inverse_of(world).is_none() {
            // squashed flat: it has no turn to keep, only a place
            let at = inv.transform_point3(world.w_axis.truncate());
            if let Some(e) = self.scene.get_mut(child) {
                e.parent = parent;
                e.position = at;
            }
            return;
        }
        let local = inv * world;
        let (scale, rot, pos) = local.to_scale_rotation_translation();
        let (y, x, z) = rot.to_euler(glam::EulerRot::YXZ);
        if let Some(e) = self.scene.get_mut(child) {
            e.parent = parent;
            e.position = pos;
            e.scale = scale;
            e.rotation = Vec3::new(x.to_degrees(), y.to_degrees(), z.to_degrees());
        }
    }

    // ------------------------------------------------------------------
    // Inspector
    // ------------------------------------------------------------------
    fn script_props(&mut self, rel: &str) -> Result<Vec<(String, Option<cryo_lang::Type>, cryo_lang::Value)>, String> {
        let fresh = self.prop_cache.get(rel).map(|c| c.at.elapsed().as_secs_f32() < 1.0).unwrap_or(false);
        if !fresh {
            let props = crate::runtime::read_script(&self.project_dir, rel).map(|s| cryo_lang::default_props(&s)).map_err(|e| e.to_string());
            self.prop_cache.insert(rel.to_string(), PropCache { at: Instant::now(), props });
        }
        self.prop_cache[rel].props.clone()
    }

    pub fn inspector(&mut self, ui: &mut egui::Ui) {
        let count = self.selection().len();
        if count < 2 {
            return self.inspector_of_main(ui);
        }
        let before = self.selected.and_then(|id| self.scene.get(id)).cloned();
        ui.label(RichText::new(tr!("{count} objects selected", "{count} objetos selecionados")).strong())
            .on_hover_text(tr!("Shows the main one, the last clicked. What you change here changes in all of them.", "Mostra o principal, o último clicado. O que você mudar aqui muda em todos."));
        self.inspector_of_main(ui);
        if let Some(b) = before {
            self.spread_changes(&b);
        }
    }

    fn inspector_of_main(&mut self, ui: &mut egui::Ui) {
        ScrollArea::vertical().auto_shrink([false, false]).show(ui, |ui| {
            let Some(id) = self.selected.filter(|id| self.scene.get(*id).is_some()) else {
                self.scene_settings(ui);
                return;
            };
            self.prefab_bar(ui, id);
            if self.scene.get(id).is_none() {
                return;
            }
            let scripts = project::list_files(&self.project_dir, SCRIPT_EXT);
            let script_path = self.scene.get(id).and_then(|e| e.script.as_ref().map(|s| s.path.clone()));
            let props = match &script_path {
                Some(p) if !p.is_empty() => Some(self.script_props(p)),
                _ => None,
            };
            let mut open_script: Option<String> = None;
            let mut new_script = false;
            let list_any = |exts: &[&str]| -> Vec<String> {
                let mut v: Vec<String> = exts.iter().flat_map(|x| project::list_files(&self.project_dir, x)).collect();
                v.sort();
                v
            };
            let mut models = list_any(crate::assets::MODEL_EXTS);
            models.retain(|m| !crate::clips::is_clip(&self.project_dir, m));
            let images = list_any(crate::assets::IMAGE_EXTS);
            let model_info = self
                .scene
                .get(id)
                .and_then(|e| e.mesh.as_ref())
                .and_then(|m| m.model.clone())
                .and_then(|p| self.assets.model(&p));
            let mut fit_size = false;
            let mut fx_to_save: Option<(String, crate::fx::Emitter)> = None;
            let mut edit_mesh = false;
            let mut place_decal = false;
            let sounds = list_any(crate::assets::SOUND_EXTS);
            let scenes = self.other_scenes();
            let mut open_scene = None;
            let trying = self.trying_sound(id);
            let mut try_sound = false;
            let editing_mesh = self.in_mode();
            let mut edit_terrain = false;

            let clips: Vec<String> = match self.scene.get(id).and_then(|e| e.mesh.as_ref()).and_then(|m| m.model.clone()) {
                Some(path) => self.assets.clip_names(&path),
                None => vec![],
            };
            let (clip_rows, mut clips_asked) = match self.scene.get(id).and_then(|e| e.mesh.as_ref()).and_then(|m| m.model.clone()) {
                Some(path) => (crate::clips::Rows::new(self, &path), None),
                None => (None, None),
            };
            let bones: Vec<String> = model_info
                .as_ref()
                .and_then(|md| md.skeleton.as_ref())
                .map(|sk| sk.names.iter().filter(|n| !n.is_empty()).cloned().collect())
                .unwrap_or_default();
            let mut open_graph = false;
            let rapier = self.scene.physics_engine == crate::scene::PhysicsEngine::Rapier;
            let bodies: Vec<(u64, String)> = self.scene.entities.iter().filter(|o| o.id != id && o.physics.is_some()).map(|o| (o.id, o.name.clone())).collect();
            let e = self.scene.get_mut(id).unwrap();
            ui.horizontal(|ui| {
                ui.checkbox(&mut e.visible, "").on_hover_text(tr!("Visible", "Visível"));
                ui.add(egui::TextEdit::singleline(&mut e.name).desired_width(f32::INFINITY));
            });
            ui.horizontal(|ui| {
                ui.label(RichText::new(tr!("Tag", "Etiqueta")).weak()).on_hover_text(tr!(
                    "A free label for groups. Scripts find them with scene.tagged(\"enemy\").",
                    "Um rótulo livre para grupos. Os scripts os encontram com scene.tagged(\"enemy\")."
                ));
                ui.add(egui::TextEdit::singleline(&mut e.tag).desired_width(f32::INFINITY).hint_text(tr!("none", "nenhuma")));
            });
            ui.add_space(2.0);

            egui::Frame::new()
                .fill(Color32::from_rgb(44, 44, 48))
                .corner_radius(4.0)
                .inner_margin(egui::Margin::same(6))
                .show(ui, |ui| {
                    ui.set_width(ui.available_width());
                    ui.label(RichText::new(tr!("Transform", "Transformação")).strong());
                    vec3_row(ui, tr!("Position", "Posição"), &mut e.position, 0.05);
                    vec3_row(ui, tr!("Rotation", "Rotação"), &mut e.rotation, 0.5);
                    vec3_row(ui, tr!("Scale", "Escala"), &mut e.scale, 0.02);
                });

            if let Some(m) = &mut e.mesh {
                let remove = component(ui, "mesh", tr!("■ Mesh", "■ Malha"), |ui| {
                    let file_name = |p: &str| p.rsplit('/').next().unwrap_or(p).to_string();
                    row(ui, tr!("Shape", "Forma"), |ui| {
                        let shown = match &m.model {
                            Some(p) => file_name(p),
                            None => crate::app::shape_name(m.shape),
                        };
                        egui::ComboBox::from_id_salt("shape").selected_text(shown).show_ui(ui, |ui| {
                            for s in Shape::ALL {
                                if ui.selectable_label(m.model.is_none() && m.shape == s, crate::app::shape_name(s)).clicked() {
                                    m.shape = s;
                                    m.model = None;
                                    m.model_bounds = None;
                                }
                            }
                            if !models.is_empty() {
                                ui.separator();
                                ui.label(RichText::new(tr!("Imported models", "Modelos importados")).weak().small());
                            }
                            for f in &models {
                                if ui.selectable_label(m.model.as_ref() == Some(f), format!("◆ {f}")).clicked() {
                                    m.model = Some(f.clone());
                                    m.model_bounds = None;
                                }
                            }
                        });
                    });
                    if m.model.is_some() {
                        match &model_info {
                            Some(info) => {
                                let d = info.half * 2.0;
                                ui.horizontal_wrapped(|ui| {
                                    ui.label(
                                        RichText::new(tr!("{} triangles · {:.2} × {:.2} × {:.2}", "{} triângulos · {:.2} × {:.2} × {:.2}",
                                            info.triangles, d.x, d.y, d.z
                                        ))
                                        .weak()
                                        .small(),
                                    );
                                    if ui.small_button(tr!("Fit size", "Ajustar tamanho")).on_hover_text(tr!("Scales the object so its largest dimension is 2 m", "Escala o objeto para ter 2 m na maior dimensão")).clicked() {
                                        fit_size = true;
                                    }
                                });
                            }
                            None => {
                                ui.colored_label(Color32::from_rgb(240, 110, 110), tr!("⚠ model failed to load (see the Console)", "⚠ modelo não carregou (veja o Console)"));
                            }
                        }
                    }
                    if !editing_mesh && m.model.as_ref().is_some_and(|p| p.ends_with(".terrain")) {
                        let tip = tr!("A brush in the Scene for its heights, its layers (paths, sand, snow) and its plants", "Um pincel na Cena para as alturas, as camadas (caminhos, areia, neve) e as plantas");
                        if ui.button(tr!("✏ Edit terrain", "✏ Editar terreno")).on_hover_text(tip).clicked() {
                            edit_terrain = true;
                        }
                    } else if !editing_mesh {
                        let can_edit = m.model.as_ref().map(|p| p.ends_with(".obj")).unwrap_or(true);
                        let tip = if can_edit {
                            tr!("Model this shape in the Scene: move vertices, extrude, inset, subdivide...", "Modele esta forma na Cena: mover vértices, extrudar, inserir, subdividir...")
                        } else {
                            tr!("Only .obj models can be edited in the engine", "Só modelos .obj podem ser editados na engine")
                        };
                        if ui.add_enabled(can_edit, egui::Button::new(tr!("✏ Edit mesh", "✏ Editar malha"))).on_hover_text(tip).clicked() {
                            edit_mesh = true;
                        }
                    } else {
                        ui.label(RichText::new(tr!("Editing in the Scene tab...", "Editando na aba Cena...")).weak());
                    }
                    if !clips.is_empty() && crate::anim_ui::rig_rows(ui, m, &clips, &bones) {
                        open_graph = true;
                    }
                    if let Some(rows) = &clip_rows {
                        clips_asked = rows.show(ui).map(|ask| (m.model.clone().unwrap_or_default(), ask));
                    }
                    if let Some(sk) = model_info.as_ref().and_then(|md| md.skeleton.as_ref()).filter(|sk| !sk.morphs.is_empty()) {
                        crate::anim_ui::morph_rows(ui, m, sk);
                    }
                    row(ui, tr!("Texture", "Textura"), |ui| {
                        let shown = m.texture.as_deref().map(file_name).unwrap_or_else(|| tr!("(none)", "(nenhuma)").into());
                        egui::ComboBox::from_id_salt("texture").selected_text(shown).show_ui(ui, |ui| {
                            if ui.selectable_label(m.texture.is_none(), tr!("(none)", "(nenhuma)")).clicked() {
                                m.texture = None;
                            }
                            for f in &images {
                                if ui.selectable_label(m.texture.as_ref() == Some(f), f).clicked() {
                                    m.texture = Some(f.clone());
                                }
                            }
                        });
                    });
                    row(ui, tr!("Colour", "Cor"), |ui| color_edit(ui, &mut m.color));
                    row(ui, tr!("Shininess", "Brilho"), |ui| ui.add(egui::Slider::new(&mut m.shininess, 0.0..=1.0)));
                    row(ui, tr!("Unlit", "Sem iluminação"), |ui| ui.checkbox(&mut m.unlit, ""));
                    row(ui, tr!("Casts shadow", "Projeta sombra"), |ui| ui.checkbox(&mut m.cast_shadow, ""));
                    row(ui, tr!("Takes decals", "Recebe decalques"), |ui| ui.checkbox(&mut m.decals, "")).on_hover_text(tr!(
                        "Bullet holes, stains and the like are painted on it. Not on characters: a picture would slide over what a skeleton moves",
                        "Buracos de tiro, manchas e afins são pintados nele. Não em personagens: a imagem escorregaria sobre o que um esqueleto move"
                    ));
                });
                if fit_size {
                    if let Some(info) = &model_info {
                        e.scale = Vec3::splat(2.0 / (info.half * 2.0).max_element().max(1e-6));
                    }
                }
                if remove {
                    e.mesh = None;
                }
            }

            if let Some(l) = &mut e.light {
                let remove = component(ui, "light", tr!("☀ Light", "☀ Luz"), |ui| {
                    row(ui, tr!("Type", "Tipo"), |ui| {
                        ui.selectable_value(&mut l.kind, LightKind::Directional, tr!("Directional", "Direcional"));
                        ui.selectable_value(&mut l.kind, LightKind::Point, tr!("Point", "Pontual"));
                        ui.selectable_value(&mut l.kind, LightKind::Spot, tr!("Spot", "Holofote"));
                    });
                    row(ui, tr!("Colour", "Cor"), |ui| color_edit(ui, &mut l.color));
                    row(ui, tr!("Intensity", "Intensidade"), |ui| ui.add(egui::Slider::new(&mut l.intensity, 0.0..=8.0)));
                    if l.kind != LightKind::Directional {
                        row(ui, tr!("Range", "Alcance"), |ui| ui.add(egui::Slider::new(&mut l.range, 0.5..=60.0)));
                    }
                    if l.kind == LightKind::Spot {
                        row(ui, tr!("Cone angle", "Abertura"), |ui| ui.add(egui::Slider::new(&mut l.angle, 5.0..=80.0).suffix("°")));
                    }
                    if l.kind == LightKind::Directional {
                        row(ui, tr!("Shadows", "Sombras"), |ui| {
                            ui.checkbox(&mut l.shadows, "").on_hover_text(tr!("Applies to the first directional light in the scene", "Vale para a primeira luz direcional da cena"))
                        });
                        if l.shadows {
                            row(ui, tr!("Shadow reach", "Alcance da sombra"), |ui| {
                                ui.add(egui::Slider::new(&mut l.shadow_distance, 8.0..=300.0).suffix(" m")).on_hover_text(tr!(
                                    "How far from the camera shadows are drawn. Near the camera they are always sharp; a shorter reach makes them a little sharper still, and costs less.",
                                    "Até que distância da câmera as sombras aparecem. Perto da câmera são sempre nítidas; um alcance menor as deixa um pouco mais nítidas e custa menos."
                                ))
                            });
                        }
                    }
                });
                if remove {
                    e.light = None;
                }
            }

            if let Some(c) = &mut e.camera {
                let remove = component(ui, "camera", tr!("🎥 Camera", "🎥 Câmera"), |ui| {
                    row(ui, tr!("Field of view", "Campo de visão"), |ui| ui.add(egui::Slider::new(&mut c.fov, 20.0..=120.0).suffix("°")));
                    row(ui, tr!("Near plane", "Plano próximo"), |ui| ui.add(num(&mut c.near).speed(0.01).range(0.01..=10.0)));
                    row(ui, tr!("Far plane", "Plano distante"), |ui| ui.add(num(&mut c.far).speed(1.0).range(10.0..=5000.0)));
                    row(ui, tr!("Fills", "Ocupa"), |ui| {
                        let of = |n: u8| if n == 0 { tr!("The whole screen", "A tela inteira") } else { tr!("Player {n}", "Jogador {n}") };
                        egui::ComboBox::from_id_salt("camera_player").selected_text(of(c.player)).show_ui(ui, |ui| {
                            for n in 0..=crate::input::PLAYERS as u8 {
                                ui.selectable_value(&mut c.player, n, of(n));
                            }
                        })
                        .response
                        .on_hover_text(tr!(
                            "The screen is divided among the visible cameras of the players. How: Scene settings",
                            "A tela é dividida entre as câmeras visíveis dos jogadores. Como: Configurações da cena"
                        ));
                    });
                });
                if remove {
                    e.camera = None;
                }
            }

            if let Some(a) = &mut e.agent {
                let remove = component(ui, "agent", tr!("🚶 Nav Agent", "🚶 Agente de navegação"), |ui| {
                    row(ui, tr!("Speed", "Velocidade"), |ui| ui.add(num(&mut a.speed).speed(0.05).range(0.0..=50.0).suffix(" m/s")));
                    row(ui, tr!("Radius", "Raio"), |ui| ui.add(num(&mut a.radius).speed(0.01).range(0.05..=5.0).suffix(" m")));
                    row(ui, tr!("Stops at", "Para a"), |ui| ui.add(num(&mut a.stop_distance).speed(0.01).range(0.05..=10.0).suffix(" m")));
                    ui.checkbox(&mut a.avoid, tr!("Steer around other agents", "Desviar de outros agentes"));
                    ui.checkbox(&mut a.turn, tr!("Face where it walks", "Virar para onde anda"));
                    ui.label(RichText::new(tr!("Scripts: self.move_to(point), self.chase(entity), self.stop_moving(), self.moving, on arrived()", "Scripts: self.move_to(ponto), self.chase(entidade), self.stop_moving(), self.moving, on arrived()")).weak().small());
                });
                if remove {
                    e.agent = None;
                }
            }

            if let Some(em) = &mut e.emitter {
                let mut save_as = false;
                let remove = component(ui, "particles", tr!("✨ Particles", "✨ Partículas"), |ui| {
                    ui.horizontal_wrapped(|ui| {
                        ui.checkbox(&mut em.playing, tr!("Emitting", "Emitindo")).on_hover_text(tr!("Scripts: self.emitting = false", "Scripts: self.emitting = false"));
                        egui::ComboBox::from_id_salt("fx_preset").selected_text(tr!("Start from…", "Começar de…")).show_ui(ui, |ui| {
                            for name in crate::fx::EFFECTS {
                                if ui.selectable_label(false, crate::app::effect_name(name)).clicked() {
                                    let playing = em.playing;
                                    *em = crate::fx::effect(name).unwrap();
                                    em.playing = playing;
                                }
                            }
                        });
                        if ui.small_button(tr!("Save as effect…", "Salvar como efeito…")).on_hover_text(tr!("Writes a .cryofx file: Create > Effect places it, scripts play it with fx.play(\"effects/name.cryofx\", position)", "Grava um arquivo .cryofx: Criar > Efeito coloca na cena, scripts tocam com fx.play(\"effects/nome.cryofx\", posição)")).clicked() {
                            save_as = true;
                        }
                    });
                    egui::CollapsingHeader::new(tr!("Emission", "Emissão")).default_open(true).show(ui, |ui| {
                        row(ui, tr!("Per second", "Por segundo"), |ui| ui.add(egui::Slider::new(&mut em.rate, 0.0..=500.0).logarithmic(true)));
                        row(ui, tr!("Burst", "Rajada"), |ui| ui.add(num(&mut em.burst).range(0..=600)).on_hover_text(tr!("Particles at once when a cycle starts", "Partículas de uma vez quando um ciclo começa")));
                        row(ui, tr!("Cycle", "Ciclo"), |ui| {
                            ui.add(num(&mut em.duration).speed(0.05).range(0.05..=60.0).suffix(" s"));
                            ui.checkbox(&mut em.looping, tr!("repeat", "repetir"));
                        });
                        row(ui, tr!("Shape", "Forma"), |ui| {
                            egui::ComboBox::from_id_salt("fx_shape").selected_text(shape_label(&em.shape)).show_ui(ui, |ui| {
                                for s in ["point", "sphere", "box", "cone", "ring"] {
                                    ui.selectable_value(&mut em.shape, s.to_string(), shape_label(s));
                                }
                            });
                        });
                        match em.shape.as_str() {
                            "box" => {
                                let mut v = Vec3::from(em.box_size);
                                if vec3_row(ui, tr!("Box size", "Tamanho da caixa"), &mut v, 0.05) {
                                    em.box_size = v.max(Vec3::ZERO).to_array();
                                }
                            }
                            "cone" => {
                                row(ui, tr!("Opening", "Abertura"), |ui| ui.add(egui::Slider::new(&mut em.cone, 0.0..=89.0).suffix("°")));
                                row(ui, tr!("Radius", "Raio"), |ui| ui.add(egui::Slider::new(&mut em.radius, 0.0..=5.0)));
                            }
                            "sphere" | "ring" => {
                                row(ui, tr!("Radius", "Raio"), |ui| ui.add(egui::Slider::new(&mut em.radius, 0.0..=20.0)));
                            }
                            _ => {}
                        }
                        row(ui, tr!("Most alive", "Máximo vivas"), |ui| ui.add(num(&mut em.max).range(1..=5000)));
                    });
                    egui::CollapsingHeader::new(tr!("Motion", "Movimento")).default_open(true).show(ui, |ui| {
                        row(ui, tr!("Speed", "Velocidade"), |ui| {
                            ui.add(num(&mut em.speed[0]).speed(0.05).range(0.0..=100.0));
                            ui.add(num(&mut em.speed[1]).speed(0.05).range(0.0..=100.0));
                        });
                        row(ui, tr!("Life (s)", "Vida (s)"), |ui| {
                            ui.add(num(&mut em.life[0]).speed(0.02).range(0.05..=30.0));
                            ui.add(num(&mut em.life[1]).speed(0.02).range(0.05..=30.0));
                        });
                        row(ui, tr!("Gravity", "Gravidade"), |ui| ui.add(egui::Slider::new(&mut em.gravity, -20.0..=10.0))).on_hover_text(tr!("Negative falls, positive rises (hot air)", "Negativo cai, positivo sobe (ar quente)"));
                        row(ui, tr!("Drag", "Arrasto"), |ui| ui.add(egui::Slider::new(&mut em.drag, 0.0..=5.0)));
                        row(ui, tr!("Spin (°/s)", "Giro (°/s)"), |ui| ui.add(egui::Slider::new(&mut em.spin, 0.0..=360.0)));
                        row(ui, tr!("Follows the object", "Segue o objeto"), |ui| ui.checkbox(&mut em.follow, ""));
                        row(ui, tr!("Bounces on the ground", "Quica no chão"), |ui| {
                            ui.checkbox(&mut em.collide, "");
                            if em.collide {
                                ui.add(num(&mut em.floor).speed(0.05).prefix(tr!("at ", "em ")).suffix(" m"));
                                ui.add(egui::Slider::new(&mut em.bounce, 0.0..=1.0).text(tr!("bounce", "quique")));
                            }
                        });
                    });
                    egui::CollapsingHeader::new(tr!("Look", "Aparência")).default_open(true).show(ui, |ui| {
                        row(ui, tr!("Sprite", "Formato"), |ui| {
                            for s in crate::fx::SPRITES {
                                ui.selectable_value(&mut em.sprite, s.to_string(), sprite_label(s));
                            }
                        });
                        row(ui, tr!("Size: start, end", "Tamanho: início, fim"), |ui| {
                            ui.add(num(&mut em.size_start).speed(0.01).range(0.0..=20.0));
                            ui.add(num(&mut em.size_end).speed(0.01).range(0.0..=20.0));
                        });
                        row(ui, tr!("Colour: start", "Cor: início"), |ui| color_edit(ui, &mut em.color_start));
                        row(ui, tr!("Colour: end", "Cor: fim"), |ui| color_edit(ui, &mut em.color_end));
                        row(ui, tr!("Opacity", "Opacidade"), |ui| ui.add(egui::Slider::new(&mut em.alpha, 0.0..=1.0)));
                        row(ui, tr!("Glows", "Brilha"), |ui| ui.checkbox(&mut em.glow, "").on_hover_text(tr!("Adds light (fire, magic) instead of covering (smoke, dust)", "Soma luz (fogo, magia) em vez de cobrir (fumaça, poeira)")));
                        row(ui, tr!("Stretch with speed", "Esticar com a velocidade"), |ui| ui.add(egui::Slider::new(&mut em.stretch, 0.0..=0.2)));
                    });
                    egui::CollapsingHeader::new(tr!("Light", "Luz")).default_open(em.light > 0.0).show(ui, |ui| {
                        row(ui, tr!("Brightness", "Brilho"), |ui| ui.add(egui::Slider::new(&mut em.light, 0.0..=8.0))).on_hover_text(tr!("A light at the emitter in its start colour; 0 for none", "Uma luz no emissor com a cor inicial; 0 desliga"));
                        if em.light > 0.0 {
                            row(ui, tr!("Reach", "Alcance"), |ui| ui.add(egui::Slider::new(&mut em.light_range, 0.5..=40.0)));
                            row(ui, tr!("Flicker", "Tremular"), |ui| ui.add(egui::Slider::new(&mut em.flicker, 0.0..=1.0)));
                        }
                    });
                });
                if save_as {
                    let em = em.clone();
                    let name = e.name.clone();
                    fx_to_save = Some((name, em));
                }
                if remove {
                    e.emitter = None;
                }
            }

            if let Some(d) = &mut e.decal {
                let picture = d.picture.clone();
                let remove = component(ui, "decal", tr!("🖼 Decal", "🖼 Decalque"), |ui| place_decal = crate::decal_ui::inspector(ui, d, &images));
                if d.picture != picture {
                    crate::decal_ui::keep_shape(&mut self.assets, &d.picture, &mut e.scale);
                }
                if remove {
                    e.decal = None;
                }
            }

            if let Some(s) = &mut e.sound {
                if component(ui, "sound", tr!("🔊 Sound", "🔊 Som"), |ui| try_sound = crate::sound::source_rows(ui, s, &sounds, trying)) {
                    e.sound = None;
                }
            }
            if let Some(z) = &mut e.echo {
                if component(ui, "echo", tr!("📣 Echo zone", "📣 Zona de eco"), |ui| crate::sound::zone_rows(ui, z)) {
                    e.echo = None;
                }
            }

            if let Some(a) = &mut e.area {
                let view = self.area_views.get(&a.scene);
                let mut open = false;
                let remove = component(ui, "area", tr!("🗺 Area", "🗺 Área"), |ui| open = crate::area_ui::rows(ui, a, &scenes, view));
                if open {
                    open_scene = Some(a.scene.clone());
                }
                if remove {
                    e.area = None;
                }
            }

            if let Some(p) = &mut e.physics {
                let remove = component(ui, "physics", tr!("⚛ Physics", "⚛ Física"), |ui| {
                    row(ui, tr!("Body", "Corpo"), |ui| {
                        ui.selectable_value(&mut p.kind, BodyKind::Static, tr!("Static", "Estático"));
                        ui.selectable_value(&mut p.kind, BodyKind::Dynamic, tr!("Dynamic", "Dinâmico"));
                    });
                    row(ui, tr!("Collider", "Colisor"), |ui| {
                        ui.selectable_value(&mut p.collider, ColliderShape::Box, tr!("Box", "Caixa"));
                        ui.selectable_value(&mut p.collider, ColliderShape::Sphere, tr!("Sphere", "Esfera"));
                        ui.selectable_value(&mut p.collider, ColliderShape::Mesh, tr!("Mesh", "Malha")).on_hover_text(tr!(
                            "Uses the triangles of the imported model. For static bodies with a model (levels, terrain); otherwise it works as a box.",
                            "Usa os triângulos do modelo importado. Para corpos estáticos com modelo (fases, terreno); nos outros casos funciona como caixa."
                        ));
                    });
                    row(ui, tr!("Trigger", "Gatilho"), |ui| {
                        ui.checkbox(&mut p.is_trigger, "").on_hover_text(tr!("Detects contact without blocking", "Detecta contato sem bloquear"))
                    });
                    if p.kind == BodyKind::Static && !p.is_trigger {
                        row(ui, tr!("Carries", "Carrega"), |ui| {
                            ui.checkbox(&mut p.carries, "").on_hover_text(tr!(
                                "When it moves or turns, who stands on it goes along: platforms, lifts, turning floors.",
                                "Quando ele se move ou gira, quem está em cima vai junto: plataformas, elevadores, pisos que giram."
                            ))
                        });
                    }
                    if p.kind == BodyKind::Dynamic {
                        row(ui, tr!("Gravity", "Gravidade"), |ui| ui.checkbox(&mut p.use_gravity, ""));
                        row(ui, tr!("Can rotate", "Pode girar"), |ui| {
                            ui.checkbox(&mut p.can_rotate, "").on_hover_text(tr!(
                                "Collisions make it spin, roll and tip over. Leave it off for characters.",
                                "As colisões fazem o corpo girar, rolar e tombar. Deixe desligado em personagens."
                            ))
                        });
                        row(ui, tr!("Bounciness", "Quique"), |ui| ui.add(egui::Slider::new(&mut p.bounciness, 0.0..=1.0)));
                        row(ui, tr!("Friction", "Atrito"), |ui| ui.add(egui::Slider::new(&mut p.friction, 0.0..=1.0)));
                    }
                    physics_extras(ui, p, rapier, &bodies);
                });
                if remove {
                    e.physics = None;
                }
            }

            if let Some(s) = &mut e.script {
                let remove = component(ui, "script", tr!("📜 Cryo Script", "📜 Script Cryo"), |ui| {
                    row(ui, tr!("File", "Arquivo"), |ui| {
                        let none = tr!("(none)", "(nenhum)");
                        let shown = if s.path.is_empty() { none.as_str() } else { s.path.as_str() };
                        egui::ComboBox::from_id_salt("script_path")
                            .selected_text(shown.rsplit('/').next().unwrap_or(shown).to_string())
                            .show_ui(ui, |ui| {
                                for f in &scripts {
                                    if ui.selectable_label(&s.path == f, f).clicked() && &s.path != f {
                                        s.path = f.clone();
                                        s.props.clear();
                                    }
                                }
                            });
                    });
                    ui.horizontal(|ui| {
                        if !s.path.is_empty() && ui.button(tr!("✏ Edit", "✏ Editar")).clicked() {
                            open_script = Some(s.path.clone());
                        }
                        if ui.button(tr!("+ New script", "+ Novo script")).clicked() {
                            new_script = true;
                        }
                    });
                    match &props {
                        Some(Ok(list)) => {
                            if !list.is_empty() {
                                ui.separator();
                            }
                            for (name, _ty, default) in list {
                                let Some(default) = value_to_prop(default) else { continue };
                                let mut cur = match s.props.get(name) {
                                    // if the prop type changed in the script, fall back to the default
                                    Some(v) if std::mem::discriminant(v) == std::mem::discriminant(&default) => v.clone(),
                                    _ => default.clone(),
                                };
                                let overridden = cur != default;
                                let changed = match &mut cur {
                                    PropValue::Vec3(v) => {
                                        let mut g = Vec3::new(v[0] as f32, v[1] as f32, v[2] as f32);
                                        let c = vec3_row(ui, name, &mut g, 0.05);
                                        *v = [g.x as f64, g.y as f64, g.z as f64];
                                        c
                                    }
                                    other => row(ui, name, |ui| match other {
                                        PropValue::Num(n) => ui.add(num(n).speed(0.05).max_decimals(3)).changed(),
                                        PropValue::Bool(b) => ui.checkbox(b, "").changed(),
                                        PropValue::Text(t) => ui.text_edit_singleline(t).changed(),
                                        PropValue::Vec3(_) => false,
                                    }),
                                };
                                if changed {
                                    if cur == default {
                                        s.props.remove(name);
                                    } else {
                                        s.props.insert(name.clone(), cur);
                                    }
                                } else if overridden && !list.is_empty() {
                                    // keeps the custom value
                                }
                            }
                        }
                        Some(Err(err)) => {
                            ui.colored_label(Color32::from_rgb(240, 110, 110), format!("⚠ {err}"));
                        }
                        None => {
                            ui.label(RichText::new(tr!("Choose a .cryo file", "Escolha um arquivo .cryo")).weak());
                        }
                    }
                });
                if remove {
                    e.script = None;
                }
            }

            ui.add_space(8.0);
            ui.vertical_centered(|ui| {
                ui.menu_button(tr!("+ Add component", "+ Adicionar componente"), |ui| {
                    if e.mesh.is_none() && ui.button(tr!("■ Mesh", "■ Malha")).clicked() {
                        e.mesh = Some(MeshRenderer::primitive(Shape::Cube));
                        ui.close();
                    }
                    if e.physics.is_none() && ui.button(tr!("⚛ Physics", "⚛ Física")).clicked() {
                        let col = match e.mesh.as_ref().map(|m| m.shape) {
                            Some(Shape::Sphere) => ColliderShape::Sphere,
                            _ => ColliderShape::Box,
                        };
                        e.physics = Some(Physics::new(BodyKind::Dynamic, col));
                        ui.close();
                    }
                    if e.script.is_none() && ui.button(tr!("📜 Cryo Script", "📜 Script Cryo")).clicked() {
                        e.script = Some(ScriptRef::default());
                        ui.close();
                    }
                    if e.light.is_none() && ui.button(tr!("☀ Light", "☀ Luz")).clicked() {
                        e.light = Some(Light {
                            kind: LightKind::Point,
                            color: [1.0; 3],
                            intensity: 1.5,
                            range: 10.0,
                            angle: 35.0,
                            shadows: true,
                            shadow_distance: crate::scene::shadow_reach(),
                        });
                        ui.close();
                    }
                    if e.camera.is_none() && ui.button(tr!("🎥 Camera", "🎥 Câmera")).clicked() {
                        e.camera = Some(Camera::default());
                        ui.close();
                    }
                    if e.emitter.is_none() && ui.button(tr!("✨ Particles", "✨ Partículas")).clicked() {
                        e.emitter = crate::fx::effect("campfire");
                        ui.close();
                    }
                    if e.decal.is_none() && ui.button(tr!("🖼 Decal", "🖼 Decalque")).clicked() {
                        e.decal = Some(crate::decal::with_picture("hole").0);
                        ui.close();
                    }
                    if e.sound.is_none() && ui.button(tr!("🔊 Sound", "🔊 Som")).clicked() {
                        e.sound = Some(Default::default());
                        ui.close();
                    }
                    if e.echo.is_none() && ui.button(tr!("📣 Echo zone", "📣 Zona de eco")).clicked() {
                        e.echo = Some(Default::default());
                        ui.close();
                    }
                    if e.area.is_none() && ui.button(tr!("🗺 Area", "🗺 Área")).clicked() {
                        e.area = Some(Default::default());
                        ui.close();
                    }
                    if e.agent.is_none() && ui.button(tr!("🚶 Nav Agent", "🚶 Agente de navegação")).clicked() {
                        e.agent = Some(Default::default());
                        ui.close();
                    }
                });
            });

            if let Some(file) = open_scene {
                self.ask(crate::app::Pending::Scene(file));
            }
            if edit_mesh {
                self.start_mesh_edit(id);
            }
            if edit_terrain {
                self.start_terrain_edit(id);
            }
            if try_sound {
                self.try_sound(id);
            }
            if place_decal {
                self.start_placing(id);
            }
            if let Some((model, ask)) = clips_asked {
                self.answer_clips(id, &model, ask);
            }
            if open_graph {
                self.anim_graph = Some(crate::anim_ui::GraphUi { entity: id, ..Default::default() });
            }
            if let Some((name, em)) = fx_to_save {
                // effects/<name>.cryofx, never over an existing file
                let dir = self.project_dir.join("effects");
                let base: String = name.chars().map(|c| if c.is_alphanumeric() { c } else { '_' }).collect();
                let mut rel = format!("effects/{base}.cryofx");
                let mut n = 2;
                while self.project_dir.join(&rel).exists() {
                    rel = format!("effects/{base}_{n}.cryofx");
                    n += 1;
                }
                let res = std::fs::create_dir_all(&dir).map_err(|e| e.to_string()).and_then(|_| std::fs::write(self.project_dir.join(&rel), serde_json::to_string_pretty(&em).unwrap_or_default()).map_err(|e| e.to_string()));
                match res {
                    Ok(()) => self.info(tr!("Effect saved: {rel}", "Efeito salvo: {rel}")),
                    Err(e) => self.error(e),
                }
            }
            if new_script {
                let base = self.scene.get(id).map(|e| e.name.clone()).unwrap_or_default();
                match project::create_script(&self.project_dir, &base) {
                    Ok(rel) => {
                        if let Some(s) = self.scene.get_mut(id).and_then(|e| e.script.as_mut()) {
                            s.path = rel.clone();
                            s.props.clear();
                        }
                        open_script = Some(rel);
                    }
                    Err(e) => self.error(tr!("Could not create the script: {e}", "Não foi possível criar o script: {e}")),
                }
            }
            if let Some(rel) = open_script {
                self.open_script(&rel);
            }
        });
    }

    fn scene_settings(&mut self, ui: &mut egui::Ui) {
        if self.editing_prefab() {
            return self.prefab_note(ui);
        }
        ui.label(RichText::new(tr!("Scene settings", "Configurações da cena")).strong());
        ui.label(RichText::new(tr!("Select an object to see its components.", "Selecione um objeto para ver os componentes.")).weak().small());
        ui.add_space(6.0);
        row(ui, tr!("Ambient light", "Luz ambiente"), |ui| color_edit(ui, &mut self.scene.ambient));
        row(ui, tr!("Sky (top)", "Céu (topo)"), |ui| color_edit(ui, &mut self.scene.sky_top));
        row(ui, tr!("Sky (horizon)", "Céu (horizonte)"), |ui| color_edit(ui, &mut self.scene.sky_horizon));
        row(ui, tr!("Relief", "Relevo"), |ui| {
            ui.add(egui::Slider::new(&mut self.scene.relief, 0.0..=3.0)).on_hover_text(tr!(
                "Textures also bump the lighting, as if the surface had depth: joints between stones, rivets, scratches. 0 turns it off.",
                "As texturas também afetam a iluminação, como se a superfície tivesse profundidade: juntas entre pedras, rebites, arranhões. 0 desliga."
            ))
        });
        row(ui, tr!("Bloom", "Brilho das luzes"), |ui| {
            ui.add(egui::Slider::new(&mut self.scene.bloom, 0.0..=2.0))
                .on_hover_text(tr!("A soft glow around lights and very bright surfaces.", "Um brilho suave em volta de luzes e superfícies muito claras."))
        });
        row(ui, tr!("Ambient occlusion", "Oclusão de ambiente"), |ui| {
            ui.add(egui::Slider::new(&mut self.scene.ssao, 0.0..=1.5))
                .on_hover_text(tr!("Darkens creases, corners and the ground under objects.", "Escurece frestas, cantos e o chão embaixo dos objetos."))
        });
        row(ui, tr!("Reflections", "Reflexos"), |ui| {
            ui.add(egui::Slider::new(&mut self.scene.reflections, 0.0..=1.5)).on_hover_text(tr!(
                "Glossy surfaces reflect what is on screen (needs Relief). Costs the most of the three.",
                "Superfícies brilhantes refletem o que está na tela (precisa de Relevo). É o mais pesado dos três."
            ))
        });
        row(ui, tr!("Bounced light", "Luz rebatida"), |ui| {
            ui.add(egui::Slider::new(&mut self.scene.indirect, 0.0..=2.0)).on_hover_text(tr!(
                "Lamps also light their surroundings softly from every side, as if their light bounced off walls and floor.",
                "As luzes também iluminam suavemente o entorno por todos os lados, como se a luz rebatesse em paredes e chão."
            ))
        });
        row(ui, tr!("Fog", "Névoa"), |ui| {
            ui.add(egui::Slider::new(&mut self.scene.fog, 0.0..=0.12)).on_hover_text(tr!(
                "Distant objects fade into the horizon colour. 0 turns it off.",
                "Objetos distantes somem na cor do horizonte. 0 desliga."
            ))
        });
        row(ui, tr!("Gravity", "Gravidade"), |ui| ui.add(num(&mut self.scene.gravity).speed(0.05).suffix(" m/s²")));

        row(ui, tr!("Physics", "Física"), |ui| {
            use crate::scene::PhysicsEngine;
            ui.selectable_value(&mut self.scene.physics_engine, PhysicsEngine::Classic, tr!("Classic", "Clássica"))
                .on_hover_text(tr!("Cryo's own simple physics (scenes made before 0.23)", "A física simples da própria Cryo (cenas feitas antes da 0.23)"));
            ui.selectable_value(&mut self.scene.physics_engine, PhysicsEngine::Rapier, "Rapier").on_hover_text(tr!(
                "The Rapier engine: stable stacks, joints, character controller (steps and slopes), fast bodies that never pass through walls",
                "O motor Rapier: pilhas estáveis, juntas, controlador de personagem (degraus e rampas), corpos rápidos que não atravessam paredes"
            ));
        });

        row(ui, tr!("Two players", "Dois jogadores"), |ui| {
            let of = |stacked: bool| if stacked { tr!("One above the other", "Um sobre o outro") } else { tr!("Side by side", "Lado a lado") };
            egui::ComboBox::from_id_salt("stacked").selected_text(of(self.scene.stacked)).show_ui(ui, |ui| {
                for stacked in [false, true] {
                    ui.selectable_value(&mut self.scene.stacked, stacked, of(stacked));
                }
            })
            .response
            .on_hover_text(tr!("How the screen is divided, when cameras of the scene belong to players", "Como a tela é dividida, quando câmeras da cena são de jogadores"));
        });

        ui.add_space(8.0);
        egui::CollapsingHeader::new(tr!("🚶 Navigation", "🚶 Navegação")).id_salt("nav_settings").default_open(self.show_nav).show(ui, |ui| {
            ui.label(RichText::new(tr!(
                "Where Nav Agents can walk, baked from the static colliders. Scripts: self.move_to(point), self.chase(entity), scene.path(a, b).",
                "Onde os Nav Agents podem andar, calculado dos colisores estáticos. Scripts: self.move_to(ponto), self.chase(entidade), scene.path(a, b)."
            )).weak().small());
            let n = &mut self.scene.navigation;
            let before = n.clone();
            row(ui, tr!("Agent radius", "Raio do agente"), |ui| ui.add(num(&mut n.agent_radius).speed(0.01).range(0.0..=3.0).suffix(" m")));
            row(ui, tr!("Agent height", "Altura do agente"), |ui| ui.add(num(&mut n.agent_height).speed(0.02).range(0.2..=10.0).suffix(" m")));
            row(ui, tr!("Steepest slope", "Rampa máxima"), |ui| ui.add(num(&mut n.max_slope).speed(0.5).range(0.0..=89.0).suffix("°")));
            row(ui, tr!("Highest step", "Degrau máximo"), |ui| ui.add(num(&mut n.step).speed(0.01).range(0.0..=3.0).suffix(" m")));
            row(ui, tr!("Detail", "Detalhe"), |ui| ui.add(num(&mut n.cell).speed(0.01).range(0.1..=2.0).suffix(" m")))
                .on_hover_text(tr!("Size of a column of the grid: smaller follows walls more closely but bakes slower.", "Tamanho de uma coluna da grade: menor segue as paredes de perto, mas calcula mais devagar."));
            let changed = *n != before;
            ui.horizontal(|ui| {
                if ui.button(tr!("Bake and show", "Calcular e mostrar")).clicked() || (changed && self.show_nav) {
                    let t = std::time::Instant::now();
                    let mut copy = self.scene.clone();
                    crate::physics::fill_missing_colliders(&mut copy, &self.project_dir);
                    let nav = crate::navmesh::NavMesh::bake(&copy, &copy.navigation);
                    self.info(tr!("Navigation baked: {} walkable spots in {:.0} ms", "Navegação calculada: {} pontos de chão em {:.0} ms", nav.count(), t.elapsed().as_secs_f32() * 1000.0));
                    self.nav_preview = Some(std::sync::Arc::new(nav));
                    self.show_nav = true;
                }
                if self.nav_preview.is_some() {
                    ui.checkbox(&mut self.show_nav, tr!("Show", "Mostrar"));
                }
            });
        });
    }

    // ------------------------------------------------------------------
    // Content browser
    // ------------------------------------------------------------------
    pub fn content_browser(&mut self, ui: &mut egui::Ui) {
        let mut go: Option<String> = None;
        let mut place: Option<String> = None;
        ui.horizontal(|ui| {
            if ui.add_enabled(!self.browser_dir.is_empty(), egui::Button::new("⬆")).clicked() {
                go = Some(match self.browser_dir.rsplit_once('/') {
                    Some((parent, _)) => parent.to_string(),
                    None => String::new(),
                });
            }
            if ui.button(tr!("⬇ Import", "⬇ Importar")).on_hover_text(tr!("Models (.obj, .gltf, .glb, .fbx), textures (.png, .jpg, .dds, .ktx2) and sounds (.wav, .ogg, .mp3).\nYou can also drag files onto the window.", "Modelos (.obj, .gltf, .glb, .fbx), texturas (.png, .jpg, .dds, .ktx2) e sons (.wav, .ogg, .mp3).\nTambém dá para arrastar os arquivos para a janela.")).clicked() {
                self.import_dialog();
            }
            if ui.button("+ Script").clicked() {
                match project::create_script(&self.project_dir, "NewScript") {
                    Ok(rel) => {
                        self.browser_dir = "scripts".into();
                        self.open_script(&rel);
                    }
                    Err(e) => self.error(tr!("Could not create the script: {e}", "Não foi possível criar o script: {e}")),
                }
            }
            ui.separator();
            if ui.link(tr!("Project", "Projeto")).clicked() {
                go = Some(String::new());
            }
            let mut acc = String::new();
            for part in self.browser_dir.clone().split('/').filter(|p| !p.is_empty()) {
                acc = if acc.is_empty() { part.to_string() } else { format!("{acc}/{part}") };
                ui.label("›");
                if ui.link(part).clicked() {
                    go = Some(acc.clone());
                }
            }
        });
        ui.separator();

        let entries = project::list_dir(&self.project_dir, &self.browser_dir);
        let mut open: Option<(String, bool)> = None;
        let mut compress: Option<(String, crate::texcomp::Kind)> = None;
        ScrollArea::vertical().auto_shrink([false, false]).show(ui, |ui| {
            if entries.is_empty() {
                ui.label(RichText::new(tr!("Empty folder", "Pasta vazia")).weak());
            }
            ui.horizontal_wrapped(|ui| {
                ui.spacing_mut().item_spacing = egui::vec2(8.0, 8.0);
                for entry in &entries {
                    let ext = crate::assets::ext_of(&entry.name);
                    let ext = ext.as_str();
                    let clips = crate::clips::is_clip(&self.project_dir, &entry.rel);
                    let (icon, color) = if entry.is_dir {
                        ("📁", Color32::from_rgb(230, 190, 90))
                    } else if ext == SCRIPT_EXT {
                        ("📜", Color32::from_rgb(120, 200, 255))
                    } else if ext == SCENE_EXT {
                        ("🎬", Color32::from_rgb(160, 220, 140))
                    } else if ext == crate::scene::PREFAB_EXT {
                        ("🔗", crate::prefab_ui::PREFAB_BLUE)
                    } else if clips {
                        (crate::clips::ICON, Color32::from_rgb(150, 235, 150))
                    } else if crate::assets::MODEL_EXTS.contains(&ext) {
                        ("◆", Color32::from_rgb(120, 230, 240))
                    } else if crate::assets::IMAGE_EXTS.contains(&ext) {
                        ("🖼", Color32::from_rgb(230, 150, 220))
                    } else if crate::assets::SOUND_EXTS.contains(&ext) {
                        ("♫", Color32::from_rgb(250, 190, 110))
                    } else {
                        ("📄", Color32::GRAY)
                    };
                    let current = self.editor.path.as_deref() == Some(entry.rel.as_str())
                        || (self.scene_path == entry.rel);
                    let (rect, resp) = ui.allocate_exact_size(egui::vec2(92.0, 78.0), if entry.is_dir { Sense::click() } else { Sense::click_and_drag() });
                    let bg = if resp.hovered() {
                        Color32::from_rgb(62, 62, 68)
                    } else {
                        Color32::from_rgb(46, 46, 50)
                    };
                    ui.painter().rect_filled(rect, 5.0, bg);
                    if current {
                        ui.painter().rect_stroke(rect, 5.0, egui::Stroke::new(1.5, ACCENT), egui::StrokeKind::Inside);
                    }
                    ui.painter().text(
                        rect.center_top() + egui::vec2(0.0, 8.0),
                        egui::Align2::CENTER_TOP,
                        icon,
                        egui::FontId::proportional(30.0),
                        color,
                    );
                    let mut name = entry.name.clone();
                    if name.chars().count() > 14 {
                        name = name.chars().take(13).collect::<String>() + "…";
                    }
                    ui.painter().text(
                        rect.center_bottom() + egui::vec2(0.0, -7.0),
                        egui::Align2::CENTER_BOTTOM,
                        name,
                        egui::FontId::proportional(11.5),
                        Color32::from_gray(215),
                    );
                    let tip = if clips {
                        tr!("{}\nDouble-click: give its clips to the selected character\nOr drag it onto a character", "{}\nDuplo clique: dar os clipes dele ao personagem selecionado\nOu arraste para cima de um personagem", entry.rel)
                    } else if crate::assets::MODEL_EXTS.contains(&ext) {
                        tr!("{}\nDouble-click: add to the scene", "{}\nDuplo clique: adicionar à cena", entry.rel)
                    } else if ext == "dds" || ext == "ktx2" {
                        let fmt = self.assets.texture(&entry.rel).map(|t| match &t.gpu {
                            Some(g) => tr!("{} {}×{}, {} mip levels, {} KB", "{} {}×{}, {} níveis de mip, {} KB", g.format.name(), t.width, t.height, g.levels.len(), g.bytes() / 1024),
                            None => format!("{}×{}", t.width, t.height),
                        });
                        tr!("{}\n{}\nDouble-click: apply as a texture to the selected object", "{}\n{}\nDuplo clique: aplicar como textura no objeto selecionado", entry.rel, fmt.unwrap_or_default())
                    } else if crate::assets::IMAGE_EXTS.contains(&ext) {
                        tr!("{}\nDouble-click: apply as a texture to the selected object\nRight-click: compress to .dds", "{}\nDuplo clique: aplicar como textura no objeto selecionado\nBotão direito: comprimir em .dds", entry.rel)
                    } else if ext == crate::scene::PREFAB_EXT {
                        tr!("{}\nDouble-click: edit it by itself\nDrag to the Scene: place a linked copy", "{}\nDuplo clique: editar sozinho\nArraste para a Cena: colocar uma cópia vinculada", entry.rel)
                    } else {
                        entry.rel.clone()
                    };
                    if !entry.is_dir {
                        resp.dnd_set_drag_payload(ContentFile(entry.rel.clone()));
                        if resp.dragged() {
                            if let Some(p) = ui.ctx().pointer_interact_pos() {
                                let layer = egui::LayerId::new(egui::Order::Tooltip, egui::Id::new("dragged_file"));
                                ui.ctx().layer_painter(layer).text(p + egui::vec2(14.0, 0.0), egui::Align2::LEFT_CENTER, format!("{icon} {}", entry.name), egui::FontId::proportional(14.0), Color32::WHITE);
                            }
                        }
                    }
                    let resp = resp.on_hover_text(tip);
                    if resp.clicked() {
                        // a folder opens with one click: the second one of who gives two falls
                        // on something that was not there
                        let quick = resp.double_clicked() || resp.triple_clicked();
                        let before = std::mem::replace(&mut self.browser_clicked, entry.rel.clone());
                        if entry.is_dir && !quick || !entry.is_dir && quick && before == entry.rel {
                            open = Some((entry.rel.clone(), entry.is_dir));
                            self.browser_clicked.clear();
                        }
                    }
                    if ext == crate::scene::PREFAB_EXT {
                        resp.context_menu(|ui| {
                            if ui.button(tr!("Edit by itself", "Editar sozinho")).clicked() {
                                open = Some((entry.rel.clone(), false));
                                ui.close();
                            }
                            if ui.button(tr!("Place a copy in the scene", "Colocar uma cópia na cena")).clicked() {
                                place = Some(entry.rel.clone());
                                ui.close();
                            }
                        });
                    } else if ["png", "jpg", "jpeg"].contains(&ext) {
                        resp.context_menu(|ui| {
                            if ui.button(tr!("Compress to .dds (colour: BC1 / BC3)", "Comprimir em .dds (cor: BC1 / BC3)")).clicked() {
                                compress = Some((entry.rel.clone(), crate::texcomp::Kind::Holes));
                                ui.close();
                            }
                            if ui.button(tr!("Compress to .dds (normal map: BC5)", "Comprimir em .dds (normal map: BC5)")).clicked() {
                                compress = Some((entry.rel.clone(), crate::texcomp::Kind::Normal));
                                ui.close();
                            }
                        });
                    }
                }
            });
        });

        if let Some(rel) = place {
            if self.playing() {
                self.info(tr!("Stop the game before adding objects to the scene.", "Pare o jogo antes de adicionar objetos à cena."));
            } else {
                self.add_prefab_to_scene(&rel);
            }
        }
        if let Some((rel, kind)) = compress {
            self.compress_texture_file(&rel, kind);
        }
        if let Some((rel, is_dir)) = open {
            if is_dir {
                go = Some(rel);
            } else if rel.ends_with(&format!(".{SCRIPT_EXT}")) {
                self.open_script(&rel);
            } else if rel.ends_with(&format!(".{}", crate::scene::PREFAB_EXT)) {
                self.open_prefab(&rel);
            } else if rel.ends_with(&format!(".{SCENE_EXT}")) {
                if self.playing() {
                    self.info(tr!("Stop the game before opening another scene.", "Pare o jogo antes de abrir outra cena."));
                } else {
                    self.ask(crate::app::Pending::Scene(rel));
                }
            } else {
                let ext = crate::assets::ext_of(&rel);
                if crate::clips::only_clips(&self.project_dir.join(&rel)) {
                    self.use_clips(&[rel]);
                } else if crate::assets::MODEL_EXTS.contains(&ext.as_str()) {
                    // double-click on a model: place it in the scene
                    if self.playing() {
                        self.info(tr!("Stop the game before adding objects to the scene.", "Pare o jogo antes de adicionar objetos à cena."));
                    } else {
                        self.add_model_to_scene(&rel);
                    }
                } else if crate::assets::IMAGE_EXTS.contains(&ext.as_str()) {
                    // double-click on an image: apply it as a texture to the selected object
                    let target = self.selected.and_then(|id| self.scene.get_mut(id)).and_then(|e| e.mesh.as_mut());
                    match target {
                        Some(m) => m.texture = Some(rel.clone()),
                        None => self.info(tr!("Select an object with a mesh to apply the texture.", "Selecione um objeto com malha para aplicar a textura.")),
                    }
                }
            }
        }
        if let Some(dir) = go {
            self.browser_dir = dir;
        }
    }

    // ------------------------------------------------------------------
    // Console
    // ------------------------------------------------------------------
    pub fn console(&mut self, ui: &mut egui::Ui) {
        ui.horizontal(|ui| {
            if ui.button(tr!("🗑 Clear", "🗑 Limpar")).clicked() {
                self.logs.clear();
            }
            let errors = self.logs.iter().filter(|l| l.level == LogLevel::Error).count();
            let warns = self.logs.iter().filter(|l| l.level == LogLevel::Warn).count();
            ui.label(RichText::new(tr!("{} messages", "{} mensagens", self.logs.len())).weak());
            if warns > 0 {
                ui.colored_label(Color32::from_rgb(240, 200, 90), format!("⚠ {warns}"));
            }
            if errors > 0 {
                ui.colored_label(Color32::from_rgb(240, 110, 110), format!("⛔ {errors}"));
            }
        });
        ui.separator();
        ScrollArea::vertical().auto_shrink([false, false]).stick_to_bottom(true).show(ui, |ui| {
            for line in &self.logs {
                let (color, prefix) = match line.level {
                    LogLevel::Info => (Color32::from_gray(205), "  "),
                    LogLevel::Warn => (Color32::from_rgb(240, 200, 90), "⚠ "),
                    LogLevel::Error => (Color32::from_rgb(240, 110, 110), "⛔ "),
                };
                ui.label(RichText::new(format!("{prefix}{}", line.text)).monospace().color(color));
            }
        });
    }
}

fn shape_label(s: &str) -> String {
    match s {
        "point" => tr!("Point", "Ponto"),
        "sphere" => tr!("Sphere", "Esfera"),
        "box" => tr!("Box", "Caixa"),
        "cone" => tr!("Cone (up)", "Cone (para cima)"),
        "ring" => tr!("Ring", "Anel"),
        o => o.to_string(),
    }
}

fn sprite_label(s: &str) -> String {
    match s {
        "soft" => tr!("Soft", "Suave"),
        "spark" => tr!("Spark", "Faísca"),
        "smoke" => tr!("Smoke", "Fumaça"),
        "star" => tr!("Star", "Estrela"),
        "ring" => tr!("Ring", "Anel"),
        "flame" => tr!("Flame", "Chama"),
        o => o.to_string(),
    }
}

/// Collision layers, character controller, fast bodies and joints of a Physics component.
fn physics_extras(ui: &mut egui::Ui, p: &mut crate::scene::Physics, rapier: bool, bodies: &[(u64, String)]) {
    use crate::scene::{BodyKind, Joint, JointKind};
    row(ui, tr!("Layer", "Camada"), |ui| {
        ui.add(num(&mut p.layer).range(0..=15));
        ui.menu_button(tr!("Collides with…", "Colide com…"), |ui| {
            ui.horizontal_wrapped(|ui| {
                ui.set_max_width(260.0);
                for l in 0..16u32 {
                    let mut on = p.mask & (1 << l) != 0;
                    if ui.checkbox(&mut on, format!("{l}")).changed() {
                        if on {
                            p.mask |= 1 << l;
                        } else {
                            p.mask &= !(1 << l);
                        }
                    }
                }
            });
            ui.horizontal(|ui| {
                if ui.small_button(tr!("All", "Todas")).clicked() {
                    p.mask = u32::MAX;
                }
                if ui.small_button(tr!("None", "Nenhuma")).clicked() {
                    p.mask = 0;
                }
            });
        })
        .response
        .on_hover_text(tr!("Two bodies collide only when each one collides with the other's layer", "Dois corpos só colidem quando cada um colide com a camada do outro"));
    });
    let note = if rapier { String::new() } else { tr!(" (Rapier physics: Scene settings)", " (física Rapier: Configurações da cena)") };
    if p.kind == BodyKind::Dynamic {
        ui.add_enabled_ui(rapier, |ui| {
            ui.checkbox(&mut p.character, tr!("Character controller{}", "Controlador de personagem{}", note)).on_hover_text(tr!(
                "Climbs steps, walks up slopes, sticks to the ground going down, slides along walls and pushes loose things. Scripts set its velocity as usual.",
                "Sobe degraus e rampas, gruda no chão na descida, desliza nas paredes e empurra o que está solto. Os scripts definem a velocidade como sempre."
            ));
            ui.checkbox(&mut p.ccd, tr!("Fast moving (CCD){}", "Rápido (CCD){}", note))
                .on_hover_text(tr!("Bullets and thrown objects never pass through thin walls", "Balas e objetos arremessados nunca atravessam paredes finas"));
        });
    }
    ui.add_enabled_ui(rapier, |ui| {
        match &mut p.joint {
            None => {
                let button = ui.menu_button(tr!("+ Joint", "+ Junta"), |ui| {
                    for k in JointKind::ALL {
                        if ui.button(joint_name(k)).clicked() {
                            p.joint = Some(Joint::new(k));
                            ui.close();
                        }
                    }
                });
                button.response.on_disabled_hover_text(note.trim());
            }
            Some(j) => {
                let mut remove = false;
                egui::Frame::group(ui.style()).inner_margin(4.0).show(ui, |ui| {
                    ui.horizontal(|ui| {
                        ui.label(RichText::new(tr!("Joint", "Junta")).strong());
                        egui::ComboBox::from_id_salt("joint_kind").selected_text(joint_name(j.kind)).show_ui(ui, |ui| {
                            for k in JointKind::ALL {
                                ui.selectable_value(&mut j.kind, k, joint_name(k));
                            }
                        });
                        if ui.small_button("🗑").clicked() {
                            remove = true;
                        }
                    });
                    row(ui, tr!("To", "Com"), |ui| {
                        let shown = bodies.iter().find(|b| b.0 == j.other).map(|b| b.1.clone()).unwrap_or_else(|| tr!("(the world)", "(o mundo)"));
                        egui::ComboBox::from_id_salt("joint_other").selected_text(shown).show_ui(ui, |ui| {
                            ui.selectable_value(&mut j.other, 0, tr!("(the world)", "(o mundo)"));
                            for (bid, name) in bodies {
                                ui.selectable_value(&mut j.other, *bid, name);
                            }
                        });
                    });
                    row(ui, tr!("Anchor", "Ponto"), |ui| {
                        for v in &mut j.anchor {
                            ui.add(num(v).speed(0.01).max_decimals(2));
                        }
                    });
                    match j.kind {
                        JointKind::Hinge => {
                            row(ui, tr!("Axis", "Eixo"), |ui| {
                                for v in &mut j.axis {
                                    ui.add(num(v).speed(0.01).max_decimals(2));
                                }
                            });
                            row(ui, tr!("Limits", "Limites"), |ui| {
                                ui.add(num(&mut j.limits[0]).speed(1.0).suffix("°"));
                                ui.add(num(&mut j.limits[1]).speed(1.0).suffix("°"));
                            });
                        }
                        JointKind::Spring => {
                            row(ui, tr!("Rest length", "Comprimento"), |ui| ui.add(num(&mut j.length).speed(0.01).range(0.0..=100.0).suffix(" m")));
                            row(ui, tr!("Stiffness", "Rigidez"), |ui| ui.add(num(&mut j.stiffness).speed(0.5).range(0.0..=10000.0)));
                            row(ui, tr!("Damping", "Amortecimento"), |ui| ui.add(num(&mut j.damping).speed(0.05).range(0.0..=1000.0)));
                        }
                        JointKind::Rope => {
                            row(ui, tr!("Length", "Comprimento"), |ui| ui.add(num(&mut j.length).speed(0.01).range(0.01..=100.0).suffix(" m")));
                        }
                        _ => {}
                    }
                });
                if remove {
                    p.joint = None;
                }
            }
        }
    });
}

fn joint_name(k: crate::scene::JointKind) -> String {
    use crate::scene::JointKind;
    match k {
        JointKind::Hinge => tr!("Hinge (door, wheel)", "Dobradiça (porta, roda)"),
        JointKind::Ball => tr!("Ball (chain, shoulder)", "Bola (corrente, ombro)"),
        JointKind::Fixed => tr!("Fixed (glued)", "Fixa (colada)"),
        JointKind::Spring => tr!("Spring", "Mola"),
        JointKind::Rope => tr!("Rope", "Corda"),
    }
}
