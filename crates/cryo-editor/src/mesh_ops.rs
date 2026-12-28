//! More modelling tools for [`EditMesh`]: edge loops and rings, loop cut, bevel, texture
//! projection (UV), materials per face, and booleans (union, subtract, intersect).

use crate::mesh_edit::{EditMesh, Uv};
use glam::{Mat4, Vec2, Vec3};
use std::collections::{BTreeSet, HashMap};

fn key(a: u32, b: u32) -> (u32, u32) {
    (a.min(b), a.max(b))
}

/// How the UV tool lays a texture over the selected faces.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Projection {
    /// Back to automatic: each face takes the texture from its main direction.
    Auto,
    /// Flat along the faces' average direction, continuous across them.
    Planar,
    /// Wrapped around the vertical axis through the selection's centre.
    Cylinder,
    /// Wrapped around the selection's centre.
    Sphere,
    /// Each face shows the whole picture once.
    PerFace,
}

impl EditMesh {
    // ------------------------------------------------------------------ edges

    /// Faces on each side of every edge.
    pub fn edge_faces(&self) -> HashMap<(u32, u32), Vec<usize>> {
        let mut out: HashMap<(u32, u32), Vec<usize>> = HashMap::new();
        for (f, face) in self.faces.iter().enumerate() {
            for i in 0..face.len() {
                out.entry(key(face[i], face[(i + 1) % face.len()])).or_default().push(f);
            }
        }
        out
    }

    /// The ring of edges across quads that starts at `edge`: the edges a loop cut crosses,
    /// each pointing the same way as `edge`. Both directions are followed.
    pub fn edge_ring(&self, edge: (u32, u32)) -> Vec<(u32, u32)> {
        let ef = self.edge_faces();
        let opposite = |e: (u32, u32), f: usize| -> Option<(u32, u32)> {
            let face = &self.faces[f];
            if face.len() != 4 {
                return None;
            }
            let i = (0..4).find(|i| key(face[*i], face[(i + 1) % 4]) == key(e.0, e.1))?;
            // keep the direction: a -> b becomes d -> c (a is across from d)
            let (a, b) = (face[i], face[(i + 1) % 4]);
            let (c, d) = (face[(i + 2) % 4], face[(i + 3) % 4]);
            Some(if (a, b) == e { (d, c) } else { (c, d) })
        };
        let start: Vec<usize> = ef.get(&key(edge.0, edge.1)).cloned().unwrap_or_default();
        let mut ring = vec![edge];
        let mut seen: BTreeSet<(u32, u32)> = [key(edge.0, edge.1)].into_iter().collect();
        for (side, &first) in start.iter().enumerate().take(2) {
            let (mut e, mut f) = (edge, first);
            let mut chain = vec![];
            loop {
                let Some(n) = opposite(e, f) else { break };
                if !seen.insert(key(n.0, n.1)) {
                    break; // all the way round
                }
                chain.push(n);
                let Some(&nf) = ef.get(&key(n.0, n.1)).and_then(|fs| fs.iter().find(|x| **x != f)) else { break };
                e = n;
                f = nf;
            }
            if side == 0 {
                ring.extend(chain);
            } else {
                for c in chain {
                    ring.insert(0, c);
                }
            }
        }
        ring
    }

    /// The loop of edges that continues `edge` straight through vertices with four edges.
    pub fn edge_loop(&self, edge: (u32, u32)) -> Vec<(u32, u32)> {
        let edges = self.edges();
        let mut by_vertex: HashMap<u32, Vec<(u32, u32)>> = HashMap::new();
        for e in &edges {
            by_vertex.entry(e.0).or_default().push(*e);
            by_vertex.entry(e.1).or_default().push(*e);
        }
        let ef = self.edge_faces();
        let mut out = vec![key(edge.0, edge.1)];
        let mut seen: BTreeSet<(u32, u32)> = out.iter().copied().collect();
        for start in [edge.1, edge.0] {
            let mut prev = key(edge.0, edge.1);
            let mut v = start;
            loop {
                let around = by_vertex.get(&v).cloned().unwrap_or_default();
                if around.len() != 4 {
                    break;
                }
                // the next edge shares no face with the previous one
                let prev_faces = ef.get(&prev).cloned().unwrap_or_default();
                let next = around.iter().find(|e| **e != prev && !ef.get(e).map(|fs| fs.iter().any(|f| prev_faces.contains(f))).unwrap_or(false));
                let Some(&next) = next else { break };
                if !seen.insert(next) {
                    break;
                }
                out.push(next);
                v = if next.0 == v { next.1 } else { next.0 };
                prev = next;
            }
        }
        out
    }

    /// Cuts `cuts` new edge loops across the ring of quads through `edge`, evenly spaced
    /// (or at `slide`, 0..1, for a single cut). Returns the new edges.
    pub fn loop_cut(&mut self, edge: (u32, u32), cuts: usize, slide: f32) -> Vec<(u32, u32)> {
        self.sync();
        let cuts = cuts.clamp(1, 16);
        if !self.edge_faces().get(&key(edge.0, edge.1)).map(|f| f.iter().any(|f| self.faces[*f].len() == 4)).unwrap_or(false) {
            return vec![]; // no quad to cut across
        }
        let ring = self.edge_ring(edge);
        // new vertices along every ring edge, in the ring's direction
        let mut points: HashMap<(u32, u32), Vec<u32>> = HashMap::new();
        for &(a, b) in &ring {
            let mut list = vec![];
            for k in 0..cuts {
                let t = if cuts == 1 { slide.clamp(0.02, 0.98) } else { (k + 1) as f32 / (cuts + 1) as f32 };
                self.positions.push(self.positions[a as usize].lerp(self.positions[b as usize], t));
                list.push((self.positions.len() - 1) as u32);
            }
            points.insert((a, b), list);
        }
        let get = |points: &HashMap<(u32, u32), Vec<u32>>, a: u32, b: u32| -> Option<Vec<u32>> {
            if let Some(p) = points.get(&(a, b)) {
                return Some(p.clone());
            }
            points.get(&(b, a)).map(|p| p.iter().rev().copied().collect())
        };
        let mut new_edges = vec![];
        let count = self.faces.len();
        let mut add: Vec<(Vec<u32>, usize, Option<Uv>)> = vec![];
        for f in 0..count {
            let face = self.faces[f].clone();
            if face.len() == 4 {
                // a quad crossed by the ring: two of its opposite edges carry new points
                let mut split = None;
                for i in 0..2 {
                    let (a, b) = (face[i], face[i + 1]);
                    let (c, d) = (face[(i + 2) % 4], face[(i + 3) % 4]);
                    if let (Some(p), Some(q)) = (get(&points, a, b), get(&points, c, d)) {
                        split = Some((i, p, q));
                        break;
                    }
                }
                if let Some((i, p, q)) = split {
                    let (a, b, c, d) = (face[i], face[i + 1], face[(i + 2) % 4], face[(i + 3) % 4]);
                    // p runs a -> b, q runs c -> d: q reversed lines up with p
                    let q: Vec<u32> = q.iter().rev().copied().collect();
                    let mut left = vec![a];
                    left.extend(&p);
                    left.push(b);
                    let mut right = vec![d];
                    right.extend(&q);
                    right.push(c);
                    let uv = self.face_uv[f].take();
                    let along = |v: u32, from: usize, to: usize| {
                        let (a, b) = (self.positions[face[from] as usize], self.positions[face[to] as usize]);
                        EditMesh::uv_between(&uv, from, to, self.positions[v as usize].distance(a) / a.distance(b).max(1e-9))
                    };
                    let on_left: Uv = left.iter().map(|v| along(*v, i, i + 1)).collect();
                    let on_right: Uv = right.iter().map(|v| along(*v, (i + 3) % 4, (i + 2) % 4)).collect();
                    let own = |k: usize| uv.is_some().then(|| vec![on_left[k], on_left[k + 1], on_right[k + 1], on_right[k]]);
                    for k in 0..left.len() - 1 {
                        let quad = vec![left[k], left[k + 1], right[k + 1], right[k]];
                        if k == 0 {
                            self.faces[f] = quad;
                            self.face_uv[f] = own(k);
                        } else {
                            add.push((quad, f, own(k)));
                        }
                        if k + 1 < left.len() - 1 {
                            new_edges.push(key(left[k + 1], right[k + 1]));
                        }
                    }
                    continue;
                }
            }
            // other faces next to the ring receive the new points on their edges
            let mut patched = vec![];
            let mut own = vec![];
            for i in 0..face.len() {
                let j = (i + 1) % face.len();
                patched.push(face[i]);
                own.push(EditMesh::uv_between(&self.face_uv[f], i, i, 0.0));
                if let Some(p) = get(&points, face[i], face[j]) {
                    let (a, b) = (self.positions[face[i] as usize], self.positions[face[j] as usize]);
                    own.extend(p.iter().map(|v| EditMesh::uv_between(&self.face_uv[f], i, j, self.positions[*v as usize].distance(a) / a.distance(b).max(1e-9))));
                    patched.extend(p);
                }
            }
            self.faces[f] = patched;
            self.face_uv[f] = self.face_uv[f].is_some().then_some(own);
        }
        for (q, like, uv) in add {
            self.push_face_with(q, Some(like), uv);
        }
        self.split_seams(points.iter().map(|(e, p)| (*e, p.as_slice())));
        new_edges
    }

    // ------------------------------------------------------------------ bevel

    /// Bevels (chamfers) the edges: each becomes a strip `width` wide, the corners get new
    /// faces. Works on closed meshes; returns the new faces.
    pub fn bevel(&mut self, edges: &BTreeSet<(u32, u32)>, width: f32) -> BTreeSet<usize> {
        self.sync();
        let sel: BTreeSet<(u32, u32)> = edges.iter().map(|e| key(e.0, e.1)).collect();
        let mut out = BTreeSet::new();
        if sel.is_empty() || width <= 0.0 {
            return out;
        }
        let ef = self.edge_faces();
        // only edges between two consistently-wound faces (both half-edges present)
        let mut forward: HashMap<(u32, u32), usize> = HashMap::new();
        for (f, face) in self.faces.iter().enumerate() {
            for i in 0..face.len() {
                let (a, b) = (face[i], face[(i + 1) % face.len()]);
                if sel.contains(&key(a, b)) {
                    forward.insert((a, b), f);
                }
            }
        }
        let sel: BTreeSet<(u32, u32)> = sel
            .into_iter()
            .filter(|&(a, b)| {
                ef.get(&(a, b)).map(|f| f.len() == 2).unwrap_or(false)
                    && forward.contains_key(&(a, b))
                    && forward.contains_key(&(b, a))
            })
            .collect();
        if sel.is_empty() {
            return out;
        }
        let beveled: BTreeSet<u32> = sel.iter().flat_map(|e| [e.0, e.1]).collect();
        // no wider than most of the shortest edge at each vertex
        let edges_all = self.edges();
        let mut shortest: HashMap<u32, f32> = HashMap::new();
        for &(a, b) in &edges_all {
            let l = self.positions[a as usize].distance(self.positions[b as usize]);
            for v in [a, b] {
                let e = shortest.entry(v).or_insert(f32::INFINITY);
                *e = e.min(l);
            }
        }
        let w = |v: u32| width.min(shortest.get(&v).copied().unwrap_or(width) * 0.45);
        // a point on each edge that leaves a beveled vertex without being beveled
        let mut on_edge: HashMap<(u32, u32), u32> = HashMap::new(); // (vertex, other end) -> new vertex
        let mut point_on = |m: &mut EditMesh, v: u32, other: u32| -> u32 {
            *on_edge.entry((v, other)).or_insert_with(|| {
                let p = m.positions[v as usize];
                let d = (m.positions[other as usize] - p).normalize_or_zero();
                m.positions.push(p + d * w(v));
                (m.positions.len() - 1) as u32
            })
        };
        // the corner of each face at each beveled vertex: (face, vertex) -> new vertices
        let mut corner: HashMap<(usize, u32), Vec<u32>> = HashMap::new();
        let count = self.faces.len();
        // how the faces that change were: their corners and texture coordinates
        let mut before: HashMap<usize, (Vec<u32>, Option<Uv>)> = HashMap::new();
        for f in 0..count {
            let face = self.faces[f].clone();
            let n = face.len();
            let mut rebuilt = vec![];
            for i in 0..n {
                let v = face[i];
                if !beveled.contains(&v) {
                    rebuilt.push(v);
                    continue;
                }
                let prev = face[(i + n - 1) % n];
                let next = face[(i + 1) % n];
                let sp = sel.contains(&key(prev, v));
                let sn = sel.contains(&key(v, next));
                let pts = match (sp, sn) {
                    (true, true) => {
                        // between two beveled edges: a point inside the face
                        let p = self.positions[v as usize];
                        let d1 = (self.positions[prev as usize] - p).normalize_or_zero();
                        let d2 = (self.positions[next as usize] - p).normalize_or_zero();
                        self.positions.push(p + (d1 + d2) * w(v));
                        vec![(self.positions.len() - 1) as u32]
                    }
                    (true, false) => vec![point_on(self, v, next)],
                    (false, true) => vec![point_on(self, v, prev)],
                    (false, false) => vec![point_on(self, v, prev), point_on(self, v, next)],
                };
                corner.insert((f, v), pts.clone());
                rebuilt.extend(pts);
            }
            if rebuilt != face {
                // the picture stays where it is: what is cut off takes its own with it
                let own = rebuilt.iter().map(|v| self.uv_beyond(f, self.positions[*v as usize])).collect();
                before.insert(f, (face, std::mem::replace(&mut self.face_uv[f], own)));
            }
            self.faces[f] = rebuilt;
        }
        let kept = |v: u32, other: u32| -> u32 { *on_edge.get(&(v, other)).unwrap_or(&v) };
        let more: Vec<(u32, u32)> = self.seams.iter().filter(|e| !sel.contains(e)).map(|(a, b)| key(kept(*a, *b), kept(*b, *a))).collect();
        self.seams.extend(more);
        // a strip along every beveled edge
        for &(a, b) in &sel {
            let (f1, f2) = (forward[&(a, b)], forward[&(b, a)]);
            let a1 = *corner[&(f1, a)].last().unwrap();
            let b1 = *corner[&(f1, b)].first().unwrap();
            let b2 = *corner[&(f2, b)].last().unwrap();
            let a2 = *corner[&(f2, a)].first().unwrap();
            // the strip shows what is between its faces where the picture goes on from one to the
            // other, or goes on from the first
            let had = |f: usize, v: u32| {
                let (face, uv) = before.get(&f)?;
                Some(Vec2::from(uv.as_ref()?[face.iter().position(|w| *w == v)?]))
            };
            let on = |f: usize, v: u32| Some(self.face_uv[f].as_ref()?[self.faces[f].iter().position(|w| *w == v)?]);
            let goes_on = [a, b].iter().all(|v| matches!((had(f1, *v), had(f2, *v)), (Some(p), Some(q)) if p.distance(q) < 1e-4));
            let uv = if goes_on {
                [on(f1, b1), on(f1, a1), on(f2, a2), on(f2, b2)].into_iter().collect()
            } else {
                let wide = self.positions[a1 as usize].distance(self.positions[a2 as usize]);
                let side = (0..self.faces[f1].len()).find(|i| self.faces[f1][*i] == a1 && self.faces[f1][(i + 1) % self.faces[f1].len()] == b1);
                side.and_then(|i| self.uv_strip(f1, i, wide)).map(|[a, b, far_b, far_a]| vec![b, a, far_a, far_b])
            };
            if self.seams.contains(&(a, b)) {
                self.seams.insert(key(a1, b1));
            }
            out.insert(self.push_face_with(vec![b1, a1, a2, b2], Some(f1), uv));
        }
        // a cap at vertices where the bevel leaves a hole (three or more new points around it)
        for &v in &beveled {
            // the faces around v, in order, and the points they put there
            let around: Vec<usize> = (0..count).filter(|f| corner.contains_key(&(*f, v))).collect();
            let mut pts: Vec<u32> = around.iter().flat_map(|f| corner[&(*f, v)].clone()).collect();
            pts.sort();
            pts.dedup();
            let edges_here = edges_all.iter().filter(|e| e.0 == v || e.1 == v).count();
            let all_beveled = edges_all.iter().filter(|e| e.0 == v || e.1 == v).all(|e| sel.contains(e));
            if pts.len() >= 3 && (all_beveled || edges_here >= 4) {
                let set: BTreeSet<usize> = pts.iter().map(|p| *p as usize).collect();
                if let Some(f) = self.fill(&set) {
                    // face it away from the solid: the same way as the old vertex's surroundings
                    let center = self.face_center(f);
                    let outward = self.positions[v as usize] - center;
                    if self.face_normal(f).dot(outward) < 0.0 {
                        self.flip(&[f].into_iter().collect());
                    }
                    self.face_mat[f] = self.face_mat[around[0]];
                    let next_to = around.iter().find(|g| self.face_uv[**g].is_some());
                    self.face_uv[f] = next_to.and_then(|g| self.faces[f].iter().map(|v| self.uv_beyond(*g, self.positions[*v as usize])).collect());
                    out.insert(f);
                }
            }
        }
        self.remove_unused();
        out
    }

    /// Drops vertices no face uses (keeping the order of the rest).
    pub fn remove_unused(&mut self) {
        let mut used = vec![false; self.positions.len()];
        for f in &self.faces {
            for v in f {
                used[*v as usize] = true;
            }
        }
        let mut remap = vec![0u32; self.positions.len()];
        let mut kept = vec![];
        for (i, p) in self.positions.iter().enumerate() {
            if used[i] {
                remap[i] = kept.len() as u32;
                kept.push(*p);
            }
        }
        self.positions = kept;
        for f in &mut self.faces {
            for v in f.iter_mut() {
                *v = remap[*v as usize];
            }
        }
        // (their order stays, so a seam still begins at its smaller vertex)
        self.seams = self.seams.iter().filter(|(a, b)| used[*a as usize] && used[*b as usize]).map(|(a, b)| (remap[*a as usize], remap[*b as usize])).collect();
        self.tidy_seams();
    }

    // ------------------------------------------------------------------ materials and UVs

    /// Gives the faces a material (adding materials up to that index if needed).
    pub fn set_material(&mut self, faces: &BTreeSet<usize>, mat: u32) {
        self.sync();
        while self.materials.len() <= mat as usize {
            let n = self.materials.len();
            self.materials.push(crate::mesh_edit::MeshMaterial { name: format!("Material{}", n + 1), ..Default::default() });
        }
        for f in faces {
            if let Some(m) = self.face_mat.get_mut(*f) {
                *m = mat;
            }
        }
    }

    /// Lays texture coordinates over the faces. `scale`: metres per repeat.
    pub fn project_uv(&mut self, faces: &BTreeSet<usize>, how: Projection, scale: f32) {
        self.sync();
        let faces: Vec<usize> = faces.iter().copied().filter(|f| *f < self.faces.len()).collect();
        if faces.is_empty() {
            return;
        }
        let s = 1.0 / scale.max(0.01);
        let center = faces.iter().map(|f| self.face_center(*f)).sum::<Vec3>() / faces.len() as f32;
        let normal = faces.iter().map(|f| self.face_normal(*f)).sum::<Vec3>().normalize_or(Vec3::Y);
        // a frame on the plane: u to the right, v down
        let up = if normal.y.abs() > 0.9 { Vec3::Z } else { Vec3::Y };
        let u_axis = up.cross(normal).normalize_or(Vec3::X);
        let v_axis = normal.cross(u_axis);
        for &f in &faces {
            let face = self.faces[f].clone();
            let uv: Option<Vec<[f32; 2]>> = match how {
                Projection::Auto => None,
                Projection::Planar => Some(face.iter().map(|v| {
                    let d = self.positions[*v as usize] - center;
                    [d.dot(u_axis) * s + 0.5, -d.dot(v_axis) * s + 0.5]
                }).collect()),
                Projection::Cylinder => {
                    let mut out: Vec<[f32; 2]> = face.iter().map(|v| {
                        let d = self.positions[*v as usize] - center;
                        let a = d.z.atan2(d.x) / std::f32::consts::TAU + 0.5;
                        [a, -d.y * s + 0.5]
                    }).collect();
                    seam(&mut out);
                    Some(out)
                }
                Projection::Sphere => {
                    let mut out: Vec<[f32; 2]> = face.iter().map(|v| {
                        let d = (self.positions[*v as usize] - center).normalize_or(Vec3::Y);
                        [d.z.atan2(d.x) / std::f32::consts::TAU + 0.5, 0.5 - d.y.asin() / std::f32::consts::PI]
                    }).collect();
                    seam(&mut out);
                    Some(out)
                }
                Projection::PerFace => {
                    let n = face.len();
                    Some((0..n).map(|i| match (n, i) {
                        (4, 0) => [0.0, 1.0],
                        (4, 1) => [1.0, 1.0],
                        (4, 2) => [1.0, 0.0],
                        (4, 3) => [0.0, 0.0],
                        _ => {
                            let a = i as f32 / n as f32 * std::f32::consts::TAU;
                            [0.5 + a.cos() * 0.5, 0.5 - a.sin() * 0.5]
                        }
                    }).collect())
                }
            };
            self.face_uv[f] = uv;
        }
    }

    /// Moves, scales or turns the texture on the faces (their current coordinates).
    pub fn transform_uv(&mut self, faces: &BTreeSet<usize>, offset: Vec2, scale: Vec2, turn_degrees: f32) {
        self.sync();
        let (sn, cs) = turn_degrees.to_radians().sin_cos();
        for &f in faces {
            if f >= self.faces.len() {
                continue;
            }
            let uv: Vec<[f32; 2]> = (0..self.faces[f].len()).map(|i| self.corner_uv(f, i).to_array()).collect();
            let c = uv.iter().fold(Vec2::ZERO, |a, p| a + Vec2::from(*p)) / uv.len().max(1) as f32;
            self.face_uv[f] = Some(
                uv.into_iter()
                    .map(|p| {
                        let d = (Vec2::from(p) - c) * scale;
                        let r = Vec2::new(d.x * cs - d.y * sn, d.x * sn + d.y * cs);
                        (c + r + offset).to_array()
                    })
                    .collect(),
            );
        }
    }

    // ------------------------------------------------------------------ mirror

    /// Makes the mirror permanent: the other half becomes real geometry.
    pub fn apply_mirror(&mut self) {
        *self = self.baked();
    }

    /// Deletes the half beyond a mirror plane so the modifier can build it (cuts across faces
    /// are not made: faces with any corner on the far side are removed).
    pub fn keep_half(&mut self, axis: usize) {
        let far: BTreeSet<usize> = self.positions.iter().enumerate().filter(|(_, p)| p[axis] < -1e-4).map(|(i, _)| i).collect();
        self.retain_faces(|_, f| !f.iter().any(|v| far.contains(&(*v as usize))));
        self.remove_unused();
    }

    // ------------------------------------------------------------------ booleans

    /// A mesh made from triangles (an imported model's surface), with shared corners welded.
    pub fn from_triangles(points: &[Vec3], tris: &[[u32; 3]]) -> EditMesh {
        let mut m = EditMesh::default();
        let mut weld: HashMap<[i64; 3], u32> = HashMap::new();
        let mut map = vec![0u32; points.len()];
        for (i, p) in points.iter().enumerate() {
            let k = [(p.x * 1e4).round() as i64, (p.y * 1e4).round() as i64, (p.z * 1e4).round() as i64];
            map[i] = *weld.entry(k).or_insert_with(|| {
                m.positions.push(*p);
                (m.positions.len() - 1) as u32
            });
        }
        for t in tris {
            let f = vec![map[t[0] as usize], map[t[1] as usize], map[t[2] as usize]];
            if f[0] != f[1] && f[1] != f[2] && f[0] != f[2] {
                m.faces.push(f);
            }
        }
        m.sync();
        m
    }

    /// Union, subtraction or intersection with another closed mesh (`other_to_self` brings its
    /// points into this mesh's space). The other mesh's faces take material `other_mat`.
    pub fn boolean(&mut self, other: &EditMesh, other_to_self: Mat4, op: BoolOp, other_mat: u32) {
        let base = self.baked();
        let mut a = csg::from_mesh(&base, Mat4::IDENTITY, None);
        let mut b = csg::from_mesh(&other.baked(), other_to_self, Some(other_mat));
        let polys = match op {
            BoolOp::Union => csg::union(&mut a, &mut b),
            BoolOp::Subtract => csg::subtract(&mut a, &mut b),
            BoolOp::Intersect => csg::intersect(&mut a, &mut b),
        };
        let mut m = EditMesh { smooth: self.smooth, materials: self.materials.clone(), ..Default::default() };
        let mut weld: HashMap<[i64; 3], u32> = HashMap::new();
        for p in polys {
            let mut face = vec![];
            for v in &p.verts {
                let k = [(v.x * 1e4).round() as i64, (v.y * 1e4).round() as i64, (v.z * 1e4).round() as i64];
                let i = *weld.entry(k).or_insert_with(|| {
                    m.positions.push(*v);
                    (m.positions.len() - 1) as u32
                });
                if face.last() != Some(&i) && face.first() != Some(&i) {
                    face.push(i);
                }
            }
            if face.len() >= 3 {
                m.faces.push(face);
                m.face_mat.push(p.mat);
                m.face_uv.push(None);
            }
        }
        if !m.faces.is_empty() && other_mat as usize >= m.materials.len() && !m.materials.is_empty() {
            m.set_material(&BTreeSet::new(), other_mat);
        }
        *self = m;
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum BoolOp {
    Union,
    Subtract,
    Intersect,
}

/// Keeps a wrapped face from spanning the whole texture where the projection meets itself.
fn seam(uv: &mut [[f32; 2]]) {
    let max = uv.iter().map(|p| p[0]).fold(f32::MIN, f32::max);
    for p in uv.iter_mut() {
        if max - p[0] > 0.5 {
            p[0] += 1.0;
        }
    }
}

/// Constructive solid geometry with BSP trees (after Evan Wallace's csg.js): convex polygons
/// are split by each other's planes and the parts inside or outside are kept.
mod csg {
    use super::EditMesh;
    use glam::{Mat4, Vec3};

    const EPS: f32 = 1e-5;

    #[derive(Clone, Debug)]
    pub struct Poly {
        pub verts: Vec<Vec3>,
        pub normal: Vec3,
        pub w: f32,
        pub mat: u32,
    }

    impl Poly {
        fn new(verts: Vec<Vec3>, mat: u32) -> Option<Poly> {
            if verts.len() < 3 {
                return None;
            }
            let mut n = Vec3::ZERO;
            for i in 0..verts.len() {
                let (a, b) = (verts[i], verts[(i + 1) % verts.len()]);
                n += Vec3::new((a.y - b.y) * (a.z + b.z), (a.z - b.z) * (a.x + b.x), (a.x - b.x) * (a.y + b.y));
            }
            let normal = n.normalize_or_zero();
            if normal == Vec3::ZERO {
                return None;
            }
            Some(Poly { w: normal.dot(verts[0]), verts, normal, mat })
        }
        fn flip(&mut self) {
            self.verts.reverse();
            self.normal = -self.normal;
            self.w = -self.w;
        }
    }

    #[derive(Clone, Copy)]
    struct Plane {
        n: Vec3,
        w: f32,
    }

    impl Plane {
        fn flip(&mut self) {
            self.n = -self.n;
            self.w = -self.w;
        }
        /// Splits a polygon: (coplanar front, coplanar back, front, back).
        fn split(&self, p: &Poly, cf: &mut Vec<Poly>, cb: &mut Vec<Poly>, front: &mut Vec<Poly>, back: &mut Vec<Poly>) {
            const COPLANAR: u8 = 0;
            const FRONT: u8 = 1;
            const BACK: u8 = 2;
            let mut kind = 0u8;
            let types: Vec<u8> = p
                .verts
                .iter()
                .map(|v| {
                    let t = self.n.dot(*v) - self.w;
                    let k = if t < -EPS { BACK } else if t > EPS { FRONT } else { COPLANAR };
                    kind |= k;
                    k
                })
                .collect();
            match kind {
                COPLANAR => {
                    if self.n.dot(p.normal) > 0.0 {
                        cf.push(p.clone())
                    } else {
                        cb.push(p.clone())
                    }
                }
                FRONT => front.push(p.clone()),
                BACK => back.push(p.clone()),
                _ => {
                    let (mut f, mut b) = (vec![], vec![]);
                    let n = p.verts.len();
                    for i in 0..n {
                        let j = (i + 1) % n;
                        let (ti, tj) = (types[i], types[j]);
                        let (vi, vj) = (p.verts[i], p.verts[j]);
                        if ti != BACK {
                            f.push(vi);
                        }
                        if ti != FRONT {
                            b.push(vi);
                        }
                        if (ti | tj) == 3 {
                            let t = (self.w - self.n.dot(vi)) / self.n.dot(vj - vi);
                            let v = vi.lerp(vj, t);
                            f.push(v);
                            b.push(v);
                        }
                    }
                    if let Some(x) = Poly::new(f, p.mat) {
                        front.push(Poly { normal: p.normal, w: p.w, ..x });
                    }
                    if let Some(x) = Poly::new(b, p.mat) {
                        back.push(Poly { normal: p.normal, w: p.w, ..x });
                    }
                }
            }
        }
    }

    #[derive(Default)]
    pub struct Node {
        plane: Option<Plane>,
        front: Option<Box<Node>>,
        back: Option<Box<Node>>,
        polys: Vec<Poly>,
    }

    impl Node {
        pub fn new(polys: Vec<Poly>) -> Node {
            let mut n = Node::default();
            n.build(polys);
            n
        }
        fn invert(&mut self) {
            for p in &mut self.polys {
                p.flip();
            }
            if let Some(pl) = &mut self.plane {
                pl.flip();
            }
            if let Some(f) = &mut self.front {
                f.invert();
            }
            if let Some(b) = &mut self.back {
                b.invert();
            }
            std::mem::swap(&mut self.front, &mut self.back);
        }
        fn clip_polys(&self, polys: Vec<Poly>) -> Vec<Poly> {
            let Some(plane) = self.plane else { return polys };
            let (mut front, mut back) = (vec![], vec![]);
            for p in &polys {
                let (mut cf, mut cb) = (vec![], vec![]);
                plane.split(p, &mut cf, &mut cb, &mut front, &mut back);
                front.extend(cf);
                back.extend(cb);
            }
            let front = match &self.front {
                Some(f) => f.clip_polys(front),
                None => front,
            };
            let back = match &self.back {
                Some(b) => b.clip_polys(back),
                None => vec![],
            };
            let mut out = front;
            out.extend(back);
            out
        }
        fn clip_to(&mut self, other: &Node) {
            self.polys = other.clip_polys(std::mem::take(&mut self.polys));
            if let Some(f) = &mut self.front {
                f.clip_to(other);
            }
            if let Some(b) = &mut self.back {
                b.clip_to(other);
            }
        }
        fn all(&self) -> Vec<Poly> {
            let mut out = self.polys.clone();
            if let Some(f) = &self.front {
                out.extend(f.all());
            }
            if let Some(b) = &self.back {
                out.extend(b.all());
            }
            out
        }
        fn build(&mut self, polys: Vec<Poly>) {
            if polys.is_empty() {
                return;
            }
            // genuinely iterative over a heap work stack to avoid call-stack overflow on deep BSP trees
            let mut work: Vec<(&mut Node, Vec<Poly>)> = vec![(self, polys)];
            while let Some((node, polys)) = work.pop() {
                if polys.is_empty() {
                    continue;
                }
                let plane = *node.plane.get_or_insert(Plane { n: polys[0].normal, w: polys[0].w });
                let (mut front, mut back) = (vec![], vec![]);
                for p in &polys {
                    let (mut cf, mut cb) = (vec![], vec![]);
                    plane.split(p, &mut cf, &mut cb, &mut front, &mut back);
                    node.polys.extend(cf);
                    node.polys.extend(cb);
                }
                if !back.is_empty() {
                    work.push((node.back.get_or_insert_with(Default::default), back));
                }
                if !front.is_empty() {
                    work.push((node.front.get_or_insert_with(Default::default), front));
                }
            }
        }
    }

    pub fn from_mesh(m: &EditMesh, xf: Mat4, mat: Option<u32>) -> Node {
        let polys = m
            .faces
            .iter()
            .enumerate()
            .filter_map(|(f, face)| {
                let verts: Vec<Vec3> = face.iter().map(|v| xf.transform_point3(m.positions[*v as usize])).collect();
                // keep polygons convex: split anything bigger than a quad into a fan
                let mat = mat.unwrap_or_else(|| m.face_mat.get(f).copied().unwrap_or(0));
                if verts.len() <= 4 {
                    Poly::new(verts, mat).map(|p| vec![p])
                } else {
                    Some((1..verts.len() - 1).filter_map(|i| Poly::new(vec![verts[0], verts[i], verts[i + 1]], mat)).collect())
                }
            })
            .flatten()
            .collect();
        Node::new(polys)
    }

    pub fn union(a: &mut Node, b: &mut Node) -> Vec<Poly> {
        a.clip_to(b);
        b.clip_to(a);
        b.invert();
        b.clip_to(a);
        b.invert();
        let mut out = a.all();
        out.extend(b.all());
        out
    }

    pub fn subtract(a: &mut Node, b: &mut Node) -> Vec<Poly> {
        a.invert();
        a.clip_to(b);
        b.clip_to(a);
        b.invert();
        b.clip_to(a);
        b.invert();
        a.build(b.all());
        a.invert();
        a.all()
    }

    pub fn intersect(a: &mut Node, b: &mut Node) -> Vec<Poly> {
        a.invert();
        b.clip_to(a);
        b.invert();
        a.clip_to(b);
        b.clip_to(a);
        a.build(b.all());
        a.invert();
        a.all()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::scene::Shape;

    fn closed(m: &EditMesh) -> bool {
        let mut directed: HashMap<(u32, u32), i32> = HashMap::new();
        for face in &m.faces {
            for i in 0..face.len() {
                *directed.entry((face[i], face[(i + 1) % face.len()])).or_default() += 1;
            }
        }
        directed.iter().all(|((a, b), n)| *n == 1 && directed.get(&(*b, *a)) == Some(&1))
    }

    fn volume(m: &EditMesh) -> f32 {
        let mut v = 0.0;
        for face in &m.faces {
            for i in 1..face.len() - 1 {
                let (a, b, c) = (m.positions[face[0] as usize], m.positions[face[i] as usize], m.positions[face[i + 1] as usize]);
                v += a.dot(b.cross(c)) / 6.0;
            }
        }
        v
    }

    #[test]
    fn loop_cut_splits_the_ring_of_a_cube() {
        let mut m = EditMesh::from_shape(Shape::Cube);
        // an edge of the +Z face going around the cube's sides
        let e = (4, 5);
        let ring = m.edge_ring(e);
        assert_eq!(ring.len(), 4, "four parallel edges around the cube: {ring:?}");
        let new = m.loop_cut(e, 1, 0.5);
        assert_eq!(new.len(), 4, "a new loop of four edges");
        assert_eq!(m.faces.len(), 10);
        assert!(closed(&m));
        assert!((volume(&m) - 1.0).abs() < 1e-4);
        // two cuts at once
        let mut m = EditMesh::from_shape(Shape::Cube);
        m.loop_cut((4, 5), 2, 0.5);
        assert_eq!(m.faces.len(), 14);
        assert!(closed(&m));
        // the loop of the new edges can be selected again
        let mut m = EditMesh::from_shape(Shape::Cube);
        let new = m.loop_cut((4, 5), 1, 0.5);
        let lp = m.edge_loop(new[0]);
        assert_eq!(lp.len(), 4, "{lp:?}");
    }

    #[test]
    fn bevel_rounds_edges_and_keeps_the_cube_closed() {
        // one edge
        let mut m = EditMesh::from_shape(Shape::Cube);
        let e: BTreeSet<(u32, u32)> = [(6, 7)].into_iter().collect();
        let added = m.bevel(&e, 0.1);
        assert_eq!(added.len(), 1);
        assert_eq!(m.faces.len(), 7);
        assert!(closed(&m), "{:?}", m.faces);
        let v = volume(&m);
        assert!(v < 1.0 && v > 0.99, "a sliver cut off: {v}");
        // every edge: a chamfered cube, 6 faces + 12 strips + 8 corners
        let mut m = EditMesh::from_shape(Shape::Cube);
        let all: BTreeSet<(u32, u32)> = m.edges().into_iter().collect();
        m.bevel(&all, 0.1);
        assert_eq!(m.faces.len(), 26);
        assert!(closed(&m), "{:?}", m.faces);
        assert!(volume(&m) > 0.9 && volume(&m) < 1.0);
        // inconsistently wound shared edge must not panic
        let mut bad = EditMesh::from_shape(Shape::Cube);
        bad.faces[0].reverse();
        let all: BTreeSet<(u32, u32)> = bad.edges().into_iter().collect();
        let _ = bad.bevel(&all, 0.1);
    }

    #[test]
    fn booleans_cut_join_and_intersect_solids() {
        let cube = EditMesh::from_shape(Shape::Cube);
        let shift = Mat4::from_translation(Vec3::new(0.5, 0.0, 0.0));
        let mut u = cube.clone();
        u.boolean(&cube, shift, BoolOp::Union, 0);
        assert!((volume(&u) - 1.5).abs() < 1e-3, "union: {}", volume(&u));
        let mut s = cube.clone();
        s.boolean(&cube, shift, BoolOp::Subtract, 0);
        assert!((volume(&s) - 0.5).abs() < 1e-3, "subtract: {}", volume(&s));
        let mut i = cube.clone();
        i.boolean(&cube, shift, BoolOp::Intersect, 0);
        assert!((volume(&i) - 0.5).abs() < 1e-3, "intersect: {}", volume(&i));
        assert!(s.positions.iter().all(|p| p.x <= 0.0 + 1e-4), "only the left half is left");
    }

    #[test]
    fn mirror_materials_and_uv_projection() {
        let mut m = EditMesh::from_shape(Shape::Cube);
        m.keep_half(0);
        assert!(m.faces.len() < 6);
        m.mirror[0] = true;
        let full = m.baked();
        assert!(full.positions.iter().any(|p| p.x > 0.4), "the other half is built");
        // materials per face: two parts in the model
        let mut m = EditMesh::from_shape(Shape::Cube);
        m.set_material(&[0, 1].into_iter().collect(), 1);
        assert_eq!(m.materials.len(), 2);
        let model = m.to_model(1);
        assert_eq!(model.subs.len(), 2);
        // a planar projection spreads one picture over the top
        let top: BTreeSet<usize> = (0..m.faces.len()).filter(|f| m.face_normal(*f).y > 0.9).collect();
        m.project_uv(&top, Projection::PerFace, 1.0);
        let f = *top.iter().next().unwrap();
        let uvs: Vec<Vec2> = (0..4).map(|i| m.corner_uv(f, i)).collect();
        assert!(uvs.iter().any(|u| *u == Vec2::new(0.0, 0.0)) && uvs.iter().any(|u| *u == Vec2::new(1.0, 1.0)));
        m.transform_uv(&top, Vec2::new(0.5, 0.0), Vec2::splat(2.0), 0.0);
        let moved = m.corner_uv(f, 0);
        assert!((moved - uvs[0]).length() > 0.1);
        // everything survives the round trip through the files
        let dir = std::env::temp_dir().join(format!("cryo_meshops_{}", std::process::id()));
        let path = dir.join("models/box.obj");
        let mut mm = m.clone();
        mm.materials[1].color = [1.0, 0.0, 0.0];
        mm.materials[1].texture = "textures/brick.png".into();
        mm.save(&path).unwrap();
        let obj = std::fs::read_to_string(&path).unwrap();
        assert!(obj.contains("mtllib box.mtl") && obj.contains("usemtl"));
        let mtl = std::fs::read_to_string(dir.join("models/box.mtl")).unwrap();
        assert!(mtl.contains("map_Kd ../textures/brick.png"), "{mtl}");
        let back = EditMesh::load(&path).unwrap();
        assert_eq!(back, { let mut x = mm.clone(); x.sync(); x });
        // without the .cryomesh, the .obj and .mtl give the materials back
        std::fs::remove_file(dir.join("models/box.cryomesh")).unwrap();
        let back = EditMesh::load(&path).unwrap();
        assert_eq!(back.materials.len(), 2);
        assert_eq!(back.materials[1].texture, "textures/brick.png");
        assert_eq!(back.materials[1].color, [1.0, 0.0, 0.0]);
        std::fs::remove_dir_all(dir).ok();
    }
}
