//! In-editor 3D modelling: an editable polygon mesh and the operations of Edit Mesh mode
//! (extrude, inset, subdivide, delete, fill, merge, flip, loop cut, bevel, booleans, mirror,
//! materials per face and texture projection), saved to the project as `.obj` (with a `.mtl`
//! for its materials) plus a `.cryomesh` file that keeps what an `.obj` cannot (mirror,
//! texture coordinates set by hand).

use crate::assets::{Material, ModelData, SubMesh, TextureData};
use crate::scene::Shape;
use glam::{Vec2, Vec3};
use serde::{Deserialize, Serialize};
use std::collections::{BTreeSet, HashMap};
use std::path::Path;
use std::sync::Arc;

/// A material of an edited mesh: faces choose one by index.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct MeshMaterial {
    pub name: String,
    pub color: [f32; 3],
    /// A picture of the project (`textures/brick.png`), or empty.
    pub texture: String,
    /// Roughness 0 (mirror) to 1 (chalk); negative: the entity's Shininess.
    pub rough: f32,
    pub metal: f32,
    pub emissive: [f32; 3],
}

impl Default for MeshMaterial {
    fn default() -> Self {
        MeshMaterial { name: "Material".into(), color: [0.8, 0.8, 0.8], texture: String::new(), rough: -1.0, metal: 0.0, emissive: [0.0; 3] }
    }
}

/// Polygon mesh: shared vertex positions and faces with any number of corners.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct EditMesh {
    pub positions: Vec<Vec3>,
    pub faces: Vec<Vec<u32>>,
    /// Smooth shading (averaged normals) instead of flat faces.
    pub smooth: bool,
    /// The material of each face (index in `materials`). With no materials the whole mesh
    /// takes the look of the entity (colour, texture).
    pub face_mat: Vec<u32>,
    /// Texture coordinates of each face's corners, set by the UV tools; `None` is projected
    /// automatically from the face's direction (1 metre = one repeat).
    pub face_uv: Vec<Option<Vec<[f32; 2]>>>,
    pub materials: Vec<MeshMaterial>,
    /// Edges where the surface is cut when it is unfolded.
    #[serde(skip_serializing_if = "BTreeSet::is_empty")]
    pub seams: BTreeSet<(u32, u32)>,
    /// Mirror modifier: the mesh is mirrored across the X, Y and/or Z plane through its
    /// origin (model half, see the whole). Applied when saving the `.obj`.
    pub mirror: [bool; 3],
}

/// The texture coordinates of the corners of a face.
pub type Uv = Vec<[f32; 2]>;

fn edge_key(a: u32, b: u32) -> (u32, u32) {
    (a.min(b), a.max(b))
}

impl EditMesh {
    // ------------------------------------------------------------------ per-face data

    /// Keeps the per-face lists as long as the faces (new faces: first material, projected UVs).
    pub fn sync(&mut self) {
        self.face_mat.resize(self.faces.len(), 0);
        self.face_uv.resize(self.faces.len(), None);
    }

    /// Keeps the faces for which `keep` is true, with their data.
    pub fn retain_faces(&mut self, keep: impl Fn(usize, &[u32]) -> bool) {
        self.sync();
        let flags: Vec<bool> = self.faces.iter().enumerate().map(|(i, f)| keep(i, f)).collect();
        let mut i = 0;
        self.faces.retain(|_| {
            i += 1;
            flags[i - 1]
        });
        let mut i = 0;
        self.face_mat.retain(|_| {
            i += 1;
            flags[i - 1]
        });
        let mut i = 0;
        self.face_uv.retain(|_| {
            i += 1;
            flags[i - 1]
        });
    }

    /// Texture coordinates between two corners of a face that has its own.
    pub fn uv_between(uv: &Option<Uv>, a: usize, b: usize, t: f32) -> [f32; 2] {
        uv.as_ref().map_or([0.0; 2], |uv| Vec2::from(uv[a]).lerp(Vec2::from(uv[b]), t).to_array())
    }

    /// Texture coordinates for a strip that goes on from side `i` of a face, `width` metres:
    /// where the ends of the side are, and where the ends of the far side come to be.
    pub fn uv_strip(&self, f: usize, i: usize, width: f32) -> Option<[[f32; 2]; 4]> {
        let uv = self.face_uv.get(f)?.as_ref()?;
        let j = (i + 1) % uv.len();
        let (a, b) = (Vec2::from(uv[i]), Vec2::from(uv[j]));
        let middle = uv.iter().map(|p| Vec2::from(*p)).sum::<Vec2>() / uv.len() as f32;
        let long = self.positions[self.faces[f][i] as usize].distance(self.positions[self.faces[f][j] as usize]);
        let away = (b - a).perp().normalize_or_zero();
        let away = if away.dot(a - middle) < 0.0 { -away } else { away } * width * (b - a).length() / long.max(1e-6);
        Some([a, b, b + away, a + away].map(|p| p.to_array()))
    }

    /// The texture coordinates of a point as if the face went on beyond its corners.
    pub fn uv_beyond(&self, f: usize, p: Vec3) -> Option<[f32; 2]> {
        let uv = self.face_uv.get(f)?.as_ref()?;
        let at = |i: usize| self.positions[self.faces[f][i] as usize];
        let n = uv.len();
        let (_, i) = (1..n.max(2) - 1).map(|i| ((at(i) - at(0)).cross(at(i + 1) - at(0)).length_squared(), i)).max_by(|a, b| a.0.total_cmp(&b.0))?;
        let (x, y) = (at(i) - at(0), at(i + 1) - at(0));
        let d = p - at(0);
        let (xx, xy, yy, dx, dy) = (x.dot(x), x.dot(y), y.dot(y), d.dot(x), d.dot(y));
        let size = xx * yy - xy * xy;
        if size < 1e-14 {
            return Some(uv[0]);
        }
        let (s, t) = ((dx * yy - dy * xy) / size, (dy * xx - dx * xy) / size);
        let u = |i: usize| Vec2::from(uv[i]);
        Some((u(0) + (u(i) - u(0)) * s + (u(i + 1) - u(0)) * t).to_array())
    }

    /// Edges with new points along them: seams go on over their pieces.
    pub fn split_seams<'a>(&mut self, cuts: impl Iterator<Item = ((u32, u32), &'a [u32])>) {
        for ((a, b), points) in cuts {
            if self.seams.remove(&edge_key(a, b)) {
                let line: Vec<u32> = std::iter::once(a).chain(points.iter().copied()).chain([b]).collect();
                self.seams.extend(line.windows(2).map(|p| edge_key(p[0], p[1])));
            }
        }
    }

    /// Forgets seams of edges that are not there any more.
    pub fn tidy_seams(&mut self) {
        if !self.seams.is_empty() {
            let edges: BTreeSet<(u32, u32)> = self.edges().into_iter().collect();
            self.seams.retain(|e| edges.contains(e));
        }
    }

    /// Adds a face with texture coordinates of its own, or projected ones.
    pub fn push_face_with(&mut self, face: Vec<u32>, like: Option<usize>, uv: Option<Uv>) -> usize {
        let f = self.push_face(face, like);
        self.face_uv[f] = uv;
        f
    }

    /// Adds a face with the material of `like` (when given) and projected UVs.
    pub fn push_face(&mut self, face: Vec<u32>, like: Option<usize>) -> usize {
        self.sync();
        let mat = like.and_then(|f| self.face_mat.get(f).copied()).unwrap_or(0);
        self.faces.push(face);
        self.face_mat.push(mat);
        self.face_uv.push(None);
        self.faces.len() - 1
    }

    /// The texture coordinate of corner `i` of face `f`.
    pub fn corner_uv(&self, f: usize, i: usize) -> Vec2 {
        if let Some(Some(uv)) = self.face_uv.get(f) {
            if let Some(c) = uv.get(i) {
                return Vec2::from(*c);
            }
        }
        box_uv(self.positions[self.faces[f][i] as usize], self.face_normal(f))
    }

    // ------------------------------------------------------------------ queries

    pub fn face_normal(&self, f: usize) -> Vec3 {
        // Newell's method: works for any planar-ish polygon
        let face = &self.faces[f];
        let mut n = Vec3::ZERO;
        for i in 0..face.len() {
            let a = self.positions[face[i] as usize];
            let b = self.positions[face[(i + 1) % face.len()] as usize];
            n += Vec3::new((a.y - b.y) * (a.z + b.z), (a.z - b.z) * (a.x + b.x), (a.x - b.x) * (a.y + b.y));
        }
        n.normalize_or_zero()
    }

    pub fn face_center(&self, f: usize) -> Vec3 {
        let face = &self.faces[f];
        face.iter().map(|i| self.positions[*i as usize]).sum::<Vec3>() / face.len().max(1) as f32
    }

    /// Unique edges as (vertex, vertex) pairs.
    pub fn edges(&self) -> Vec<(u32, u32)> {
        let mut set = BTreeSet::new();
        for face in &self.faces {
            for i in 0..face.len() {
                set.insert(edge_key(face[i], face[(i + 1) % face.len()]));
            }
        }
        set.into_iter().collect()
    }

    /// Vertices used by the given faces.
    pub fn face_vertices(&self, faces: &BTreeSet<usize>) -> BTreeSet<usize> {
        faces.iter().filter_map(|f| self.faces.get(*f)).flatten().map(|v| *v as usize).collect()
    }

    pub fn vertex_normals(&self) -> Vec<Vec3> {
        let mut out = vec![Vec3::ZERO; self.positions.len()];
        for f in 0..self.faces.len() {
            let n = self.face_normal(f);
            for v in &self.faces[f] {
                out[*v as usize] += n;
            }
        }
        out.into_iter().map(|n| n.normalize_or_zero()).collect()
    }

    /// A face in triangles, by the places of its corners in it. Faces that go inwards, and
    /// corners in the middle of a side, are taken into account.
    pub fn triangles(&self, f: usize) -> Vec<[usize; 3]> {
        let at: Vec<Vec3> = self.faces[f].iter().map(|v| self.positions[*v as usize]).collect();
        let (count, n) = (at.len(), self.face_normal(f));
        let double = |a: usize, b: usize, c: usize| (at[b] - at[a]).cross(at[c] - at[a]).dot(n);
        // twice the area over the longest side squared: 0 is a line
        let shape = |a: usize, b: usize, c: usize| double(a, b, c) / at[a].distance_squared(at[b]).max(at[b].distance_squared(at[c])).max(at[c].distance_squared(at[a])).max(1e-20);
        const LINE: f32 = 1e-5;
        if count < 4 || (0..count).all(|i| shape(i, (i + 1) % count, (i + 2) % count) > LINE) {
            return (1..count.max(2) - 1).map(|i| [0, i, i + 1]).collect();
        }
        let (mut left, mut out): (Vec<usize>, _) = ((0..count).collect(), vec![]);
        while left.len() > 3 {
            let many = left.len();
            let ear = |i: usize| {
                let [a, b, c] = [left[(i + many - 1) % many], left[i], left[(i + 1) % many]];
                let good = shape(a, b, c);
                let inside = |p: usize| ![a, b, c].contains(&p) && shape(a, b, p) >= -LINE && shape(b, c, p) >= -LINE && shape(c, a, p) >= -LINE;
                (good > LINE && !left.iter().any(|p| inside(*p))).then_some((good, i))
            };
            let Some((_, i)) = (0..many).filter_map(ear).max_by(|a, b| a.0.total_cmp(&b.0)) else { break };
            out.push([left[(i + many - 1) % many], left[i], left[(i + 1) % many]]);
            left.remove(i);
        }
        // (more than one is left only when the face crosses itself)
        out.extend((1..left.len() - 1).map(|i| [left[0], left[i], left[i + 1]]));
        out
    }

    /// Nearest face hit by a ray (in the mesh's local space): (face index, distance).
    pub fn pick_face(&self, origin: Vec3, dir: Vec3) -> Option<(usize, f32)> {
        let mut best: Option<(usize, f32)> = None;
        for (f, face) in self.faces.iter().enumerate() {
            for t in self.triangles(f) {
                let [a, b, c] = t.map(|i| self.positions[face[i] as usize]);
                // Möller–Trumbore, both sides
                let (e1, e2) = (b - a, c - a);
                let p = dir.cross(e2);
                let det = e1.dot(p);
                if det.abs() < 1e-9 {
                    continue;
                }
                let s = origin - a;
                let u = s.dot(p) / det;
                let q = s.cross(e1);
                let v = dir.dot(q) / det;
                let t = e2.dot(q) / det;
                if t >= 0.0 && u >= 0.0 && v >= 0.0 && u + v <= 1.0 && best.map(|(_, bt)| t < bt).unwrap_or(true) {
                    best = Some((f, t));
                }
            }
        }
        best
    }

    // ------------------------------------------------------------------ operations
    // Each returns the new selection (faces or vertices, as documented).

    /// Extrudes the selected faces as one region along their average normal.
    /// Returns the faces that were moved out (the same indices, now the caps).
    pub fn extrude(&mut self, faces: &BTreeSet<usize>, distance: f32) -> BTreeSet<usize> {
        self.sync();
        let faces: BTreeSet<usize> = faces.iter().copied().filter(|f| *f < self.faces.len()).collect();
        if faces.is_empty() {
            return faces;
        }
        let normal = faces.iter().map(|f| self.face_normal(*f)).sum::<Vec3>().normalize_or_zero();
        // directed boundary edges: edges used by exactly one selected face
        let mut count: HashMap<(u32, u32), usize> = HashMap::new();
        for f in &faces {
            let face = &self.faces[*f];
            for i in 0..face.len() {
                *count.entry(edge_key(face[i], face[(i + 1) % face.len()])).or_default() += 1;
            }
        }
        // duplicate every vertex of the region
        let mut copy: HashMap<u32, u32> = HashMap::new();
        for v in self.face_vertices(&faces) {
            copy.insert(v as u32, self.positions.len() as u32);
            self.positions.push(self.positions[v] + normal * distance);
        }
        let mut sides = vec![];
        for f in &faces {
            let face = self.faces[*f].clone();
            for i in 0..face.len() {
                let (a, b) = (face[i], face[(i + 1) % face.len()]);
                if count[&edge_key(a, b)] == 1 {
                    // (the picture goes on from the face that moves away)
                    let uv = self.uv_strip(*f, i, distance.abs()).map(|[a, b, far_b, far_a]| vec![far_a, far_b, b, a]);
                    sides.push((vec![a, b, copy[&b], copy[&a]], *f, uv));
                }
            }
        }
        for f in &faces {
            self.faces[*f].iter_mut().for_each(|v| *v = copy[v]);
        }
        for (side, like, uv) in sides {
            self.push_face_with(side, Some(like), uv);
        }
        let moved: Vec<(u32, u32)> = self.seams.iter().filter_map(|(a, b)| Some(edge_key(*copy.get(a)?, *copy.get(b)?))).collect();
        self.seams.extend(moved);
        self.tidy_seams();
        faces
    }

    /// Insets each selected face: a smaller face inside it plus a ring of quads.
    /// Returns the inner faces.
    pub fn inset(&mut self, faces: &BTreeSet<usize>, amount: f32) -> BTreeSet<usize> {
        self.sync();
        let amount = amount.clamp(0.01, 0.95);
        let mut out = BTreeSet::new();
        let count = self.faces.len();
        for f in faces.iter().copied().filter(|f| *f < count) {
            let face = self.faces[f].clone();
            let center = self.face_center(f);
            let inner: Vec<u32> = face
                .iter()
                .map(|v| {
                    let p = self.positions[*v as usize];
                    self.positions.push(p.lerp(center, amount));
                    (self.positions.len() - 1) as u32
                })
                .collect();
            let uv = self.face_uv[f].clone();
            let inside: Option<Uv> = uv.as_ref().map(|uv| {
                let middle = uv.iter().map(|p| Vec2::from(*p)).sum::<Vec2>() / uv.len() as f32;
                uv.iter().map(|p| Vec2::from(*p).lerp(middle, amount).to_array()).collect()
            });
            for i in 0..face.len() {
                let j = (i + 1) % face.len();
                let ring = uv.as_ref().zip(inside.as_ref()).map(|(o, n)| vec![o[i], o[j], n[j], n[i]]);
                self.push_face_with(vec![face[i], face[j], inner[j], inner[i]], Some(f), ring);
            }
            self.faces[f] = inner;
            self.face_uv[f] = inside;
            out.insert(f);
        }
        out
    }

    /// Splits each selected face into quads (one per corner). Neighbouring faces receive the new
    /// edge midpoints so the surface stays closed. Returns the new faces.
    pub fn subdivide(&mut self, faces: &BTreeSet<usize>) -> BTreeSet<usize> {
        self.sync();
        let selected: Vec<usize> = faces.iter().copied().filter(|f| *f < self.faces.len()).collect();
        let mut mids: HashMap<(u32, u32), u32> = HashMap::new();
        let mut out = BTreeSet::new();
        let mut new_faces: Vec<(Vec<u32>, usize, Option<Uv>)> = vec![];
        for &f in &selected {
            let face = self.faces[f].clone();
            let n = face.len();
            let center = self.positions.len() as u32;
            self.positions.push(self.face_center(f));
            let mut mid = vec![];
            for i in 0..n {
                let (a, b) = (face[i], face[(i + 1) % n]);
                let m = *mids.entry(edge_key(a, b)).or_insert_with(|| {
                    self.positions.push((self.positions[a as usize] + self.positions[b as usize]) * 0.5);
                    (self.positions.len() - 1) as u32
                });
                mid.push(m);
            }
            let uv = self.face_uv[f].take();
            let middle = uv.as_ref().map(|uv| (uv.iter().map(|p| Vec2::from(*p)).sum::<Vec2>() / n as f32).to_array());
            for i in 0..n {
                let before = (i + n - 1) % n;
                let quad = vec![face[i], mid[i], center, mid[before]];
                let own = middle.map(|middle| {
                    vec![Self::uv_between(&uv, i, i, 0.0), Self::uv_between(&uv, i, (i + 1) % n, 0.5), middle, Self::uv_between(&uv, before, i, 0.5)]
                });
                if i == 0 {
                    self.faces[f] = quad;
                    self.face_uv[f] = own;
                    out.insert(f);
                } else {
                    new_faces.push((quad, f, own));
                }
            }
        }
        // give the midpoints to the faces that were not subdivided
        let skip: BTreeSet<usize> = selected.iter().copied().collect();
        for (f, face) in self.faces.iter_mut().enumerate() {
            if skip.contains(&f) {
                continue;
            }
            let mut patched = Vec::with_capacity(face.len());
            let uv = &mut self.face_uv[f];
            let mut own = vec![];
            for i in 0..face.len() {
                let j = (i + 1) % face.len();
                patched.push(face[i]);
                own.push(Self::uv_between(uv, i, i, 0.0));
                if let Some(m) = mids.get(&edge_key(face[i], face[j])) {
                    patched.push(*m);
                    own.push(Self::uv_between(uv, i, j, 0.5));
                }
            }
            *uv = uv.is_some().then_some(own);
            *face = patched;
        }
        for (q, like, uv) in new_faces {
            out.insert(self.push_face_with(q, Some(like), uv));
        }
        self.split_seams(mids.iter().map(|(e, m)| (*e, std::slice::from_ref(m))));
        out
    }

    pub fn delete_faces(&mut self, faces: &BTreeSet<usize>) {
        self.retain_faces(|i, _| !faces.contains(&i));
        self.remove_unused();
    }

    /// Removes vertices and every face that uses them.
    pub fn delete_vertices(&mut self, vertices: &BTreeSet<usize>) {
        self.retain_faces(|_, f| !f.iter().any(|v| vertices.contains(&(*v as usize))));
        self.remove_unused();
    }

    pub fn flip(&mut self, faces: &BTreeSet<usize>) {
        self.sync();
        for f in faces {
            if let Some(face) = self.faces.get_mut(*f) {
                face.reverse();
                if let Some(Some(uv)) = self.face_uv.get_mut(*f) {
                    uv.reverse();
                }
            }
        }
    }

    /// Creates a face from three or more vertices, ordered around their centre.
    /// Returns the index of the new face.
    pub fn fill(&mut self, vertices: &BTreeSet<usize>) -> Option<usize> {
        let verts: Vec<usize> = vertices.iter().copied().filter(|v| *v < self.positions.len()).collect();
        if verts.len() < 3 {
            return None;
        }
        let center = verts.iter().map(|v| self.positions[*v]).sum::<Vec3>() / verts.len() as f32;
        // plane normal from the first non-degenerate triple
        let mut normal = Vec3::ZERO;
        'find: for i in 0..verts.len() {
            for j in (i + 1)..verts.len() {
                let n = (self.positions[verts[i]] - center).cross(self.positions[verts[j]] - center);
                if n.length_squared() > 1e-10 {
                    normal = n.normalize();
                    break 'find;
                }
            }
        }
        if normal == Vec3::ZERO {
            return None;
        }
        let x = (self.positions[verts[0]] - center).normalize_or_zero();
        let y = normal.cross(x);
        let mut ordered: Vec<(f32, usize)> = verts
            .iter()
            .map(|v| {
                let d = self.positions[*v] - center;
                (d.dot(y).atan2(d.dot(x)), *v)
            })
            .collect();
        ordered.sort_by(|a, b| a.0.partial_cmp(&b.0).unwrap_or(std::cmp::Ordering::Equal));
        Some(self.push_face(ordered.into_iter().map(|(_, v)| v as u32).collect(), None))
    }

    /// Merges the vertices into one at their centre. Returns the surviving vertex.
    pub fn merge(&mut self, vertices: &BTreeSet<usize>) -> Option<usize> {
        let verts: Vec<usize> = vertices.iter().copied().filter(|v| *v < self.positions.len()).collect();
        if verts.len() < 2 {
            return None;
        }
        let center = verts.iter().map(|v| self.positions[*v]).sum::<Vec3>() / verts.len() as f32;
        self.sync();
        let keep = verts[0] as u32;
        self.positions[keep as usize] = center;
        for (fi, face) in self.faces.iter_mut().enumerate() {
            for v in face.iter_mut() {
                if vertices.contains(&(*v as usize)) {
                    *v = keep;
                }
            }
            without_repeats(face, &mut self.face_uv[fi]);
        }
        let joined = |v: u32| if vertices.contains(&(v as usize)) { keep } else { v };
        self.seams = self.seams.iter().map(|(a, b)| edge_key(joined(*a), joined(*b))).filter(|(a, b)| a != b).collect();
        self.retain_faces(|_, f| f.len() >= 3);
        let before = self.positions[keep as usize];
        self.remove_unused();
        self.positions.iter().position(|p| *p == before)
    }

    // ------------------------------------------------------------------ primitives

    /// Polygon version of a primitive, ready to edit (same size as the built-in shape).
    pub fn from_shape(shape: Shape) -> EditMesh {
        let mut m = EditMesh::default();
        let seg = 12usize;
        let ring = |m: &mut EditMesh, y: f32, r: f32| -> Vec<u32> {
            (0..seg)
                .map(|i| {
                    let a = i as f32 / seg as f32 * std::f32::consts::TAU;
                    m.positions.push(Vec3::new(a.cos() * r, y, -a.sin() * r));
                    (m.positions.len() - 1) as u32
                })
                .collect()
        };
        let bridge = |m: &mut EditMesh, lo: &[u32], hi: &[u32]| {
            for i in 0..lo.len() {
                let j = (i + 1) % lo.len();
                m.faces.push(vec![lo[i], lo[j], hi[j], hi[i]]);
            }
        };
        match shape {
            Shape::Cube => {
                for z in [-0.5, 0.5] {
                    for y in [-0.5, 0.5] {
                        for x in [-0.5, 0.5] {
                            m.positions.push(Vec3::new(x, y, z));
                        }
                    }
                }
                // vertex index = x + 2y + 4z
                m.faces = vec![
                    vec![4, 5, 7, 6], // +Z
                    vec![1, 0, 2, 3], // -Z
                    vec![5, 1, 3, 7], // +X
                    vec![0, 4, 6, 2], // -X
                    vec![6, 7, 3, 2], // +Y
                    vec![0, 1, 5, 4], // -Y
                ];
            }
            Shape::Plane => {
                m.positions = vec![
                    Vec3::new(-0.5, 0.0, 0.5),
                    Vec3::new(0.5, 0.0, 0.5),
                    Vec3::new(0.5, 0.0, -0.5),
                    Vec3::new(-0.5, 0.0, -0.5),
                ];
                m.faces = vec![vec![0, 1, 2, 3]];
            }
            Shape::Cylinder => {
                let lo = ring(&mut m, -0.5, 0.5);
                let hi = ring(&mut m, 0.5, 0.5);
                bridge(&mut m, &lo, &hi);
                m.faces.push(hi.clone());
                m.faces.push(lo.iter().rev().copied().collect());
            }
            Shape::Cone => {
                let lo = ring(&mut m, -0.5, 0.5);
                m.positions.push(Vec3::new(0.0, 0.5, 0.0));
                let tip = (m.positions.len() - 1) as u32;
                for i in 0..seg {
                    m.faces.push(vec![lo[i], lo[(i + 1) % seg], tip]);
                }
                m.faces.push(lo.iter().rev().copied().collect());
            }
            Shape::Sphere | Shape::Capsule => {
                // rings from bottom to top; the capsule stretches the two halves apart
                let stretch = if shape == Shape::Capsule { 0.5 } else { 0.0 };
                let stacks = 6usize;
                m.smooth = true;
                m.positions.push(Vec3::new(0.0, -0.5 - stretch, 0.0));
                let bottom = 0u32;
                let mut rings: Vec<Vec<u32>> = vec![];
                for s in 1..stacks {
                    let phi = -std::f32::consts::FRAC_PI_2 + s as f32 / stacks as f32 * std::f32::consts::PI;
                    let y = phi.sin() * 0.5;
                    let offset = if y < 0.0 { -stretch } else { stretch };
                    // the capsule needs two rings at the equator to form its straight side
                    if shape == Shape::Capsule && s == stacks / 2 {
                        rings.push(ring(&mut m, -stretch, 0.5));
                        rings.push(ring(&mut m, stretch, 0.5));
                    } else {
                        rings.push(ring(&mut m, y + offset, phi.cos() * 0.5));
                    }
                }
                m.positions.push(Vec3::new(0.0, 0.5 + stretch, 0.0));
                let top = (m.positions.len() - 1) as u32;
                for i in 0..seg {
                    let j = (i + 1) % seg;
                    m.faces.push(vec![bottom, rings[0][j], rings[0][i]]);
                    let last = rings.last().unwrap();
                    m.faces.push(vec![last[i], last[j], top]);
                }
                for r in 0..rings.len() - 1 {
                    let (lo, hi) = (rings[r].clone(), rings[r + 1].clone());
                    bridge(&mut m, &lo, &hi);
                }
            }
        }
        m
    }

    // ------------------------------------------------------------------ rendering and files

    /// Triangulated copy for the renderer (flat or smooth normals, the faces' UVs), one part
    /// per material; the mirror modifier is applied.
    #[cfg_attr(not(test), allow(dead_code))]
    pub fn to_model(&self, id: u64) -> ModelData {
        self.to_model_with(id, &mut |_| None)
    }

    /// Same, loading the materials' textures with `texture`.
    pub fn to_model_with(&self, id: u64, texture: &mut dyn FnMut(&str) -> Option<Arc<TextureData>>) -> ModelData {
        let m = self.baked();
        let smooth = m.vertex_normals();
        let parts = m.materials.len().max(1);
        let mut verts: Vec<Vec<f32>> = vec![vec![]; parts];
        let mut idx: Vec<Vec<u32>> = vec![vec![]; parts];
        let mut min = Vec3::splat(f32::INFINITY);
        let mut max = Vec3::splat(f32::NEG_INFINITY);
        for (f, face) in m.faces.iter().enumerate() {
            if face.len() < 3 {
                continue;
            }
            let part = if m.materials.is_empty() { 0 } else { (m.face_mat.get(f).copied().unwrap_or(0) as usize).min(parts - 1) };
            let n = m.face_normal(f);
            let (vertices, indices) = (&mut verts[part], &mut idx[part]);
            let base = (vertices.len() / 8) as u32;
            for (i, v) in face.iter().enumerate() {
                let p = m.positions[*v as usize];
                let normal = if m.smooth { smooth[*v as usize] } else { n };
                let uv = m.corner_uv(f, i);
                vertices.extend_from_slice(&[p.x, p.y, p.z, normal.x, normal.y, normal.z, uv.x, uv.y]);
                min = min.min(p);
                max = max.max(p);
            }
            m.triangles(f).iter().for_each(|t| indices.extend(t.map(|i| base + i as u32)));
        }
        if !min.is_finite() {
            min = Vec3::ZERO;
            max = Vec3::ZERO;
        }
        let triangles = idx.iter().map(|i| i.len()).sum::<usize>() / 3;
        let mut subs = vec![];
        for (part, (vertices, indices)) in verts.into_iter().zip(idx).enumerate() {
            if indices.is_empty() && !(subs.is_empty() && part == parts - 1) {
                continue;
            }
            let material = m.materials.get(part).map_or(Material::default(), |mat| Material {
                color: mat.color,
                texture: if mat.texture.is_empty() { None } else { texture(&mat.texture) },
                rough: mat.rough,
                metal: mat.metal,
                emissive: mat.emissive,
                ..Default::default()
            });
            subs.push(SubMesh { vertices, indices, skin: None, bends: vec![], material });
        }
        ModelData {
            id,
            version: 0,
            skeleton: None,
            lods: vec![],
            terrain: None,
            plants: None,
            notes: vec![],
            subs,
            center: (min + max) * 0.5,
            half: ((max - min) * 0.5).max(Vec3::splat(0.001)),
            triangles,
        }
    }

    #[cfg_attr(not(test), allow(dead_code))]
    pub fn to_obj(&self) -> String {
        self.to_obj_with(None)
    }

    /// The `.obj` text; `mtl` names the material library written next to it.
    pub fn to_obj_with(&self, mtl: Option<&str>) -> String {
        let m = self.baked();
        let mut out = String::from("# Made with the Cryo Engine mesh editor\n");
        if let (Some(lib), false) = (mtl, m.materials.is_empty()) {
            out.push_str(&format!("mtllib {lib}\n"));
        }
        out.push_str(if m.smooth { "s 1\n" } else { "s off\n" });
        for p in &m.positions {
            out.push_str(&format!("v {} {} {}\n", p.x, p.y, p.z));
        }
        let normals = m.vertex_normals();
        if m.smooth {
            for n in &normals {
                out.push_str(&format!("vn {} {} {}\n", n.x, n.y, n.z));
            }
        }
        // faces grouped by material
        let mut order: Vec<usize> = (0..m.faces.len()).collect();
        order.sort_by_key(|f| m.face_mat.get(*f).copied().unwrap_or(0));
        let mut current: Option<u32> = None;
        let mut vt = 0;
        for f in order {
            let face = &m.faces[f];
            let mat = m.face_mat.get(f).copied().unwrap_or(0);
            if !m.materials.is_empty() && current != Some(mat) {
                current = Some(mat);
                let name = m.materials.get(mat as usize).map(|x| mtl_name(&x.name, mat)).unwrap_or_else(|| format!("m{mat}"));
                out.push_str(&format!("usemtl {name}\n"));
            }
            let mut line = String::from("f");
            for (i, v) in face.iter().enumerate() {
                // OBJ stores V flipped compared to the engine
                let uv = m.corner_uv(f, i);
                out.push_str(&format!("vt {} {}\n", uv.x, 1.0 - uv.y));
                vt += 1;
                if m.smooth {
                    line.push_str(&format!(" {}/{}/{}", v + 1, vt, v + 1));
                } else {
                    line.push_str(&format!(" {}/{}", v + 1, vt));
                }
            }
            out.push_str(&line);
            out.push('\n');
        }
        out
    }

    /// The `.mtl` text of the materials (texture paths relative to the model's folder).
    pub fn to_mtl(&self, model_dir_depth: usize) -> String {
        let up = "../".repeat(model_dir_depth);
        let mut out = String::from("# Made with the Cryo Engine mesh editor\n");
        for (i, m) in self.materials.iter().enumerate() {
            out.push_str(&format!("newmtl {}\nKd {} {} {}\n", mtl_name(&m.name, i as u32), m.color[0], m.color[1], m.color[2]));
            if m.rough >= 0.0 {
                out.push_str(&format!("Pr {}\n", m.rough));
            }
            if m.metal > 0.0 {
                out.push_str(&format!("Pm {}\n", m.metal));
            }
            if m.emissive.iter().any(|c| *c > 0.0) {
                out.push_str(&format!("Ke {} {} {}\n", m.emissive[0], m.emissive[1], m.emissive[2]));
            }
            if !m.texture.is_empty() {
                out.push_str(&format!("map_Kd {up}{}\n", m.texture));
            }
            out.push('\n');
        }
        out
    }

    /// Reads the polygons of an `.obj` file: positions, faces, texture coordinates.
    pub fn from_obj(src: &str) -> Result<EditMesh, String> {
        let mut m = EditMesh::default();
        let mut current_mat = 0u32;
        let mut uvs: Vec<[f32; 2]> = vec![];
        for (ln, line) in src.lines().enumerate() {
            let mut it = line.split_whitespace();
            match it.next() {
                Some("v") => {
                    let v: Vec<f32> = it.filter_map(|t| t.parse().ok()).collect();
                    if v.len() < 3 {
                        return Err(tr!("line {}: incomplete vertex", "linha {}: vértice incompleto", ln + 1));
                    }
                    m.positions.push(Vec3::new(v[0], v[1], v[2]));
                }
                Some("vn") => m.smooth = true,
                Some("vt") => {
                    let v: Vec<f32> = it.filter_map(|t| t.parse().ok()).collect();
                    uvs.push([v.first().copied().unwrap_or(0.0), 1.0 - v.get(1).copied().unwrap_or(0.0)]);
                }
                Some("usemtl") => {
                    let name = it.next().unwrap_or("").to_string();
                    current_mat = match m.materials.iter().position(|x| x.name == name) {
                        Some(i) => i as u32,
                        None => {
                            m.materials.push(MeshMaterial { name, ..Default::default() });
                            (m.materials.len() - 1) as u32
                        }
                    };
                }
                Some("s") => {
                    if matches!(it.next(), Some("off") | Some("0")) {
                        m.smooth = false;
                    }
                }
                Some("f") => {
                    let mut face = vec![];
                    let mut uv = Some(vec![]);
                    // (a negative number counts from the end)
                    let nth = |t: Option<&str>, len: usize| -> Option<usize> {
                        let i: i64 = t?.parse().ok()?;
                        usize::try_from(if i > 0 { i - 1 } else { len as i64 + i }).ok().filter(|i| *i < len)
                    };
                    for tok in it {
                        let mut parts = tok.split('/');
                        let Some(index) = nth(parts.next(), m.positions.len()) else {
                            return Err(tr!("line {}: invalid vertex index", "linha {}: número de vértice inválido", ln + 1));
                        };
                        face.push(index as u32);
                        uv = uv.zip(nth(parts.next(), uvs.len())).map(|(mut list, i)| {
                            list.push(uvs[i]);
                            list
                        });
                    }
                    without_repeats(&mut face, &mut uv);
                    if face.len() >= 3 {
                        m.faces.push(face);
                        m.face_mat.push(current_mat);
                        m.face_uv.push(uv);
                    }
                }
                _ => {}
            }
        }
        if m.faces.is_empty() {
            return Err(tr!("the model contains no faces", "o modelo não tem faces"));
        }
        if m.face_uv.iter().any(|uv| uv.is_some()) {
            m.seams_from_uv();
        }
        // a file with "s off" after normals keeps flat shading
        if src.lines().any(|l| l.trim() == "s off") {
            m.smooth = false;
        }
        Ok(m)
    }

    /// Reads a model to edit: its `.cryomesh` when there is one (it keeps the mirror and the
    /// hand-made UVs), otherwise the `.obj` and its materials.
    pub fn load(path: &Path) -> Result<EditMesh, String> {
        let side = path.with_extension("cryomesh");
        if let (Ok(text), Ok(obj_time), Ok(side_time)) = (std::fs::read_to_string(&side), std::fs::metadata(path).and_then(|m| m.modified()), std::fs::metadata(&side).and_then(|m| m.modified())) {
            // an .obj changed after the .cryomesh (by another program) wins
            if side_time >= obj_time {
                if let Ok(mut m) = serde_json::from_str::<EditMesh>(&text) {
                    m.sync();
                    return Ok(m);
                }
            }
        }
        let src = std::fs::read_to_string(path).map_err(|e| tr!("could not read ({e})", "não foi possível ler ({e})"))?;
        let mut m = EditMesh::from_obj(&src)?;
        // the colours and textures of its materials
        if let Some(lib) = src.lines().find_map(|l| l.trim().strip_prefix("mtllib ").map(|s| s.trim().to_string())) {
            let dir = path.parent().unwrap_or(Path::new("."));
            if let Ok(mtl) = std::fs::read_to_string(dir.join(&lib)) {
                read_mtl(&mtl, &mut m.materials, dir);
            }
        }
        Ok(m)
    }

    /// Writes the `.obj` (the mirror applied), its `.mtl` when it has materials, and the
    /// `.cryomesh` used to edit it again.
    pub fn save(&self, path: &Path) -> Result<(), String> {
        if let Some(dir) = path.parent() {
            std::fs::create_dir_all(dir).map_err(|e| e.to_string())?;
        }
        let stem = path.file_stem().and_then(|s| s.to_str()).unwrap_or("model").to_string();
        let mtl = (!self.materials.is_empty()).then(|| format!("{stem}.mtl"));
        crate::project::write_atomic(path, self.to_obj_with(mtl.as_deref())).map_err(|e| tr!("could not save the model: {e}", "não foi possível salvar o modelo: {e}"))?;
        if let Some(lib) = &mtl {
            // texture paths are project-relative; the model sits in a sub-folder of the project
            let depth = path.parent().map(|p| p.components().rev().take_while(|c| c.as_os_str() != "models").count() + 1).unwrap_or(1).min(4);
            crate::project::write_atomic(&path.with_file_name(lib), self.to_mtl(depth)).map_err(|e| tr!("could not save the materials: {e}", "não foi possível salvar os materiais: {e}"))?;
        }
        let side = serde_json::to_string(self).map_err(|e| e.to_string())?;
        crate::project::write_atomic(&path.with_extension("cryomesh"), side).map_err(|e| tr!("could not save the mesh: {e}", "não foi possível salvar a malha: {e}"))
    }
}

/// Leaves out corners of a face that are the same vertex as the one before them.
fn without_repeats(face: &mut Vec<u32>, uv: &mut Option<Uv>) {
    let n = face.len();
    let keep: Vec<bool> = (0..n).map(|i| n < 2 || face[i] != face[(i + n - 1) % n]).collect();
    let mut k = keep.iter();
    face.retain(|_| *k.next().unwrap());
    if let Some(uv) = uv {
        let mut k = keep.iter();
        uv.retain(|_| *k.next().unwrap());
    }
}

/// A material name safe for `.mtl` files.
fn mtl_name(name: &str, i: u32) -> String {
    let s: String = name.chars().map(|c| if c.is_alphanumeric() || c == '_' || c == '-' { c } else { '_' }).collect();
    if s.is_empty() {
        format!("m{i}")
    } else {
        s
    }
}

/// Reads colours, finish and textures of an `.mtl` into materials found by name.
fn read_mtl(src: &str, mats: &mut [MeshMaterial], dir: &Path) {
    let mut cur: Option<usize> = None;
    for line in src.lines() {
        let line = line.trim();
        let (key, rest) = line.split_once(char::is_whitespace).unwrap_or((line, ""));
        let rest = rest.trim();
        let nums: Vec<f32> = rest.split_whitespace().filter_map(|t| t.parse().ok()).collect();
        match key {
            "newmtl" => cur = mats.iter().position(|m| m.name == rest),
            _ if cur.is_none() => {}
            "Kd" if nums.len() >= 3 => mats[cur.unwrap()].color = [nums[0], nums[1], nums[2]],
            "Ke" if nums.len() >= 3 => mats[cur.unwrap()].emissive = [nums[0], nums[1], nums[2]],
            "Pr" if !nums.is_empty() => mats[cur.unwrap()].rough = nums[0],
            "Pm" if !nums.is_empty() => mats[cur.unwrap()].metal = nums[0],
            "map_Kd" => {
                // back to a project-relative path: drop the "../" that leave the models folder
                let joined = dir.join(rest);
                let s = joined.to_string_lossy().replace('\\', "/");
                let rel = match s.find("textures/") {
                    Some(i) => s[i..].to_string(),
                    None => rest.trim_start_matches("../").to_string(),
                };
                mats[cur.unwrap()].texture = rel;
            }
            _ => {}
        }
    }
}

impl EditMesh {
    /// The mesh with the mirror modifier applied (vertices on a mirror plane are shared).
    pub fn baked(&self) -> EditMesh {
        let mut m = self.clone();
        m.sync();
        m.mirror = [false; 3];
        for axis in 0..3 {
            if !self.mirror[axis] {
                continue;
            }
            let eps = 1e-4;
            let n = m.positions.len();
            let mut map = vec![0u32; n];
            for i in 0..n {
                let p = m.positions[i];
                if p[axis].abs() < eps {
                    map[i] = i as u32;
                } else {
                    let mut q = p;
                    q[axis] = -q[axis];
                    m.positions.push(q);
                    map[i] = (m.positions.len() - 1) as u32;
                }
            }
            let count = m.faces.len();
            for f in 0..count {
                let mut face: Vec<u32> = m.faces[f].iter().map(|v| map[*v as usize]).collect();
                face.reverse();
                let uv = m.face_uv[f].clone().map(|mut u| {
                    u.reverse();
                    u
                });
                let mat = m.face_mat[f];
                m.faces.push(face);
                m.face_mat.push(mat);
                m.face_uv.push(uv);
            }
            let other: Vec<(u32, u32)> = m.seams.iter().map(|(a, b)| edge_key(map[*a as usize], map[*b as usize])).collect();
            m.seams.extend(other);
        }
        m
    }
}

/// Texture coordinates by projecting along the face's dominant axis (1 unit = 1 tile).
pub fn box_uv(p: Vec3, n: Vec3) -> Vec2 {
    let a = n.abs();
    if a.x >= a.y && a.x >= a.z {
        Vec2::new(p.z + 0.5, 0.5 - p.y)
    } else if a.y >= a.z {
        Vec2::new(p.x + 0.5, p.z + 0.5)
    } else {
        Vec2::new(p.x + 0.5, 0.5 - p.y)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn set(items: &[usize]) -> BTreeSet<usize> {
        items.iter().copied().collect()
    }

    /// Closed surface: every edge is shared by exactly two faces, in opposite directions.
    fn is_closed(m: &EditMesh) -> bool {
        let mut directed: HashMap<(u32, u32), i32> = HashMap::new();
        for face in &m.faces {
            for i in 0..face.len() {
                *directed.entry((face[i], face[(i + 1) % face.len()])).or_default() += 1;
            }
        }
        directed.iter().all(|((a, b), n)| *n == 1 && directed.get(&(*b, *a)) == Some(&1))
    }

    /// Signed volume: positive when the faces point outwards.
    fn volume(m: &EditMesh) -> f32 {
        let mut v = 0.0;
        for face in &m.faces {
            for i in 1..face.len() - 1 {
                let (a, b, c) = (
                    m.positions[face[0] as usize],
                    m.positions[face[i] as usize],
                    m.positions[face[i + 1] as usize],
                );
                v += a.dot(b.cross(c)) / 6.0;
            }
        }
        v
    }

    #[test]
    fn primitives_are_closed_and_face_outwards() {
        for shape in [Shape::Cube, Shape::Cylinder, Shape::Cone, Shape::Sphere, Shape::Capsule] {
            let m = EditMesh::from_shape(shape);
            assert!(is_closed(&m), "{shape:?} is not closed");
            assert!(volume(&m) > 0.05, "{shape:?} volume {}", volume(&m));
        }
        assert!((volume(&EditMesh::from_shape(Shape::Cube)) - 1.0).abs() < 1e-5);
        let plane = EditMesh::from_shape(Shape::Plane);
        assert!(plane.face_normal(0).y > 0.99);
    }

    #[test]
    fn extrude_grows_the_cube_and_keeps_it_closed() {
        let mut m = EditMesh::from_shape(Shape::Cube);
        let top = (0..6).find(|f| m.face_normal(*f).y > 0.9).unwrap();
        let sel = m.extrude(&set(&[top]), 1.0);
        assert_eq!(sel, set(&[top]));
        assert_eq!(m.positions.len(), 12);
        assert_eq!(m.faces.len(), 10);
        assert!(is_closed(&m));
        assert!((volume(&m) - 2.0).abs() < 1e-4, "volume {}", volume(&m));
        assert!((m.face_center(top).y - 1.5).abs() < 1e-5);
    }

    #[test]
    fn extruding_two_adjacent_faces_moves_them_as_one_region() {
        let mut m = EditMesh::from_shape(Shape::Cube);
        m.subdivide(&set(&[0]));
        // two of the four quads that now make up the +Z side
        let quads: Vec<usize> = (0..m.faces.len()).filter(|f| m.face_normal(*f).z > 0.9).collect();
        assert_eq!(quads.len(), 4);
        m.extrude(&set(&quads[..2]), 0.5);
        assert!(is_closed(&m));
        assert!(volume(&m) > 1.2);
    }

    #[test]
    fn inset_subdivide_and_flip() {
        let mut m = EditMesh::from_shape(Shape::Cube);
        let inner = m.inset(&set(&[0]), 0.25);
        assert_eq!(inner.len(), 1);
        assert_eq!(m.faces.len(), 10);
        assert!(is_closed(&m));
        assert!((volume(&m) - 1.0).abs() < 1e-4);

        let new = m.subdivide(&set(&[1]));
        assert_eq!(new.len(), 4);
        assert!(is_closed(&m), "neighbours must receive the midpoints");
        assert!((volume(&m) - 1.0).abs() < 1e-4);

        let n = m.face_normal(2);
        m.flip(&set(&[2]));
        assert!(m.face_normal(2).dot(n) < -0.99);
    }

    #[test]
    fn delete_fill_and_merge() {
        let mut m = EditMesh::from_shape(Shape::Cube);
        let top = (0..6).find(|f| m.face_normal(*f).y > 0.9).unwrap();
        let ring: BTreeSet<usize> = m.faces[top].iter().map(|v| *v as usize).collect();
        m.delete_faces(&set(&[top]));
        assert_eq!(m.faces.len(), 5);
        assert_eq!(m.positions.len(), 8);
        assert!(!is_closed(&m));
        let f = m.fill(&ring).unwrap();
        assert_eq!(m.faces[f].len(), 4);
        // the new face may need flipping, but it closes the hole
        if !is_closed(&m) {
            m.flip(&set(&[f]));
        }
        assert!(is_closed(&m));

        // merging the four top vertices turns the cube into a pyramid
        let survivor = m.merge(&ring).unwrap();
        assert_eq!(m.positions.len(), 5);
        assert!((m.positions[survivor].y - 0.5).abs() < 1e-5);
        assert!(m.faces.iter().all(|f| f.len() >= 3));

        m.delete_vertices(&set(&[survivor]));
        assert_eq!(m.faces.len(), 1, "only the base is left");
    }

    #[test]
    fn obj_round_trip_and_model_conversion() {
        let mut m = EditMesh::from_shape(Shape::Cube);
        m.extrude(&set(&[0]), 0.5);
        let back = EditMesh::from_obj(&m.to_obj()).unwrap();
        assert_eq!(back.faces, m.faces);
        assert!(back.positions.iter().zip(&m.positions).all(|(a, b)| (*a - *b).length() < 1e-5));
        assert!(!back.smooth);

        let model = m.to_model(7);
        assert_eq!(model.triangles, 20);
        assert!((model.half.z - 0.75).abs() < 1e-5);
        // the engine's own .obj loader agrees with what the editor wrote
        let dir = std::env::temp_dir().join(format!("cryo_mesh_{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        m.save(&dir.join("m.obj")).unwrap();
        let loaded = crate::assets::load_model(&dir.join("m.obj")).unwrap();
        assert_eq!(loaded.triangles, 20);
        std::fs::remove_dir_all(dir).ok();

        let mut smooth = EditMesh::from_shape(Shape::Sphere);
        smooth.smooth = true;
        assert!(EditMesh::from_obj(&smooth.to_obj()).unwrap().smooth);
    }

    #[test]
    fn faces_that_go_inwards_are_drawn_only_where_they_are() {
        // an L, with a corner in the middle of one of its sides
        let l = [(0.0, 0.0), (1.0, 0.0), (2.0, 0.0), (2.0, 1.0), (1.0, 1.0), (1.0, 2.0), (0.0, 2.0)];
        for first in 0..l.len() {
            let m = EditMesh { positions: (0..l.len()).map(|i| l[(first + i) % l.len()]).map(|(x, y)| Vec3::new(x, y, 0.0)).collect(), faces: vec![(0..l.len() as u32).collect()], ..Default::default() };
            let sizes: Vec<f32> = m.triangles(0).into_iter().map(|t| t.map(|i| m.positions[i])).map(|[a, b, c]| (b - a).cross(c - a).z * 0.5).collect();
            assert_eq!(sizes.len(), 5);
            assert!(sizes.iter().all(|s| *s > 0.1) && (sizes.iter().sum::<f32>() - 3.0).abs() < 1e-5, "{sizes:?}");
            assert!(m.pick_face(Vec3::new(1.5, 1.5, 5.0), -Vec3::Z).is_none(), "nothing in the corner of the L");
            assert!(m.pick_face(Vec3::new(0.5, 1.5, 5.0), -Vec3::Z).is_some());
        }
    }

    #[test]
    fn picking_hits_the_nearest_face() {
        let m = EditMesh::from_shape(Shape::Cube);
        let (f, t) = m.pick_face(Vec3::new(0.0, 5.0, 0.0), Vec3::NEG_Y).unwrap();
        assert!(m.face_normal(f).y > 0.9);
        assert!((t - 4.5).abs() < 1e-4);
        assert!(m.pick_face(Vec3::new(3.0, 5.0, 0.0), Vec3::NEG_Y).is_none());
        // Faces behind the camera (t < 0) must never be picked
        assert!(m.pick_face(Vec3::new(0.0, 5.0, 0.0), Vec3::Y).is_none());
    }
}
