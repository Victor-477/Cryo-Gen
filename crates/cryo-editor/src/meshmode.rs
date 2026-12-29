//! Edit Mesh mode: the editor side of in-engine modelling (selection, gizmo, tools, saving).

use crate::app::State;
use crate::assets;
use crate::mesh_edit::EditMesh;
use crate::project;
use crate::render::RenderFrame;
use crate::viewport::Tool;
use eframe::egui::{self, Color32, Pos2, Rect, RichText, Stroke};
use glam::{Mat4, Quat, Vec3};
use std::collections::BTreeSet;
use std::sync::Arc;

#[derive(Clone, Copy, PartialEq)]
pub enum SelectMode {
    Vertex,
    Edge,
    Face,
}

/// One editing session on one entity's model.
pub struct MeshSession {
    pub entity: u64,
    /// Model file being edited, relative to the project.
    pub path: String,
    pub mesh: EditMesh,
    original: EditMesh,
    pub mode: SelectMode,
    /// Vertex, edge (index in `mesh.edges()`) or face indices, by mode.
    pub selection: BTreeSet<usize>,
    pub undo: Vec<(EditMesh, BTreeSet<usize>, SelectMode)>,
    /// Grows with every change that shows.
    pub revision: u64,
    /// A material is being changed (a colour or a slider dragged, a name typed): one step to undo.
    painting: bool,
    /// Tool settings: loop cut count, bevel width, metres per texture repeat, the material
    /// faces get, the object a boolean uses.
    pub cuts: usize,
    pub bevel: f32,
    pub uv_scale: f32,
    pub material: u32,
    pub other: Option<u64>,
}

impl MeshSession {
    /// Vertices affected by the gizmo: the selection itself, or the corners of the selected faces.
    fn active_vertices(&self) -> BTreeSet<usize> {
        match self.mode {
            SelectMode::Vertex => self.selection.iter().copied().filter(|v| *v < self.mesh.positions.len()).collect(),
            SelectMode::Face => self.mesh.face_vertices(&self.selection),
            SelectMode::Edge => {
                let edges = self.mesh.edges();
                self.selection.iter().filter_map(|e| edges.get(*e)).flat_map(|(a, b)| [*a as usize, *b as usize]).collect()
            }
        }
    }

    /// The selected edges as vertex pairs.
    fn selected_edges(&self) -> BTreeSet<(u32, u32)> {
        let edges = self.mesh.edges();
        self.selection.iter().filter_map(|e| edges.get(*e).copied()).collect()
    }

    /// Selects edges given as vertex pairs (in Edge mode).
    fn select_edges(&mut self, pairs: &[(u32, u32)]) {
        let edges = self.mesh.edges();
        let want: BTreeSet<(u32, u32)> = pairs.iter().map(|(a, b)| ((*a).min(*b), (*a).max(*b))).collect();
        self.selection = edges.iter().enumerate().filter(|(_, e)| want.contains(e)).map(|(i, _)| i).collect();
        self.mode = SelectMode::Edge;
    }

    fn centroid(&self) -> Option<Vec3> {
        let verts = self.active_vertices();
        if verts.is_empty() {
            return None;
        }
        Some(verts.iter().map(|v| self.mesh.positions[*v]).sum::<Vec3>() / verts.len() as f32)
    }

    pub fn checkpoint(&mut self) {
        self.undo.push((self.mesh.clone(), self.selection.clone(), self.mode));
        if self.undo.len() > 60 {
            self.undo.remove(0);
        }
    }
}

impl State {
    /// Starts editing the selected entity's mesh. A primitive is first turned into a model file.
    pub fn start_mesh_edit(&mut self, entity: u64) {
        if self.playing() {
            self.info(tr!("Stop the game before editing a mesh.", "Pare o jogo antes de editar uma malha."));
            return;
        }
        self.leave_modes();
        let Some(e) = self.scene.get(entity) else { return };
        let Some(m) = e.mesh.clone() else { return };
        let (path, mesh) = match &m.model {
            Some(path) => {
                if assets::ext_of(path) != "obj" {
                    self.error(tr!(
                        "Only .obj models can be edited in the engine ({} is not).",
                        "Só modelos .obj podem ser editados na engine ({} não é).",
                        path
                    ));
                    return;
                }
                match EditMesh::load(&self.project_dir.join(path)) {
                    Ok(mesh) => (path.clone(), mesh),
                    Err(err) => {
                        self.error(format!("{path}: {err}"));
                        return;
                    }
                }
            }
            None => {
                // primitive: write it out as an editable model named after the entity
                let mesh = EditMesh::from_shape(m.shape);
                let base = project::script_ident(&e.name);
                let mut name = base.clone();
                let mut i = 2;
                while self.project_dir.join(format!("models/{name}.obj")).exists() {
                    name = format!("{base}{i}");
                    i += 1;
                }
                let path = format!("models/{name}.obj");
                if let Err(err) = mesh.save(&self.project_dir.join(&path)) {
                    self.error(err);
                    return;
                }
                if let Some(mr) = self.scene.get_mut(entity).and_then(|e| e.mesh.as_mut()) {
                    mr.model = Some(path.clone());
                    mr.model_bounds = None;
                }
                (path, mesh)
            }
        };
        self.selected = Some(entity);
        self.uv.begin();
        self.mesh_edit = Some(MeshSession {
            entity,
            path,
            original: mesh.clone(),
            mesh,
            mode: SelectMode::Face,
            selection: BTreeSet::new(),
            undo: vec![],
            revision: 0,
            painting: false,
            cuts: 1,
            bevel: 0.08,
            uv_scale: 1.0,
            material: 0,
            other: None,
        });
        self.refresh_mesh_preview();
        self.focus_tab = Some(crate::app::Tab::Scene);
    }

    /// Shows the mesh as it is being edited (without touching the file on disk).
    pub fn refresh_mesh_preview(&mut self) {
        if let Some(s) = &mut self.mesh_edit {
            s.revision += 1;
            let mesh = s.mesh.clone();
            let path = s.path.clone();
            let model = self.mesh_preview(&mesh);
            self.assets.overrides.insert(path, Arc::new(model));
        }
    }

    /// Leaves Edit Mesh mode, saving the model (`save`) or going back to how it was.
    pub fn finish_mesh_edit(&mut self, save: bool) {
        let Some(s) = self.mesh_edit.take() else { return };
        self.assets.overrides.remove(&s.path);
        // cancelling leaves the file alone: nothing was written to it while editing, and writing
        // the mesh back would lose what this editor does not keep (an imported model's normals)
        if save && s.mesh != s.original {
            if s.mesh.faces.is_empty() {
                self.error(tr!("The mesh has no faces, so it was not saved.", "A malha não tem faces, então não foi salva."));
            } else {
                match s.mesh.save(&self.project_dir.join(&s.path)) {
                    Ok(()) => self.info(tr!("Model saved: {}", "Modelo salvo: {}", s.path)),
                    Err(e) => self.error(e),
                }
            }
        }
        self.assets.invalidate(&s.path);
        self.drag = None;
    }

    /// The mesh being edited and the entity it is on, when it is not as in its file.
    pub fn mesh_changes(&self) -> Option<(u64, &EditMesh)> {
        self.mesh_edit.as_ref().filter(|s| s.mesh != s.original).map(|s| (s.entity, &s.mesh))
    }

    /// Goes back to editing a mesh that was not saved.
    pub fn resume_mesh_edit(&mut self, entity: u64, mesh: EditMesh) {
        self.start_mesh_edit(entity);
        if let Some(s) = self.mesh_edit.as_mut().filter(|s| s.entity == entity) {
            s.checkpoint();
            s.mesh = mesh;
            s.mesh.sync();
        }
        self.refresh_mesh_preview();
    }

    pub fn mesh_undo(&mut self) {
        if let Some(s) = &mut self.mesh_edit {
            if let Some((mesh, selection, mode)) = s.undo.pop() {
                s.mesh = mesh;
                s.selection = selection;
                s.mode = mode;
                s.material = s.material.min((s.mesh.materials.len() as u32).saturating_sub(1));
            }
        }
        self.refresh_mesh_preview();
    }

    /// Runs one modelling tool on the current selection.
    pub fn mesh_op(&mut self, op: &str) {
        let Some(s) = &mut self.mesh_edit else { return };
        let needs_faces = matches!(op, "extrude" | "inset" | "subdivide" | "flip" | "material" | "uv_planar" | "uv_cylinder" | "uv_sphere" | "uv_face" | "uv_auto" | "uv_left" | "uv_up" | "uv_bigger" | "uv_smaller" | "uv_turn");
        if matches!(op, "loopcut" | "bevel" | "loop" | "ring" | "seam") && (s.mode != SelectMode::Edge || s.selection.is_empty()) {
            self.info(tr!("Switch to Edges and select an edge first.", "Mude para Arestas e selecione uma aresta primeiro."));
            return;
        }
        if needs_faces && (s.mode != SelectMode::Face || s.selection.is_empty()) {
            self.info(tr!("Select one or more faces first.", "Selecione uma ou mais faces primeiro."));
            return;
        }
        if matches!(op, "fill" | "merge") && s.mode != SelectMode::Vertex {
            self.info(tr!("Switch to Vertices and select the vertices first.", "Mude para Vértices e selecione os vértices primeiro."));
            return;
        }
        s.checkpoint();
        let sel = s.selection.clone();
        match op {
            "extrude" => s.selection = s.mesh.extrude(&sel, 0.3),
            "inset" => s.selection = s.mesh.inset(&sel, 0.25),
            "subdivide" => s.selection = s.mesh.subdivide(&sel),
            "flip" => s.mesh.flip(&sel),
            "delete" => {
                match s.mode {
                    SelectMode::Face => s.mesh.delete_faces(&sel),
                    SelectMode::Vertex => s.mesh.delete_vertices(&sel),
                    SelectMode::Edge => {
                        // removing an edge removes the faces on both sides
                        let edges = s.selected_edges();
                        s.mesh.retain_faces(|_, f| !(0..f.len()).any(|i| {
                            let (a, b) = (f[i], f[(i + 1) % f.len()]);
                            edges.contains(&(a.min(b), a.max(b)))
                        }));
                        s.mesh.remove_unused();
                    }
                }
                s.selection.clear();
            }
            "loopcut" => {
                let first = s.selected_edges().into_iter().next().unwrap();
                let made = s.mesh.loop_cut(first, s.cuts, 0.5);
                if made.is_empty() {
                    s.undo.pop();
                    self.info(tr!("A loop cut needs an edge between four-sided faces.", "O corte em anel precisa de uma aresta entre faces de quatro lados."));
                    return;
                }
                s.select_edges(&made);
            }
            "bevel" => {
                let edges = s.selected_edges();
                let made = s.mesh.bevel(&edges, s.bevel);
                if made.is_empty() {
                    s.undo.pop();
                    self.info(tr!("Bevel needs edges between two faces.", "O chanfro precisa de arestas entre duas faces."));
                    return;
                }
                s.mode = SelectMode::Face;
                s.selection = made;
            }
            "seam" => {
                let edges = s.selected_edges();
                let on = !edges.iter().all(|e| s.mesh.seams.contains(e));
                s.mesh.set_seams(edges, on);
            }
            "loop" | "ring" => {
                s.undo.pop();
                let mut all = vec![];
                for e in s.selected_edges() {
                    all.extend(if op == "loop" { s.mesh.edge_loop(e) } else { s.mesh.edge_ring(e) });
                }
                s.select_edges(&all);
            }
            "material" => {
                let m = s.material;
                s.mesh.set_material(&sel, m);
            }
            "uv_auto" | "uv_planar" | "uv_cylinder" | "uv_sphere" | "uv_face" => {
                use crate::mesh_ops::Projection;
                let how = match op {
                    "uv_planar" => Projection::Planar,
                    "uv_cylinder" => Projection::Cylinder,
                    "uv_sphere" => Projection::Sphere,
                    "uv_face" => Projection::PerFace,
                    _ => Projection::Auto,
                };
                let scale = s.uv_scale;
                s.mesh.project_uv(&sel, how, scale);
            }
            "uv_left" => s.mesh.transform_uv(&sel, glam::Vec2::new(0.1, 0.0), glam::Vec2::ONE, 0.0),
            "uv_up" => s.mesh.transform_uv(&sel, glam::Vec2::new(0.0, 0.1), glam::Vec2::ONE, 0.0),
            "uv_bigger" => s.mesh.transform_uv(&sel, glam::Vec2::ZERO, glam::Vec2::splat(0.8), 0.0),
            "uv_smaller" => s.mesh.transform_uv(&sel, glam::Vec2::ZERO, glam::Vec2::splat(1.25), 0.0),
            "uv_turn" => s.mesh.transform_uv(&sel, glam::Vec2::ZERO, glam::Vec2::ONE, 90.0),
            "mirror_x" | "mirror_y" | "mirror_z" => {
                let axis = match op {
                    "mirror_x" => 0,
                    "mirror_y" => 1,
                    _ => 2,
                };
                s.mesh.mirror[axis] = !s.mesh.mirror[axis];
                if s.mesh.mirror[axis] {
                    // model one half: the far half is cut away and built by the mirror
                    s.mesh.keep_half(axis);
                    s.selection.clear();
                }
            }
            "mirror_apply" => {
                s.mesh.apply_mirror();
                s.selection.clear();
            }
            "fill" => {
                if s.mesh.fill(&sel).is_none() {
                    s.undo.pop();
                    self.info(tr!("Select at least three vertices to fill.", "Selecione pelo menos três vértices para preencher."));
                    return;
                }
            }
            "merge" => match s.mesh.merge(&sel) {
                Some(v) => s.selection = [v].into_iter().collect(),
                None => {
                    s.undo.pop();
                    self.info(tr!("Select at least two vertices to merge.", "Selecione pelo menos dois vértices para unir."));
                    return;
                }
            },
            "all" => {
                s.undo.pop();
                let n = match s.mode {
                    SelectMode::Face => s.mesh.faces.len(),
                    SelectMode::Edge => s.mesh.edges().len(),
                    SelectMode::Vertex => s.mesh.positions.len(),
                };
                s.selection = if s.selection.len() == n { BTreeSet::new() } else { (0..n).collect() };
            }
            "smooth" => s.mesh.smooth = !s.mesh.smooth,
            _ => {
                s.undo.pop();
            }
        }
        self.refresh_mesh_preview();
    }

    /// Union, subtraction or intersection with another object of the scene (which is then
    /// hidden).
    pub fn mesh_boolean(&mut self, op: crate::mesh_ops::BoolOp) {
        let Some(s) = &self.mesh_edit else { return };
        let Some(other) = s.other else {
            self.info(tr!("Choose the other object first.", "Escolha o outro objeto primeiro."));
            return;
        };
        let me = s.entity;
        let Some(o) = self.scene.get(other).cloned() else { return };
        let Some(om) = o.mesh.clone() else { return };
        let other_mesh = match &om.model {
            None => EditMesh::from_shape(om.shape),
            Some(path) if assets::ext_of(path) == "obj" => match EditMesh::load(&self.project_dir.join(path)) {
                Ok(m) => m,
                Err(e) => {
                    self.error(e);
                    return;
                }
            },
            Some(path) => match self.assets.model(path) {
                Some(model) => {
                    let mut pts = vec![];
                    let mut uvs = vec![];
                    let mut tris = vec![];
                    for sub in &model.subs {
                        let base = pts.len() as u32;
                        for v in sub.vertices.chunks(8) {
                            pts.push(Vec3::new(v[0], v[1], v[2]));
                            uvs.push([v[6], v[7]]);
                        }
                        for t in sub.indices.chunks(3) {
                            tris.push([base + t[0], base + t[1], base + t[2]]);
                        }
                    }
                    EditMesh::from_triangles(&pts, &uvs, &tris)
                }
                None => return,
            },
        };
        let w_me = self.scene.world_matrix(me);
        let Some(inv) = crate::scene::inverse_of(w_me) else { return };
        let xf = inv * self.scene.world_matrix(other);
        let Some(s) = &mut self.mesh_edit else { return };
        s.checkpoint();
        let mat = if s.mesh.materials.is_empty() { 0 } else { s.material };
        let new = s.mesh.boolean(&other_mesh, xf, op, mat);
        // (the new faces are chosen, to be given a material or unfolded)
        s.selection = if s.mode == SelectMode::Face { new } else { BTreeSet::new() };
        if s.mesh.faces.is_empty() {
            self.info(tr!("Nothing is left: the objects do not overlap that way.", "Não sobrou nada: os objetos não se sobrepõem desse jeito."));
        }
        if let Some(e) = self.scene.get_mut(other) {
            e.visible = false;
        }
        self.info(tr!("Boolean done; {} was hidden.", "Booleana feita; {} foi escondido.", o.name));
        self.refresh_mesh_preview();
    }

    /// Small scripted edit used by automated screenshots: extrude and inset the top face.
    pub fn mesh_demo(&mut self) {
        if let Some(s) = &mut self.mesh_edit {
            let top = (0..s.mesh.faces.len()).find(|f| s.mesh.face_normal(*f).y > 0.9);
            s.selection = top.into_iter().collect();
        }
        if std::env::var("CRYO_EDIT_MESH").as_deref() != Ok("2") {
            self.mesh_op("extrude");
            self.mesh_op("inset");
            self.mesh_op("extrude");
            return;
        }
        // CRYO_EDIT_MESH=2: the newer tools, for screenshots — two loop cuts around the sides,
        // the top edges bevelled, a second material on top with a planar texture, a hole
        // carved by a cylinder, and the mirror on X
        let Some(s) = &mut self.mesh_edit else { return };
        let side = s.mesh.edges().into_iter().position(|(a, b)| {
            let (pa, pb) = (s.mesh.positions[a as usize], s.mesh.positions[b as usize]);
            (pa.y - pb.y).abs() > 0.5 && (pa.x - pb.x).abs() < 1e-3 && (pa.z - pb.z).abs() < 1e-3
        });
        s.mode = SelectMode::Edge;
        s.selection = side.into_iter().collect();
        s.cuts = 2;
        self.mesh_op("loopcut");
        let Some(s) = &mut self.mesh_edit else { return };
        let top: Vec<usize> = (0..s.mesh.faces.len()).filter(|f| s.mesh.face_normal(*f).y > 0.9).collect();
        let top_edges: Vec<(u32, u32)> = top.iter().flat_map(|f| {
            let face = &s.mesh.faces[*f];
            (0..face.len()).map(|i| (face[i], face[(i + 1) % face.len()])).collect::<Vec<_>>()
        }).collect();
        s.select_edges(&top_edges);
        s.bevel = 0.1;
        self.mesh_op("bevel");
        let images: Vec<String> = crate::assets::IMAGE_EXTS.iter().flat_map(|x| project::list_files(&self.project_dir, x)).collect();
        let Some(s) = &mut self.mesh_edit else { return };
        s.mesh.set_material(&BTreeSet::new(), 1);
        s.mesh.materials[0].color = [0.75, 0.75, 0.8];
        s.mesh.materials[1].color = [0.9, 0.35, 0.25];
        s.mesh.materials[1].texture = images.first().cloned().unwrap_or_default();
        s.material = 1;
        s.mode = SelectMode::Face;
        s.selection = (0..s.mesh.faces.len()).filter(|f| s.mesh.face_normal(*f).y > 0.5).collect();
        s.uv_scale = 0.5;
        self.mesh_op("material");
        self.mesh_op("uv_planar");
        // a cylinder through the middle, carved out
        let me = self.mesh_edit.as_ref().map(|s| s.entity).unwrap();
        let pos = self.scene.get(me).map(|e| e.position).unwrap_or_default();
        let cyl = self.scene.add_mesh(crate::scene::Shape::Cylinder);
        if let Some(e) = self.scene.get_mut(cyl) {
            e.position = pos;
            e.scale = Vec3::new(0.45, 2.0, 0.45);
            e.rotation = Vec3::new(90.0, 0.0, 0.0);
        }
        if let Some(s) = &mut self.mesh_edit {
            s.other = Some(cyl);
        }
        self.mesh_boolean(crate::mesh_ops::BoolOp::Subtract);
        if let Some(s) = &mut self.mesh_edit {
            s.selection.clear();
        }
        self.refresh_mesh_preview();
    }

    /// World-space position of the gizmo while editing (centre of the selection).
    pub fn mesh_gizmo_origin(&self) -> Option<Vec3> {
        let s = self.mesh_edit.as_ref()?;
        let c = s.centroid()?;
        Some(self.scene.world_matrix(s.entity).transform_point3(c))
    }

    /// The gizmo is about to be dragged: remember the mesh for undo.
    pub fn mesh_drag_start(&mut self) {
        if let Some(s) = &mut self.mesh_edit {
            s.checkpoint();
        }
    }

    /// Applies a gizmo drag to the selected vertices. `amount` is in world units along `axis`.
    pub fn mesh_drag(&mut self, axis: Vec3, amount: f32, size: f32) {
        let tool = self.tool;
        let Some(s) = &mut self.mesh_edit else { return };
        let world = self.scene.world_matrix(s.entity);
        let Some(inv) = crate::scene::inverse_of(world) else { return };
        let verts = s.active_vertices();
        let Some(center) = s.centroid() else { return };
        let local_axis = inv.transform_vector3(axis).normalize_or_zero();
        match tool {
            Tool::Move => {
                let d = inv.transform_vector3(axis * amount);
                for v in verts {
                    s.mesh.positions[v] += d;
                }
            }
            Tool::Scale => {
                let factor = (1.0 + amount / size.max(1e-4)).max(0.05);
                for v in verts {
                    let rel = s.mesh.positions[v] - center;
                    s.mesh.positions[v] += local_axis * rel.dot(local_axis) * (factor - 1.0);
                }
            }
            Tool::Rotate => {
                let q = Quat::from_axis_angle(local_axis, (amount / size.max(1e-4) * 90.0).to_radians());
                for v in verts {
                    s.mesh.positions[v] = center + q * (s.mesh.positions[v] - center);
                }
            }
        }
        self.refresh_mesh_preview();
    }

    /// A click in the Scene while editing: picks a vertex or a face.
    pub fn mesh_click(&mut self, origin: Vec3, dir: Vec3, pointer: Pos2, vp: Mat4, rect: Rect, add: bool) {
        let Some(s) = &mut self.mesh_edit else { return };
        let world = self.scene.world_matrix(s.entity);
        let hit = match s.mode {
            SelectMode::Vertex => {
                let mut best: Option<(f32, usize)> = None;
                for (i, p) in s.mesh.positions.iter().enumerate() {
                    if let Some(sp) = crate::viewport::project(vp, rect, world.transform_point3(*p)) {
                        let d = (sp - pointer).length();
                        if d < 12.0 && best.map(|(bd, _)| d < bd).unwrap_or(true) {
                            best = Some((d, i));
                        }
                    }
                }
                best.map(|(_, i)| i)
            }
            SelectMode::Face => {
                crate::scene::inverse_of(world)
                    .and_then(|inv| s.mesh.pick_face(inv.transform_point3(origin), inv.transform_vector3(dir)))
                    .map(|(f, _)| f)
            }
            SelectMode::Edge => {
                // the edge nearest the pointer on screen
                let mut best: Option<(f32, usize)> = None;
                for (i, (a, b)) in s.mesh.edges().iter().enumerate() {
                    let (Some(pa), Some(pb)) = (
                        crate::viewport::project(vp, rect, world.transform_point3(s.mesh.positions[*a as usize])),
                        crate::viewport::project(vp, rect, world.transform_point3(s.mesh.positions[*b as usize])),
                    ) else {
                        continue;
                    };
                    let ab = pb - pa;
                    let t = ((pointer - pa).dot(ab) / ab.length_sq().max(1e-6)).clamp(0.0, 1.0);
                    let d = (pa + ab * t - pointer).length();
                    if d < 10.0 && best.map(|(bd, _)| d < bd).unwrap_or(true) {
                        best = Some((d, i));
                    }
                }
                best.map(|(_, i)| i)
            }
        };
        match (hit, add) {
            (Some(i), true) => {
                if !s.selection.remove(&i) {
                    s.selection.insert(i);
                }
            }
            (Some(i), false) => s.selection = [i].into_iter().collect(),
            (None, false) => s.selection.clear(),
            (None, true) => {}
        }
    }

    /// Wireframe of the mesh being edited (depth-tested lines).
    pub fn mesh_edit_lines(&self, frame: &mut RenderFrame) {
        let Some(s) = &self.mesh_edit else { return };
        let world = self.scene.world_matrix(s.entity);
        for e in s.mesh.edges() {
            frame.line(
                world.transform_point3(s.mesh.positions[e.0 as usize]),
                world.transform_point3(s.mesh.positions[e.1 as usize]),
                if s.mesh.seams.contains(&e) { [0.95, 0.15, 0.1, 1.0] } else { [0.05, 0.05, 0.08, 0.9] },
            );
        }
    }

    /// The seams on the side of the mesh that is seen, as thick lines.
    fn seam_lines(&self, s: &MeshSession, painter: &egui::Painter, to_screen: &dyn Fn(Vec3) -> Option<Pos2>) {
        if s.mesh.seams.is_empty() {
            return;
        }
        let at = |v: u32| to_screen(s.mesh.positions[v as usize]);
        // on the screen, the corners of a face that is seen from outside go against the clock
        let turned_here = |f: usize| {
            let pts: Option<Vec<Pos2>> = s.mesh.faces[f].iter().map(|v| at(*v)).collect();
            pts.is_some_and(|p| (0..p.len()).map(|i| (p[i], p[(i + 1) % p.len()])).map(|(a, b)| a.x * b.y - a.y * b.x).sum::<f32>() < 0.0)
        };
        let faces = s.mesh.edge_faces();
        for e in &s.mesh.seams {
            if faces.get(e).is_some_and(|f| f.iter().any(|f| turned_here(*f))) {
                if let (Some(a), Some(b)) = (at(e.0), at(e.1)) {
                    painter.line_segment([a, b], Stroke::new(3.0, crate::uv_ui::SEAM));
                }
            }
        }
    }

    /// Selection highlight and vertex dots, drawn over the 3D view.
    pub fn mesh_edit_overlay(&self, painter: &egui::Painter, vp: Mat4, rect: Rect) {
        let Some(s) = &self.mesh_edit else { return };
        let world = self.scene.world_matrix(s.entity);
        let to_screen = |p: Vec3| crate::viewport::project(vp, rect, world.transform_point3(p));
        let orange = Color32::from_rgb(255, 150, 20);
        self.seam_lines(s, painter, &to_screen);
        if s.mode == SelectMode::Face {
            for f in &s.selection {
                let Some(face) = s.mesh.faces.get(*f) else { continue };
                let pts: Vec<Pos2> = face.iter().filter_map(|v| to_screen(s.mesh.positions[*v as usize])).collect();
                if pts.len() == face.len() && pts.len() >= 3 {
                    painter.add(egui::Shape::convex_polygon(
                        pts.clone(),
                        // (light while the texture is being placed, that has to be seen through it)
                        Color32::from_rgba_unmultiplied(255, 150, 20, if self.uv.open { 18 } else { 70 }),
                        Stroke::new(2.0, orange),
                    ));
                }
            }
        }
        if s.mode == SelectMode::Edge {
            for (i, (a, b)) in s.mesh.edges().iter().enumerate() {
                if !s.selection.contains(&i) {
                    continue;
                }
                if let (Some(pa), Some(pb)) = (to_screen(s.mesh.positions[*a as usize]), to_screen(s.mesh.positions[*b as usize])) {
                    painter.line_segment([pa, pb], Stroke::new(3.0, orange));
                }
            }
        }
        // the half the mirror builds, outlined faintly
        if s.mesh.mirror.iter().any(|m| *m) {
            let full = s.mesh.baked();
            for (a, b) in full.edges().iter().skip(0) {
                let (pa, pb) = (full.positions[*a as usize], full.positions[*b as usize]);
                if (0..3).any(|k| s.mesh.mirror[k] && (pa[k] > 1e-4 || pb[k] > 1e-4)) {
                    if let (Some(x), Some(y)) = (to_screen(pa), to_screen(pb)) {
                        painter.line_segment([x, y], Stroke::new(1.0, Color32::from_rgba_unmultiplied(120, 200, 255, 90)));
                    }
                }
            }
        }
        if s.mode == SelectMode::Vertex {
            for (i, p) in s.mesh.positions.iter().enumerate() {
                if let Some(sp) = to_screen(*p) {
                    let sel = s.selection.contains(&i);
                    painter.circle_filled(sp, if sel { 5.0 } else { 3.5 }, if sel { orange } else { Color32::from_gray(20) });
                    painter.circle_stroke(sp, if sel { 5.0 } else { 3.5 }, Stroke::new(1.0, Color32::WHITE));
                }
            }
        }
    }

    /// Floating toolbar of Edit Mesh mode.
    pub fn mesh_edit_toolbar(&mut self, ui: &mut egui::Ui, rect: Rect) {
        let Some(s) = &self.mesh_edit else { return };
        let (mode, smooth, can_undo) = (s.mode, s.mesh.smooth, !s.undo.is_empty());
        let stats = tr!(
            "{} vertices · {} faces · {} selected",
            "{} vértices · {} faces · {} selecionados",
            s.mesh.positions.len(),
            s.mesh.faces.len(),
            s.selection.len()
        );
        let bar = Rect::from_min_size(
            rect.left_top() + egui::vec2(8.0, 40.0),
            egui::vec2((rect.width() - 130.0).max(200.0), 96.0),
        );
        let mut op: Option<&'static str> = None;
        let mut set_mode: Option<SelectMode> = None;
        let mut finish: Option<bool> = None;
        let mut uv = false;
        let mut child = ui.new_child(egui::UiBuilder::new().max_rect(bar).layout(egui::Layout::top_down(egui::Align::Min)));
        egui::Frame::new()
            .fill(Color32::from_rgba_unmultiplied(20, 20, 24, 225))
            .corner_radius(6.0)
            .inner_margin(egui::Margin::same(6))
            .show(&mut child, |ui| {
                ui.horizontal_wrapped(|ui| {
                    ui.label(RichText::new(tr!("EDIT MESH", "EDITAR MALHA")).strong().color(Color32::from_rgb(255, 170, 60)));
                    if ui.selectable_label(mode == SelectMode::Face, tr!("Faces", "Faces")).clicked() {
                        set_mode = Some(SelectMode::Face);
                    }
                    if ui.selectable_label(mode == SelectMode::Edge, tr!("Edges", "Arestas")).on_hover_text(tr!("Pick edges: loop cut, bevel, loops (2)", "Escolha arestas: corte em anel, chanfro, anéis (2)")).clicked() {
                        set_mode = Some(SelectMode::Edge);
                    }
                    if ui.selectable_label(mode == SelectMode::Vertex, tr!("Vertices", "Vértices")).clicked() {
                        set_mode = Some(SelectMode::Vertex);
                    }
                    ui.separator();
                    for (id, label, tip) in [
                        ("extrude", tr!("Extrude", "Extrudar"), tr!("Pull the selected faces outwards (X)", "Puxa as faces selecionadas para fora (X)")),
                        ("inset", tr!("Inset", "Inserir"), tr!("A smaller face inside each selected face (I)", "Uma face menor dentro de cada face selecionada (I)")),
                        ("subdivide", tr!("Subdivide", "Subdividir"), tr!("Split the selected faces into quads (U)", "Divide as faces selecionadas em quadriláteros (U)")),
                        ("flip", tr!("Flip", "Inverter"), tr!("Turn the selected faces inside out (N)", "Vira as faces selecionadas do avesso (N)")),
                        ("fill", tr!("Fill", "Preencher"), tr!("New face from the selected vertices", "Nova face a partir dos vértices selecionados")),
                        ("merge", tr!("Merge", "Unir"), tr!("Join the selected vertices at their centre (M)", "Une os vértices selecionados no centro (M)")),
                        ("delete", tr!("Delete", "Excluir"), tr!("Remove the selection (Del)", "Remove a seleção (Del)")),
                        ("all", tr!("All", "Tudo"), tr!("Select everything, or nothing (A)", "Seleciona tudo, ou nada (A)")),
                    ] {
                        if ui.button(label).on_hover_text(tip).clicked() {
                            op = Some(id);
                        }
                    }
                    let mut sm = smooth;
                    if ui.checkbox(&mut sm, tr!("Smooth", "Suave")).on_hover_text(tr!("Smooth shading instead of flat faces", "Sombreamento suave em vez de faces planas")).changed() {
                        op = Some("smooth");
                    }
                    ui.separator();
                    if ui.add_enabled(can_undo, egui::Button::new(tr!("Undo", "Desfazer"))).on_hover_text("Ctrl+Z").clicked() {
                        op = Some("undo");
                    }
                    if ui.button(RichText::new(tr!("✔ Done", "✔ Concluir")).color(Color32::from_rgb(110, 210, 130))).clicked() {
                        finish = Some(true);
                    }
                    if ui.button(tr!("✖ Cancel", "✖ Cancelar")).clicked() {
                        finish = Some(false);
                    }
                });
                // the second row: edge tools, mirror, and the panel for materials, UVs and booleans
                ui.horizontal_wrapped(|ui| {
                    if let Some(s) = &mut self.mesh_edit {
                        ui.label(RichText::new(tr!("Edges:", "Arestas:")).small());
                        if ui.button(tr!("Loop cut", "Corte em anel")).on_hover_text(tr!("New edge loops across the ring of four-sided faces of the selected edge (L)", "Novos anéis de arestas atravessando as faces de quatro lados da aresta selecionada (L)")).clicked() {
                            op = Some("loopcut");
                        }
                        ui.add(crate::panels::num(&mut s.cuts).range(1..=16).prefix("×")).on_hover_text(tr!("How many cuts", "Quantos cortes"));
                        if ui.button(tr!("Bevel", "Chanfro")).on_hover_text(tr!("Cut the selected edges into a slanted strip (B)", "Corta as arestas selecionadas numa faixa inclinada (B)")).clicked() {
                            op = Some("bevel");
                        }
                        ui.add(crate::panels::num(&mut s.bevel).range(0.005..=2.0).speed(0.005).suffix(" m")).on_hover_text(tr!("Bevel width", "Largura do chanfro"));
                        if ui.button(tr!("Loop", "Laço")).on_hover_text(tr!("Select the edge loop through the selected edge", "Seleciona o laço de arestas que passa pela aresta")).clicked() {
                            op = Some("loop");
                        }
                        if ui.button(tr!("Ring", "Anel")).on_hover_text(tr!("Select the parallel edges across the quads", "Seleciona as arestas paralelas através dos quadriláteros")).clicked() {
                            op = Some("ring");
                        }
                        if ui.button(tr!("Seam", "Costura")).on_hover_text(tr!("Where the surface is cut when its texture is unfolded: marks the selected edges, or takes the mark off (K)", "Onde a superfície é cortada ao desdobrar a textura: marca as arestas selecionadas, ou tira a marca (K)")).clicked() {
                            op = Some("seam");
                        }
                        ui.separator();
                        ui.label(RichText::new(tr!("Mirror:", "Espelho:")).small());
                        for (i, (name, code)) in [("X", "mirror_x"), ("Y", "mirror_y"), ("Z", "mirror_z")].into_iter().enumerate() {
                            if ui.selectable_label(s.mesh.mirror[i], name).on_hover_text(tr!("Model one half; the other is built mirrored (the far half is removed)", "Modele uma metade; a outra é construída espelhada (a metade de lá é removida)")).clicked() {
                                op = Some(code);
                            }
                        }
                        if s.mesh.mirror.iter().any(|m| *m) && ui.small_button(tr!("Apply", "Aplicar")).on_hover_text(tr!("Make the mirrored half real geometry", "Transforma a metade espelhada em geometria de verdade")).clicked() {
                            op = Some("mirror_apply");
                        }
                        ui.separator();
                        let label = if self.show_mesh_panel { tr!("Materials, UV, booleans ▾", "Materiais, UV, booleanas ▾") } else { tr!("Materials, UV, booleans ▸", "Materiais, UV, booleanas ▸") };
                        if ui.button(label).clicked() {
                            self.show_mesh_panel = !self.show_mesh_panel;
                        }
                        if ui.selectable_label(self.uv.open, tr!("UV window", "Janela de UV")).on_hover_text(tr!("Unfold the faces and place them on the picture", "Desdobrar as faces e colocá-las sobre a imagem")).clicked() {
                            uv = true;
                        }
                    }
                });
                ui.label(RichText::new(stats).small().weak());
            });
        if let Some(m) = set_mode {
            self.mesh_set_mode(m);
        }
        self.mesh_panel(ui.ctx(), rect);
        if uv {
            self.uv.open = !self.uv.open;
            self.refresh_mesh_preview();
        }
        self.uv_window(ui.ctx(), rect);
        match op {
            Some("undo") => self.mesh_undo(),
            Some(o) => self.mesh_op(o),
            None => {}
        }
        if let Some(save) = finish {
            self.finish_mesh_edit(save);
        }
    }

    /// Changes what clicks select, carrying the selection over.
    pub fn mesh_set_mode(&mut self, m: SelectMode) {
        let Some(s) = &mut self.mesh_edit else { return };
        if s.mode == m {
            return;
        }
        let verts = s.active_vertices();
        let edges = s.mesh.edges();
        s.selection = match m {
            SelectMode::Vertex => verts,
            SelectMode::Edge => edges.iter().enumerate().filter(|(_, (a, b))| verts.contains(&(*a as usize)) && verts.contains(&(*b as usize))).map(|(i, _)| i).collect(),
            SelectMode::Face => (0..s.mesh.faces.len()).filter(|f| !verts.is_empty() && s.mesh.faces[*f].iter().all(|v| verts.contains(&(*v as usize)))).collect(),
        };
        s.mode = m;
    }

    /// The side panel of Edit Mesh mode: materials per face, texture projection, booleans.
    fn mesh_panel(&mut self, ctx: &egui::Context, rect: Rect) {
        if !self.show_mesh_panel || self.mesh_edit.is_none() {
            return;
        }
        let images = {
            let mut v: Vec<String> = crate::assets::IMAGE_EXTS.iter().flat_map(|x| project::list_files(&self.project_dir, x)).collect();
            v.sort();
            v
        };
        let others: Vec<(u64, String)> = {
            let me = self.mesh_edit.as_ref().map(|s| s.entity);
            self.scene.entities.iter().filter(|e| e.mesh.is_some() && Some(e.id) != me && e.visible).map(|e| (e.id, e.name.clone())).collect()
        };
        let mut op: Option<&'static str> = None;
        let mut boolean: Option<crate::mesh_ops::BoolOp> = None;
        let mut changed = false;
        let pos = rect.right_top() + egui::vec2(-300.0, 140.0);
        egui::Window::new(tr!("Mesh: materials, UV, booleans", "Malha: materiais, UV, booleanas"))
            .default_pos(pos)
            .default_width(280.0)
            .resizable(false)
            .collapsible(true)
            .show(ctx, |ui| {
                let Some(s) = &mut self.mesh_edit else { return };
                let before = (s.mesh.materials.clone(), s.mesh.face_mat.clone());
                ui.label(RichText::new(tr!("Materials", "Materiais")).strong());
                if s.mesh.materials.is_empty() {
                    ui.label(RichText::new(tr!("The whole mesh uses the object's colour and texture. Add materials to give faces different looks.", "A malha toda usa a cor e a textura do objeto. Adicione materiais para faces com aparências diferentes.")).small().weak());
                }
                let mut remove = None;
                for (i, m) in s.mesh.materials.iter_mut().enumerate() {
                    ui.horizontal(|ui| {
                        if ui.radio(s.material == i as u32, "").clicked() {
                            s.material = i as u32;
                        }
                        changed |= ui.add(egui::TextEdit::singleline(&mut m.name).desired_width(80.0)).changed();
                        let mut c = Color32::from_rgb((m.color[0] * 255.0) as u8, (m.color[1] * 255.0) as u8, (m.color[2] * 255.0) as u8);
                        if ui.color_edit_button_srgba(&mut c).changed() {
                            m.color = [c.r() as f32 / 255.0, c.g() as f32 / 255.0, c.b() as f32 / 255.0];
                            changed = true;
                        }
                        egui::ComboBox::from_id_salt(("mat_tex", i)).width(80.0).selected_text(if m.texture.is_empty() { tr!("no texture", "sem textura") } else { m.texture.rsplit('/').next().unwrap_or("").to_string() }).show_ui(ui, |ui| {
                            if ui.selectable_label(m.texture.is_empty(), tr!("no texture", "sem textura")).clicked() {
                                m.texture.clear();
                                changed = true;
                            }
                            for f in &images {
                                if ui.selectable_label(m.texture == *f, f).clicked() {
                                    m.texture = f.clone();
                                    changed = true;
                                }
                            }
                        });
                        if ui.small_button("🗑").clicked() {
                            remove = Some(i);
                        }
                    });
                    ui.horizontal(|ui| {
                        ui.add_space(24.0);
                        let mut rough = m.rough.max(0.0);
                        if ui.add(egui::Slider::new(&mut rough, 0.0..=1.0).text(tr!("rough", "aspereza"))).changed() {
                            m.rough = rough;
                            changed = true;
                        }
                        changed |= ui.add(egui::Slider::new(&mut m.metal, 0.0..=1.0).text(tr!("metal", "metal"))).changed();
                    });
                }
                if let Some(i) = remove {
                    let i = i as u32;
                    s.mesh.materials.remove(i as usize);
                    for fm in s.mesh.face_mat.iter_mut() {
                        if *fm == i {
                            *fm = 0;
                        } else if *fm > i {
                            *fm -= 1;
                        }
                    }
                    s.material = 0;
                    changed = true;
                }
                ui.horizontal(|ui| {
                    if ui.button(tr!("+ Material", "+ Material")).clicked() {
                        let n = s.mesh.materials.len() as u32;
                        if n == 0 {
                            // the first two: what the mesh was, and a new one
                            s.mesh.set_material(&BTreeSet::new(), 1);
                            s.material = 1;
                        } else {
                            s.mesh.set_material(&BTreeSet::new(), n);
                            s.material = n;
                        }
                        changed = true;
                    }
                    if ui.add_enabled(s.mode == SelectMode::Face && !s.selection.is_empty(), egui::Button::new(tr!("Give to selected faces", "Aplicar nas faces"))).clicked() {
                        op = Some("material");
                    }
                });
                if changed && !s.painting {
                    let now = (std::mem::replace(&mut s.mesh.materials, before.0), std::mem::replace(&mut s.mesh.face_mat, before.1));
                    s.checkpoint();
                    (s.mesh.materials, s.mesh.face_mat) = now;
                }
                s.painting = (changed || s.painting) && (ui.input(|i| i.pointer.any_down()) || ui.ctx().egui_wants_keyboard_input());
                ui.separator();
                ui.label(RichText::new(tr!("Texture on the selected faces (UV)", "Textura nas faces selecionadas (UV)")).strong());
                ui.horizontal_wrapped(|ui| {
                    for (code, name, tip) in [
                        ("uv_auto", tr!("Auto", "Auto"), tr!("From each face's direction", "Pela direção de cada face")),
                        ("uv_planar", tr!("Planar", "Plana"), tr!("Flat and continuous across the faces", "Plana e contínua entre as faces")),
                        ("uv_cylinder", tr!("Cylinder", "Cilindro"), tr!("Wrapped around the vertical axis", "Enrolada em volta do eixo vertical")),
                        ("uv_sphere", tr!("Sphere", "Esfera"), tr!("Wrapped around the centre", "Enrolada em volta do centro")),
                        ("uv_face", tr!("Per face", "Por face"), tr!("The whole picture on each face", "A imagem inteira em cada face")),
                    ] {
                        if ui.button(name).on_hover_text(tip).clicked() {
                            op = Some(code);
                        }
                    }
                });
                ui.horizontal(|ui| {
                    ui.label(RichText::new(tr!("metres per repeat", "metros por repetição")).small());
                    ui.add(crate::panels::num(&mut s.uv_scale).range(0.05..=50.0).speed(0.05));
                });
                ui.horizontal(|ui| {
                    for (code, name, tip) in [
                        ("uv_left", "⇠", tr!("Slide the texture", "Desliza a textura")),
                        ("uv_up", "⇡", tr!("Slide the texture", "Desliza a textura")),
                        ("uv_bigger", "➕", tr!("Bigger", "Maior")),
                        ("uv_smaller", "➖", tr!("Smaller", "Menor")),
                        ("uv_turn", "⟳", tr!("Turn 90°", "Girar 90°")),
                    ] {
                        if ui.button(name).on_hover_text(tip).clicked() {
                            op = Some(code);
                        }
                    }
                });
                ui.separator();
                ui.label(RichText::new(tr!("Boolean with another object", "Booleana com outro objeto")).strong());
                egui::ComboBox::from_id_salt("bool_other")
                    .width(240.0)
                    .selected_text(s.other.and_then(|id| others.iter().find(|o| o.0 == id)).map(|o| o.1.clone()).unwrap_or(tr!("(choose)", "(escolha)")))
                    .show_ui(ui, |ui| {
                        for (id, name) in &others {
                            ui.selectable_value(&mut s.other, Some(*id), name);
                        }
                    });
                ui.horizontal(|ui| {
                    use crate::mesh_ops::BoolOp;
                    if ui.button(tr!("Union", "União")).on_hover_text(tr!("Join both into one solid", "Junta os dois num sólido só")).clicked() {
                        boolean = Some(BoolOp::Union);
                    }
                    if ui.button(tr!("Subtract", "Subtrair")).on_hover_text(tr!("Carve the other object out of this one", "Escava o outro objeto neste")).clicked() {
                        boolean = Some(BoolOp::Subtract);
                    }
                    if ui.button(tr!("Intersect", "Interseção")).on_hover_text(tr!("Keep only where both overlap", "Mantém só onde os dois se sobrepõem")).clicked() {
                        boolean = Some(BoolOp::Intersect);
                    }
                });
                ui.label(RichText::new(tr!("Works on closed solids. The other object is hidden afterwards.", "Funciona com sólidos fechados. O outro objeto é escondido depois.")).small().weak());
            });
        if changed {
            self.refresh_mesh_preview();
        }
        if let Some(o) = op {
            self.mesh_op(o);
        }
        if let Some(b) = boolean {
            self.mesh_boolean(b);
        }
    }

    /// Keyboard shortcuts of Edit Mesh mode. Returns `true` when the key was used.
    pub fn mesh_edit_keys(&mut self, ctx: &egui::Context) -> bool {
        if self.mesh_edit.is_none() || ctx.egui_wants_keyboard_input() {
            return false;
        }
        use egui::Key;
        let keys = crate::input::Strokes::of(ctx);
        let pressed = |k: Key| keys.plain(k);
        if keys.cmd(Key::Z) {
            self.mesh_undo();
            return true;
        }
        for (key, op) in [
            (Key::X, "extrude"),
            (Key::I, "inset"),
            (Key::U, "subdivide"),
            (Key::N, "flip"),
            (Key::M, "merge"),
            (Key::A, "all"),
            (Key::L, "loopcut"),
            (Key::B, "bevel"),
            (Key::K, "seam"),
            (Key::Delete, "delete"),
            (Key::Backspace, "delete"),
        ] {
            if pressed(key) {
                self.mesh_op(op);
                return true;
            }
        }
        for (key, mode) in [(Key::Num1, SelectMode::Vertex), (Key::Num2, SelectMode::Edge), (Key::Num3, SelectMode::Face)] {
            if pressed(key) {
                self.mesh_set_mode(mode);
                return true;
            }
        }
        if pressed(Key::Escape) {
            self.finish_mesh_edit(true);
            return true;
        }
        false
    }
}
