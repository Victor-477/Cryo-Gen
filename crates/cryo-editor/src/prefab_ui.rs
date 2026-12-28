//! The editor side of linked prefabs: the bar on top of the Inspector (which prefab, what this
//! copy changed, Apply / Revert / Unpack), and keeping copies up to date when prefab files
//! change on disk.

use crate::app::State;
use crate::prefab;
use crate::scene::Entity;
use eframe::egui::{self, Color32, RichText};
use std::collections::HashMap;

/// Colour of entities linked to a prefab (Hierarchy and Inspector).
pub const PREFAB_BLUE: Color32 = Color32::from_rgb(110, 175, 255);

/// Prefabs as the copies in the scene were last brought up to date with them. Overrides are
/// measured against these, so a prefab changing on disk is never mistaken for a change made
/// to a copy.
#[derive(Default)]
pub struct PrefabCache {
    pub loaded: HashMap<String, Result<Vec<Entity>, String>>,
    /// Size and time of every prefab file, to notice changes.
    pub stamp: u64,
    pub checked: Option<std::time::Instant>,
    /// A prefab was saved from this editor: the copies follow it without waiting for the check.
    pub saved: bool,
}

impl State {
    /// A prefab as last loaded (loads it the first time).
    pub fn prefab_source(&mut self, file: &str) -> Result<Vec<Entity>, String> {
        let dir = self.project_dir.clone();
        self.prefabs.loaded.entry(file.to_string()).or_insert_with(|| prefab::load(&dir, file)).clone()
    }

    /// Writes into every copy's links what it changed compared to its prefab.
    pub fn refresh_prefab_overrides(&mut self) {
        for (root, file) in prefab::instance_roots(&self.scene.entities) {
            if let Ok(src) = self.prefab_source(&file) {
                prefab::refresh_overrides(&mut self.scene.entities, root, &src);
            }
        }
    }

    /// Brings every copy up to date; with `reload`, prefabs are read again from disk first.
    pub fn resync_prefabs(&mut self, reload: bool) {
        if reload {
            self.prefabs.loaded.clear();
        }
        for p in self.sync_copies() {
            self.error(p);
        }
        self.fix_selection_pub();
    }

    /// The same without a word about prefabs that cannot be read: gives the problems.
    pub fn sync_copies(&mut self) -> Vec<String> {
        let dir = self.project_dir.clone();
        let loaded = &mut self.prefabs.loaded;
        self.scene
            .sync_prefabs_with(&mut |file| loaded.entry(file.to_string()).or_insert_with(|| prefab::load(&dir, file)).clone())
    }

    fn prefab_stamp(&self) -> u64 {
        use std::hash::{Hash, Hasher};
        let mut h = std::collections::hash_map::DefaultHasher::new();
        for rel in crate::project::list_files(&self.project_dir, crate::scene::PREFAB_EXT) {
            rel.hash(&mut h);
            if let Ok(m) = std::fs::metadata(self.project_dir.join(&rel)) {
                m.len().hash(&mut h);
                if let Ok(t) = m.modified() {
                    t.hash(&mut h);
                }
            }
        }
        h.finish()
    }

    /// Called every frame in the editor: about once a second, looks for prefab files changed
    /// (by "Apply", another window or a text editor) and updates the copies.
    pub fn watch_prefabs(&mut self) {
        if self.playing() || self.game_only {
            return;
        }
        let saved = std::mem::take(&mut self.prefabs.saved);
        if !saved && self.prefabs.checked.map(|t| t.elapsed().as_secs_f32() < 1.0).unwrap_or(false) {
            return;
        }
        self.prefabs.checked = Some(std::time::Instant::now());
        let stamp = self.prefab_stamp();
        if stamp == self.prefabs.stamp && !saved {
            return;
        }
        let first = self.prefabs.stamp == 0 && !saved;
        self.prefabs.stamp = stamp;
        if first || prefab::instance_roots(&self.scene.entities).is_empty() {
            self.prefabs.loaded.clear();
            return;
        }
        self.note_changes();
        self.at_rest(|st| {
            st.refresh_prefab_overrides();
            st.resync_prefabs(true);
            st.history.absorb(&st.scene);
        });
    }

    /// After opening a scene: copies take any change made to their prefabs since it was saved.
    pub fn sync_prefabs_on_open(&mut self) {
        self.prefabs.loaded.clear();
        self.prefabs.stamp = self.prefab_stamp();
        if !prefab::instance_roots(&self.scene.entities).is_empty() {
            self.resync_prefabs(false);
        }
    }

    /// "Apply to prefab": the copy's changes go into the prefab file, and every other copy
    /// (and every prefab that nests or varies it) follows.
    pub fn apply_prefab(&mut self, id: u64) {
        let Some(root) = prefab::root_of(&self.scene.entities, id) else { return };
        self.leave_preview();
        self.note_changes();
        self.refresh_prefab_overrides();
        match prefab::apply_json(&self.project_dir, &self.scene.entities, root) {
            Ok((file, json)) => {
                if let Err(e) = crate::project::write_atomic(&self.project_dir.join(&file), json) {
                    self.error(format!("{file}: {e}"));
                    return;
                }
                // this copy now matches the prefab
                for i in prefab::group(&self.scene.entities, root) {
                    if let Some(l) = self.scene.entities[i].prefab.as_mut() {
                        l.overrides.clear();
                        l.removed.clear();
                    }
                }
                self.resync_prefabs(true);
                self.history.absorb(&self.scene);
                self.prefabs.stamp = self.prefab_stamp();
                self.info(crate::tr!("Applied to {file}: every copy was updated.", "Aplicado em {file}: todas as cópias foram atualizadas."));
            }
            Err(e) => self.error(e),
        }
    }

    /// Puts back the prefab's values: one field of one entity, or (`field` = None) the whole
    /// copy, including parts deleted from it.
    pub fn revert_prefab(&mut self, id: u64, field: Option<&str>) {
        let Some(root) = prefab::root_of(&self.scene.entities, id) else { return };
        self.leave_preview();
        self.refresh_prefab_overrides();
        match field {
            Some(f) => {
                if let Some(l) = self.scene.get_mut(id).and_then(|e| e.prefab.as_mut()) {
                    l.overrides.retain(|o| o != f);
                }
            }
            None => {
                for i in prefab::group(&self.scene.entities, root) {
                    if let Some(l) = self.scene.entities[i].prefab.as_mut() {
                        l.overrides.clear();
                        l.removed.clear();
                    }
                }
            }
        }
        self.resync_prefabs(false);
    }

    /// Cuts the link: the copy becomes plain entities.
    pub fn unpack_prefab(&mut self, id: u64) {
        let Some(root) = prefab::root_of(&self.scene.entities, id) else { return };
        for i in prefab::group(&self.scene.entities, root) {
            self.scene.entities[i].prefab = None;
        }
    }

    /// The bar on top of the Inspector for an entity linked to a prefab.
    pub fn prefab_bar(&mut self, ui: &mut egui::Ui, id: u64) {
        let Some(link) = self.scene.get(id).and_then(|e| e.prefab.clone()) else { return };
        let Some(root) = prefab::root_of(&self.scene.entities, id) else { return };
        let source = self.prefab_source(&link.file);
        let overrides = match &source {
            Ok(src) => {
                let top = src.first().map(|e| e.id);
                src.iter()
                    .find(|s| s.id == link.key)
                    .map(|s| prefab::diff(self.scene.get(id).unwrap(), s, link.root && Some(link.key) == top))
                    .unwrap_or_default()
            }
            Err(_) => vec![],
        };
        let removed = self.scene.get(root).and_then(|e| e.prefab.as_ref()).map(|l| l.removed.len()).unwrap_or(0);
        let mut act: Option<&str> = None;
        let mut revert_one: Option<String> = None;
        egui::Frame::group(ui.style()).stroke(egui::Stroke::new(1.0, PREFAB_BLUE.gamma_multiply(0.6))).show(ui, |ui| {
            ui.horizontal_wrapped(|ui| {
                ui.label(RichText::new("🔗").color(PREFAB_BLUE).strong());
                let kind = if link.root { crate::tr!("Prefab", "Prefab") } else { crate::tr!("Part of prefab", "Parte do prefab") };
                ui.label(RichText::new(format!("{kind}: {}", link.file)).color(PREFAB_BLUE));
                if !link.root && ui.small_button(crate::tr!("Select top", "Selecionar topo")).clicked() {
                    act = Some("top");
                }
            });
            if let Err(e) = &source {
                ui.colored_label(Color32::from_rgb(240, 120, 100), e);
            }
            if overrides.is_empty() {
                ui.label(RichText::new(crate::tr!("Same as the prefab", "Igual ao prefab")).weak());
            } else {
                ui.label(RichText::new(crate::tr!("Changed on this copy (kept when the prefab changes):", "Mudado nesta cópia (mantido quando o prefab muda):")).small());
                for o in &overrides {
                    ui.horizontal(|ui| {
                        let label = match o.split_once('.') {
                            Some((k, sub)) => format!("{} › {}", prefab::field_label(k), sub.replace('_', " ")),
                            None => prefab::field_label(o),
                        };
                        ui.label(RichText::new(format!("• {label}")).strong());
                        if ui.small_button("↺").on_hover_text(crate::tr!("Back to the prefab's value", "Voltar ao valor do prefab")).clicked() {
                            revert_one = Some(o.clone());
                        }
                    });
                }
            }
            if removed > 0 {
                ui.label(RichText::new(crate::tr!("{removed} part(s) of the prefab deleted from this copy", "{removed} parte(s) do prefab excluída(s) desta cópia")).small().weak());
            }
            ui.horizontal_wrapped(|ui| {
                if ui.button(crate::tr!("Edit prefab", "Editar prefab")).on_hover_text(crate::tr!("Open the prefab by itself", "Abrir o prefab sozinho")).clicked() {
                    act = Some("edit");
                }
                if ui.button(crate::tr!("Apply to prefab", "Aplicar no prefab")).on_hover_text(crate::tr!("Save this copy's changes into the prefab: every copy changes", "Salvar as mudanças desta cópia no prefab: todas as cópias mudam")).clicked() {
                    act = Some("apply");
                }
                if ui.button(crate::tr!("Revert all", "Reverter tudo")).on_hover_text(crate::tr!("Make this copy the same as the prefab", "Deixar esta cópia igual ao prefab")).clicked() {
                    act = Some("revert");
                }
                if link.root && ui.button(crate::tr!("Create variant", "Criar variante")).on_hover_text(crate::tr!("A new prefab based on this one, with this copy's changes", "Um novo prefab baseado neste, com as mudanças desta cópia")).clicked() {
                    act = Some("variant");
                }
                if ui.button(crate::tr!("Unpack", "Desvincular")).on_hover_text(crate::tr!("Plain entities, no longer linked", "Entidades comuns, sem vínculo")).clicked() {
                    act = Some("unpack");
                }
            });
        });
        ui.add_space(4.0);
        if let Some(f) = revert_one {
            self.revert_prefab(id, Some(&f));
        }
        match act {
            Some("top") => self.selected = Some(root),
            Some("edit") => self.open_prefab(&link.file),
            Some("apply") => self.apply_prefab(id),
            Some("revert") => self.revert_prefab(id, None),
            Some("variant") => {
                self.selected = Some(root);
                self.save_prefab();
            }
            Some("unpack") => self.unpack_prefab(id),
            _ => {}
        }
    }

    /// Writes a block-compressed `.dds` next to a picture (smaller files that load faster; the
    /// engine also compresses plain pictures by itself when drawing them).
    pub fn compress_texture_file(&mut self, rel: &str, kind: crate::texcomp::Kind) {
        let src = self.project_dir.join(rel);
        let result = image::open(&src).map_err(|e| e.to_string()).and_then(|img| {
            let mut rgba = img.to_rgba8();
            let (w, h) = rgba.dimensions();
            let kind = kind.of(&rgba);
            if kind == crate::texcomp::Kind::Normal && crate::assets::of_old_examples(&src) {
                // the new file is not known like the old one
                rgba.pixels_mut().for_each(|p| p[1] = 255 - p[1]);
            }
            let t = crate::texcomp::compress(&rgba, w, h, kind, crate::texcomp::format_for(&rgba, kind));
            let bytes = crate::texcomp::write_dds(&t)?;
            let out = src.with_extension("dds");
            std::fs::write(&out, &bytes).map_err(|e| e.to_string())?;
            Ok((t.format.name(), bytes.len(), rgba.len()))
        });
        match result {
            Ok((fmt, size, plain)) => {
                let out = std::path::Path::new(rel).with_extension("dds").to_string_lossy().replace('\\', "/");
                self.assets.invalidate(&out);
                self.info(crate::tr!(
                    "Compressed: {out} ({fmt}, {} KB instead of {} KB on the graphics card).",
                    "Comprimido: {out} ({fmt}, {} KB em vez de {} KB na placa de vídeo).",
                    size / 1024,
                    plain * 4 / 3 / 1024
                ));
            }
            Err(e) => self.error(format!("{rel}: {e}")),
        }
    }
}
