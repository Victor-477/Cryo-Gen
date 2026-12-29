//! FBX models (binary and text, 6.x and 7.x) through the ufbx library: meshes with their
//! materials and textures, skeletons with skin weights, morphs, and every animation take.
//!
//! The file is converted to the engine's space when loaded (Y up, right-handed, metres), so a
//! model from Blender, Maya, 3ds Max or Mixamo comes in standing up and at its real size.

use crate::assets::{carry_whole, finish_map, morph_named, FinishPart, Material, Part, SubMesh, TextureData};
use crate::morph::{self, Morph, Stage};
use crate::skel::{Channel, SkClip, Skeleton, Skin, Target};
use glam::{Mat4, Quat, Vec2, Vec3};
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::Arc;

fn v3(v: ufbx::Vec3) -> Vec3 {
    Vec3::new(v.x as f32, v.y as f32, v.z as f32)
}

fn quat(q: ufbx::Quat) -> Quat {
    Quat::from_xyzw(q.x as f32, q.y as f32, q.z as f32, q.w as f32).normalize()
}

fn mat(m: &ufbx::Matrix) -> Mat4 {
    Mat4::from_cols_array(&[
        m.m00 as f32, m.m10 as f32, m.m20 as f32, 0.0,
        m.m01 as f32, m.m11 as f32, m.m21 as f32, 0.0,
        m.m02 as f32, m.m12 as f32, m.m22 as f32, 0.0,
        m.m03 as f32, m.m13 as f32, m.m23 as f32, 1.0,
    ])
}

fn read(path: &Path) -> Result<ufbx::SceneRoot, String> {
    let opts = ufbx::LoadOpts {
        target_axes: ufbx::CoordinateAxes::right_handed_y_up(),
        target_unit_meters: 1.0,
        space_conversion: ufbx::SpaceConversion::AdjustTransforms,
        // of files where Z points the other way, everything is turned around, and not only the nodes at
        // the top: a mirror there would leave the faces inside out
        handedness_conversion_axis: ufbx::MirrorAxis::X,
        // some programs write bones that do not take the scale of the one above them: here every bone does,
        // and the ones below are scaled back
        inherit_mode_handling: ufbx::InheritModeHandling::Compensate,
        generate_missing_normals: true,
        load_external_files: true,
        ignore_missing_external_files: true,
        clean_skin_weights: true,
        // files made by Blender carry roughness and metal in fields of the old format
        use_blender_pbr_material: true,
        ..Default::default()
    };
    let name = path.to_str().ok_or_else(|| tr!("invalid file name", "nome de arquivo inválido"))?;
    ufbx::load_file(name, opts).map_err(|e| tr!("invalid FBX ({})", "FBX inválido ({})", e.description.as_ref() as &str))
}

/// The meshes to show, each with its node. (Hidden helper objects, like collision proxies and the widgets
/// of rigs, stay out.)
fn shown(scene: &ufbx::Scene) -> Vec<(&ufbx::Node, &ufbx::Mesh)> {
    scene.nodes.iter().filter(|n| n.visible || n.parent.is_none()).filter_map(|n| Some((&**n, &**n.mesh.as_ref()?))).collect()
}

/// What moves in a file.
struct Movers {
    skeleton: Skeleton,
    /// Which morph each channel of the file is.
    channels: HashMap<u32, usize>,
    /// The skin of each of the meshes to show.
    skins: Vec<Option<usize>>,
}

fn movers_of(scene: &ufbx::Scene, path: &Path) -> Movers {
    let shown = shown(scene);
    let mut morphs: Vec<Morph> = vec![];
    let mut channels: HashMap<u32, usize> = HashMap::new();
    for (_, mesh) in &shown {
        name_morphs(mesh, &mut morphs, &mut channels);
    }
    let mut skeleton = skeleton_of(scene, &clip_name(path), &channels);
    skeleton.morphs = morphs;
    let mut skins: Vec<Option<usize>> = vec![];
    for (_, mesh) in &shown {
        skins.push(mesh.skin_deformers.first().map(|s| {
            let joints = s.clusters.iter().map(|c| c.bone_node.as_ref().map(|b| b.element.typed_id as usize).unwrap_or(0)).collect();
            let inverse_bind = s.clusters.iter().map(|c| mat(&c.geometry_to_bone)).collect();
            skeleton.skins.push(Skin { joints, inverse_bind });
            skeleton.skins.len() - 1
        }));
    }
    Movers { skeleton, channels, skins }
}

/// What moves in a file, for the ones that take clips from it.
pub fn movers(path: &Path) -> Result<Skeleton, String> {
    let scene = read(path)?;
    Ok(movers_of(&scene, path).skeleton)
}

/// Whether a file has clips and no meshes.
pub fn is_bare(path: &Path) -> bool {
    glance(path).is_some_and(|scene| shown(&scene).is_empty() && !scene.anim_stacks.is_empty())
}

/// What there is in a file, without its contents.
fn glance(path: &Path) -> Option<ufbx::SceneRoot> {
    let opts = ufbx::LoadOpts { ignore_geometry: true, ignore_animation: true, ignore_embedded: true, ..Default::default() };
    ufbx::load_file(path.to_str()?, opts).ok()
}

/// Loads the sub-meshes, and what moves in the model. `notes`: what went wrong with a part of it.
pub fn load(path: &Path, notes: &mut Vec<String>) -> Result<(Vec<SubMesh>, Option<Skeleton>), String> {
    let scene = read(path)?;
    let dir = path.parent().unwrap_or(Path::new(".")).to_path_buf();
    let shown = shown(&scene);
    if shown.is_empty() {
        return Err(tr!(
            "the FBX file has no meshes, only animation: give its clips to a character (Mesh > + Clips… in the Inspector)",
            "o arquivo FBX não tem malhas, só animação: dê os clipes dele a um personagem (Malha > + Clipes… no Inspetor)"
        ));
    }

    let Movers { mut skeleton, channels, skins } = movers_of(&scene, path);
    crate::clips::add_to(&mut skeleton, path, notes);
    let on_nodes = shown.iter().zip(&skins).filter(|(_, skin)| skin.is_none());
    let whole = carry_whole(&mut skeleton, on_nodes.map(|((node, _), _)| (node.element.typed_id as usize, mat(&node.geometry_to_node))).collect());
    let rest = skeleton.skin_matrices(&skeleton.globals(&skeleton.rest));

    let mut textures = TextureCache { dir, loaded: HashMap::new() };
    let mut looks: HashMap<Option<u32>, Material> = HashMap::new();
    let mut subs = vec![];
    for ((node, mesh), skin) in shown.into_iter().zip(skins) {
        for (index, mut part) in parts_of(mesh, skin, &channels) {
            if skin.is_none() {
                part.place(&mat(&node.geometry_to_world), whole.get(&(node.element.typed_id as usize)));
            }
            let material = node.materials.get(index).or_else(|| mesh.materials.get(index)).map(|m| &**m);
            let look = looks.entry(material.map(|m| m.element.element_id)).or_insert_with(|| material_of(material, &mut textures));
            subs.push(part.done(&rest, look.clone()));
        }
    }
    Ok((subs, Some(skeleton)))
}

/// The name of a clip that has none of its own.
fn clip_name(path: &Path) -> String {
    path.file_stem().and_then(|s| s.to_str()).unwrap_or("Animation").to_string()
}

/// Puts the morphs of a mesh in the list. `channels`: which one each of the channels of the file is.
fn name_morphs(mesh: &ufbx::Mesh, all: &mut Vec<Morph>, channels: &mut HashMap<u32, usize>) {
    let mut own = vec![];
    for deformer in mesh.blend_deformers.iter() {
        let family = deformer.element.name.as_ref() as &str;
        for (i, channel) in deformer.channels.iter().enumerate() {
            let id = channel.element.element_id;
            if let Some(known) = channels.get(&id) {
                own.push(*known);
                continue;
            }
            // (Maya puts the name of the whole set before the one of each: "face.smile")
            let name = (channel.element.name.as_ref() as &str).trim();
            let name = name.strip_prefix(family).and_then(|n| n.strip_prefix('.')).unwrap_or(name);
            let name = if name.is_empty() { format!("Morph {}", i + 1) } else { name.to_string() };
            let morph = morph_named(all, name, &own);
            all[morph].rest = channel.weight as f32;
            channels.insert(id, morph);
            own.push(morph);
        }
    }
}

/// The parts of a mesh, each with the number of its material.
fn parts_of(mesh: &ufbx::Mesh, skin: Option<usize>, channels: &HashMap<u32, usize>) -> Vec<(usize, Part)> {
    let deformer = mesh.skin_deformers.first();
    // the corners of the whole mesh: in the same place, another normal or another place in the picture
    // make another corner
    let mut all = Part::default();
    let mut points: Vec<u32> = vec![];
    let mut known: HashMap<(u32, u32, u32), u32> = HashMap::new();
    let mut parts: Vec<(usize, Vec<u32>)> = vec![];
    let mut tri = vec![0u32; mesh.max_face_triangles * 3];
    for part in mesh.material_parts.iter().filter(|p| p.num_triangles > 0) {
        let first = all.indices.len();
        for &face in part.face_indices.iter() {
            let n = ufbx::triangulate_face(&mut tri, mesh, mesh.faces[face as usize]) as usize;
            for c in tri[..n * 3].iter().map(|c| *c as usize) {
                let index = |exists: bool, all: &[u32]| if exists { all[c] } else { u32::MAX };
                let point = mesh.vertex_indices[c];
                let key = (point, index(mesh.vertex_normal.exists, &mesh.vertex_normal.indices), index(mesh.vertex_uv.exists, &mesh.vertex_uv.indices));
                all.indices.push(*known.entry(key).or_insert_with(|| {
                    all.places.push(v3(mesh.vertex_position[c]));
                    all.normals.push(if mesh.vertex_normal.exists { v3(mesh.vertex_normal[c]).normalize_or_zero() } else { Vec3::Y });
                    let uv = if mesh.vertex_uv.exists { mesh.vertex_uv[c] } else { ufbx::Vec2 { x: 0.0, y: 1.0 } };
                    all.uvs.push(Vec2::new(uv.x as f32, 1.0 - uv.y as f32));
                    points.push(point);
                    points.len() as u32 - 1
                }));
            }
        }
        parts.push((part.index as usize, all.indices[first..].to_vec()));
    }

    // each part keeps the corners that it uses
    let mut out: Vec<(usize, Part, Vec<usize>)> = vec![];
    for (material, mut indices) in parts {
        let mut now = vec![u32::MAX; points.len()];
        let mut used: Vec<usize> = vec![];
        for i in &mut indices {
            let old = *i as usize;
            if now[old] == u32::MAX {
                now[old] = used.len() as u32;
                used.push(old);
            }
            *i = now[old];
        }
        let held = skin.zip(deformer).map(|(skin, d)| {
            let (joints, weights) = used.iter().map(|i| weights_of(d, points[*i] as usize)).unzip();
            (skin, joints, weights)
        });
        let part = Part {
            places: used.iter().map(|i| all.places[*i]).collect(),
            normals: used.iter().map(|i| all.normals[*i]).collect(),
            uvs: used.iter().map(|i| all.uvs[*i]).collect(),
            indices,
            bends: vec![],
            held,
        };
        out.push((material, part, used));
    }
    for channel in mesh.blend_deformers.iter().flat_map(|d| d.channels.iter()) {
        let Some(morph) = channels.get(&channel.element.element_id) else { continue };
        let mut stages: Vec<(f32, &ufbx::BlendShape)> = channel.keyframes.iter().map(|k| (k.target_weight as f32, &*k.shape)).collect();
        stages.retain(|s| s.0 > 1e-4);
        stages.dedup_by(|b, a| b.0 - a.0 < 1e-4);
        let weights: Vec<f32> = stages.iter().map(|s| s.0).collect();
        let mut before = vec![[Vec3::ZERO; 2]; points.len()];
        for (stage, (_, shape)) in Stage::at(&weights).into_iter().zip(stages) {
            let moves = moves_of(shape, &all, &points);
            for (_, part, used) in &mut out {
                part.bend(*morph, stage, used.iter().map(|i| [0, 1].map(|k| moves[*i][k] - before[*i][k])).collect());
            }
            before = moves;
        }
    }
    out.into_iter().map(|(material, part, _)| (material, part)).collect()
}

/// What a shape does to each corner of a mesh. `points`: the point of the mesh where each corner is.
fn moves_of(shape: &ufbx::BlendShape, mesh: &Part, points: &[u32]) -> Vec<[Vec3; 2]> {
    let mut of_points: HashMap<u32, [Vec3; 2]> = HashMap::new();
    for (i, (point, to)) in shape.offset_vertices.iter().zip(shape.position_offsets.iter()).enumerate() {
        let much = shape.offset_weights.get(i).map_or(1.0, |w| *w as f32);
        let turned = shape.normal_offsets.get(i).map_or(Vec3::ZERO, |n| v3(*n));
        of_points.insert(*point, [v3(*to) * much, turned * much]);
    }
    let mut moves: Vec<[Vec3; 2]> = points.iter().map(|p| of_points.get(p).copied().unwrap_or_default()).collect();
    // (Blender writes nothing but zeros for the normals)
    if of_points.values().all(|m| m[1].length() < 1e-6) {
        morph::turn_normals(&mesh.places, &mesh.normals, &mesh.indices, &mut moves);
    }
    moves
}

/// Up to four strongest joints of a vertex, weights adding up to 1.
fn weights_of(skin: &ufbx::SkinDeformer, vertex: usize) -> ([u16; 4], [f32; 4]) {
    let mut j = [0u16; 4];
    let mut w = [0f32; 4];
    let Some(v) = skin.vertices.get(vertex) else { return (j, w) };
    let mut list: Vec<(u32, f32)> = (0..v.num_weights as usize)
        .filter_map(|k| skin.weights.get(v.weight_begin as usize + k))
        .map(|sw| (sw.cluster_index, sw.weight as f32))
        .collect();
    list.sort_by(|a, b| b.1.total_cmp(&a.1));
    let total: f32 = list.iter().take(4).map(|x| x.1).sum();
    for (k, (c, wt)) in list.into_iter().take(4).enumerate() {
        j[k] = c as u16;
        w[k] = if total > 0.0 { wt / total } else { 0.0 };
    }
    (j, w)
}

/// Picture files an FBX points at (not embedded), as written in it, for copying with it.
pub fn texture_files(path: &Path) -> Vec<String> {
    let Some(scene) = glance(path) else { return vec![] };
    let mut out: Vec<String> = scene
        .textures
        .iter()
        .map(|t| (t.relative_filename.as_ref() as &str).replace('\\', "/"))
        .filter(|f| !f.is_empty())
        .collect();
    out.sort();
    out.dedup();
    out
}

/// Every node of the file as a joint (most are bones), and every animation take as a clip. `morphs`:
/// which morph each channel of the file is.
fn skeleton_of(scene: &ufbx::Scene, stem: &str, morphs: &HashMap<u32, usize>) -> Skeleton {
    let count = scene.nodes.len();
    let mut names = vec![String::new(); count];
    let mut rest = vec![(Vec3::ZERO, Quat::IDENTITY, Vec3::ONE); count];
    let mut parents = vec![None; count];
    for node in scene.nodes.iter() {
        let i = node.element.typed_id as usize;
        if i >= count {
            continue;
        }
        names[i] = (node.element.name.as_ref() as &str).to_string();
        let t = &node.local_transform;
        rest[i] = (v3(t.translation), quat(t.rotation), v3(t.scale));
        parents[i] = node.parent.as_ref().map(|p| p.element.typed_id as usize).filter(|p| *p < count);
    }
    let mut order = vec![];
    let mut placed = vec![false; count];
    for _ in 0..count {
        let before = order.len();
        for i in 0..count {
            if !placed[i] && parents[i].map(|p| placed[p]).unwrap_or(true) {
                placed[i] = true;
                order.push(i);
            }
        }
        if order.len() == before {
            break;
        }
    }

    let mut clips = vec![];
    let stacks = scene.anim_stacks.len();
    for (n, stack) in scene.anim_stacks.iter().enumerate() {
        let opts = ufbx::BakeOpts {
            trim_start_time: true,
            resample_rate: 30.0,
            key_reduction_enabled: true,
            ..Default::default()
        };
        let Ok(baked) = ufbx::bake_anim(scene, &stack.anim, opts) else { continue };
        let mut channels = vec![];
        for bn in baked.nodes.iter() {
            let node = bn.typed_id as usize;
            if node >= count {
                continue;
            }
            let mut push = |target: Target, times: Vec<f32>, values: Vec<[f32; 4]>| {
                if !times.is_empty() && times.len() == values.len() && times.iter().all(|t| t.is_finite()) {
                    channels.push(Channel { node, target, times, values, step: false });
                }
            };
            push(
                Target::Translation,
                bn.translation_keys.iter().map(|k| k.time as f32).collect(),
                bn.translation_keys.iter().map(|k| { let v = v3(k.value); [v.x, v.y, v.z, 0.0] }).collect(),
            );
            push(
                Target::Rotation,
                bn.rotation_keys.iter().map(|k| k.time as f32).collect(),
                bn.rotation_keys.iter().map(|k| quat(k.value).to_array()).collect(),
            );
            push(
                Target::Scale,
                bn.scale_keys.iter().map(|k| k.time as f32).collect(),
                bn.scale_keys.iter().map(|k| { let v = v3(k.value); [v.x, v.y, v.z, 0.0] }).collect(),
            );
        }
        for element in baked.elements.iter() {
            let Some(morph) = morphs.get(&element.element_id) else { continue };
            for prop in element.props.iter().filter(|p| p.name.as_ref() as &str == "DeformPercent") {
                let times: Vec<f32> = prop.keys.iter().map(|k| k.time as f32).collect();
                let values = prop.keys.iter().map(|k| [k.value.x as f32 / 100.0, 0.0, 0.0, 0.0]).collect();
                if !times.is_empty() && times.iter().all(|t| t.is_finite()) {
                    channels.push(Channel { node: *morph, target: Target::Morph, times, values, step: false });
                }
            }
        }
        if channels.is_empty() {
            continue;
        }
        let raw = (stack.element.name.as_ref() as &str).trim();
        let raw = raw.strip_prefix("AnimStack::").unwrap_or(raw);
        // Mixamo and many exporters name every take the same: use the file name then
        let generic = raw.is_empty() || raw == "mixamo.com" || raw.starts_with("Take 0") || raw == "Scene";
        let name = if generic && stacks == 1 {
            stem.to_string()
        } else if raw.is_empty() {
            format!("Animation {}", n + 1)
        } else {
            raw.to_string()
        };
        let duration = (baked.playback_duration as f32).max(channels.iter().filter_map(|c| c.times.last().copied()).fold(0.0, f32::max));
        clips.push(SkClip { name, duration, channels, file: None });
    }
    Skeleton { names, rest, parents, order, clips, ..Default::default() }
}

struct TextureCache {
    dir: PathBuf,
    loaded: HashMap<String, Option<Arc<TextureData>>>,
}

impl TextureCache {
    /// The picture of a texture: embedded in the file, or next to it (also tried: by its
    /// bare name beside the model and in a `textures` folder, as exporters store odd paths).
    fn get(&mut self, tex: &ufbx::Texture) -> Option<Arc<TextureData>> {
        let key = format!("{}|{}", tex.element.element_id, tex.filename.as_ref() as &str);
        if let Some(t) = self.loaded.get(&key) {
            return t.clone();
        }
        let content: &[u8] = &tex.content;
        let loaded = if !content.is_empty() {
            image::load_from_memory(content).ok().map(|img| {
                let rgba = crate::assets::enlarge_small(img.to_rgba8());
                Arc::new(TextureData::new(rgba.width(), rgba.height(), rgba.into_raw()))
            })
        } else {
            let rel = (tex.relative_filename.as_ref() as &str).replace('\\', "/");
            let abs = (tex.absolute_filename.as_ref() as &str).replace('\\', "/");
            let file = (tex.filename.as_ref() as &str).replace('\\', "/");
            let bare = Path::new(&file).file_name().map(|f| f.to_string_lossy().to_string()).unwrap_or_default();
            let tries = [
                self.dir.join(&rel),
                PathBuf::from(&abs),
                self.dir.join(&bare),
                self.dir.join("textures").join(&bare),
                self.dir.join("..").join("textures").join(&bare),
            ];
            tries
                .iter()
                .filter(|p| !p.as_os_str().is_empty() && p.is_file())
                .find_map(|p| crate::assets::load_texture(p).ok())
                .map(Arc::new)
        };
        self.loaded.insert(key, loaded.clone());
        loaded
    }
}

fn material_of(m: Option<&ufbx::Material>, textures: &mut TextureCache) -> Material {
    let mut look = Material { color: [0.8; 3], rough: 0.7, ..Default::default() };
    let Some(m) = m else { return look };
    let rgb = |map: &ufbx::MaterialMap| [map.value_vec4.x, map.value_vec4.y, map.value_vec4.z].map(|c| c as f32);
    let number = |map: &ufbx::MaterialMap| map.value_vec4.x as f32;
    let factor = |map: &ufbx::MaterialMap| if map.has_value { number(map) } else { 1.0 };
    let mut picture = |maps: &[&ufbx::MaterialMap]| maps.iter().find_map(|map| map.texture.as_ref()).and_then(|t| textures.get(t));

    if m.pbr.base_color.has_value {
        look.color = rgb(&m.pbr.base_color).map(|c| c * factor(&m.pbr.base_factor));
    } else if m.fbx.diffuse_color.has_value {
        look.color = rgb(&m.fbx.diffuse_color);
    }
    look.texture = picture(&[&m.pbr.base_color, &m.fbx.diffuse_color]);
    if look.texture.is_some() && look.color.iter().all(|c| *c < 0.05) {
        // some exporters write black next to a texture: the texture alone is meant
        look.color = [1.0; 3];
    }
    look.normal = picture(&[&m.pbr.normal_map, &m.fbx.normal_map]);

    if m.pbr.roughness.has_value {
        look.rough = number(&m.pbr.roughness).clamp(0.02, 1.0);
    } else if m.fbx.specular_exponent.has_value {
        // Phong shininess to roughness
        look.rough = (2.0 / (number(&m.fbx.specular_exponent) + 2.0)).sqrt().clamp(0.05, 1.0);
    }
    if m.pbr.metalness.has_value {
        look.metal = number(&m.pbr.metalness).clamp(0.0, 1.0);
    }
    // in this format a picture takes the place of the number. Grey pictures are the same in any
    // channel; these are the channels of the packed ones
    let occlusion = picture(&[&m.pbr.ambient_occlusion]).map(|p| FinishPart::new(p, 0));
    let rough = picture(&[&m.pbr.roughness]).map(|p| FinishPart::new(p, 1));
    let gloss = picture(&[&m.pbr.glossiness]).map(|p| FinishPart { inverted: true, ..FinishPart::new(p, 1) });
    let rough = rough.or(gloss);
    let metal = picture(&[&m.pbr.metalness]).map(|p| FinishPart::new(p, 2));
    if rough.is_some() {
        look.rough = 1.0;
    }
    if metal.is_some() {
        look.metal = 1.0;
    }
    look.finish = finish_map([occlusion, rough, metal]);

    let strength = factor(&m.pbr.emission_factor);
    if strength > 0.0 {
        look.glow = picture(&[&m.pbr.emission_color, &m.fbx.emission_color]);
        let color = if m.pbr.emission_color.has_value { rgb(&m.pbr.emission_color) } else { [0.0; 3] };
        look.emissive = if look.glow.is_some() { [strength; 3] } else { color.map(|c| c * strength) };
    }
    if m.pbr.opacity.has_value {
        look.opacity = number(&m.pbr.opacity).clamp(0.0, 1.0);
    }
    look
}

#[cfg(test)]
pub mod tests {
    use super::*;

    /// A text FBX written by hand: a bar two metres tall made of two boxes, a "Root" bone at
    /// the bottom and a "Tip" bone one metre up, the top box weighted to the tip, and a take
    /// "Wave" that bends the tip 90 degrees around Z in one second.
    pub fn bar_fbx() -> String {
        let s = 0.1;
        let mut verts = vec![];
        for y in [0.0, 1.0, 2.0] {
            for (x, z) in [(-s, -s), (s, -s), (s, s), (-s, s)] {
                verts.extend_from_slice(&[x, y, z]);
            }
        }
        // sides of the two boxes (quads), ring r at height r
        let mut polys = vec![];
        for r in 0..2 {
            for k in 0..4 {
                let a = r * 4 + k;
                let b = r * 4 + (k + 1) % 4;
                polys.extend_from_slice(&[a, b, b + 4, -(a as i64 + 4) - 1]);
            }
        }
        let polys: Vec<String> = polys.iter().map(|v| v.to_string()).collect();
        let verts: Vec<String> = verts.iter().map(|v: &f64| format!("{v}")).collect();
        let tip: Vec<i32> = (8..12).collect();
        let root: Vec<i32> = (0..8).collect();
        let ident = "1,0,0,0,0,1,0,0,0,0,1,0,0,0,0,1";
        let up1 = "1,0,0,0,0,1,0,0,0,0,1,0,0,1,0,1";
        // as exporters write it: mesh to bone at bind time (the inverse of the bone's place)
        let down1 = "1,0,0,0,0,1,0,0,0,0,1,0,0,-1,0,1";
        let list = |v: &[i32]| v.iter().map(|x| x.to_string()).collect::<Vec<_>>().join(",");
        let ones = |n: usize| vec!["1"; n].join(",");
        let sec = 46186158000i64;
        format!(
            r#"; FBX 7.4.0 project file
FBXHeaderExtension:  {{
	FBXHeaderVersion: 1003
	FBXVersion: 7400
}}
GlobalSettings:  {{
	Version: 1000
	Properties70:  {{
		P: "UpAxis", "int", "Integer", "",1
		P: "UpAxisSign", "int", "Integer", "",1
		P: "FrontAxis", "int", "Integer", "",2
		P: "FrontAxisSign", "int", "Integer", "",1
		P: "CoordAxis", "int", "Integer", "",0
		P: "CoordAxisSign", "int", "Integer", "",1
		P: "UnitScaleFactor", "double", "Number", "",100
	}}
}}
Objects:  {{
	Geometry: 1000, "Geometry::Bar", "Mesh" {{
		Vertices: *{nv} {{
			a: {verts}
		}}
		PolygonVertexIndex: *{np} {{
			a: {polys}
		}}
		GeometryVersion: 124
	}}
	Model: 2000, "Model::Bar", "Mesh" {{
		Version: 232
	}}
	Model: 3000, "Model::Root", "LimbNode" {{
		Version: 232
	}}
	Model: 3001, "Model::Tip", "LimbNode" {{
		Version: 232
		Properties70:  {{
			P: "Lcl Translation", "Lcl Translation", "", "A",0,1,0
		}}
	}}
	NodeAttribute: 4000, "NodeAttribute::Root", "LimbNode" {{
		TypeFlags: "Skeleton"
	}}
	NodeAttribute: 4001, "NodeAttribute::Tip", "LimbNode" {{
		TypeFlags: "Skeleton"
	}}
	Material: 7000, "Material::Red", "" {{
		Version: 102
		ShadingModel: "phong"
		Properties70:  {{
			P: "DiffuseColor", "Color", "", "A",0.8,0.1,0.1
		}}
	}}
	Deformer: 5000, "Deformer::Skin", "Skin" {{
		Version: 101
	}}
	Deformer: 5001, "SubDeformer::Root", "Cluster" {{
		Version: 100
		Indexes: *8 {{
			a: {root}
		}}
		Weights: *8 {{
			a: {w8}
		}}
		Transform: *16 {{
			a: {ident}
		}}
		TransformLink: *16 {{
			a: {ident}
		}}
	}}
	Deformer: 5002, "SubDeformer::Tip", "Cluster" {{
		Version: 100
		Indexes: *4 {{
			a: {tip}
		}}
		Weights: *4 {{
			a: {w4}
		}}
		Transform: *16 {{
			a: {down1}
		}}
		TransformLink: *16 {{
			a: {up1}
		}}
	}}
	AnimationStack: 6000, "AnimStack::Wave", "" {{
		Properties70:  {{
			P: "LocalStop", "KTime", "Time", "",{sec}
		}}
	}}
	AnimationLayer: 6001, "AnimLayer::Base", "" {{
	}}
	AnimationCurveNode: 6002, "AnimCurveNode::R", "" {{
		Properties70:  {{
			P: "d|X", "Number", "", "A",0
			P: "d|Y", "Number", "", "A",0
			P: "d|Z", "Number", "", "A",0
		}}
	}}
	AnimationCurve: 6003, "AnimCurve::", "" {{
		Default: 0
		KeyVer: 4009
		KeyTime: *2 {{
			a: 0,{sec}
		}}
		KeyValueFloat: *2 {{
			a: 0,90
		}}
		KeyAttrFlags: *1 {{
			a: 260
		}}
		KeyAttrDataFloat: *4 {{
			a: 0,0,0,0
		}}
		KeyAttrRefCount: *1 {{
			a: 2
		}}
	}}
}}
Connections:  {{
	C: "OO",2000,0
	C: "OO",1000,2000
	C: "OO",7000,2000
	C: "OO",3000,0
	C: "OO",3001,3000
	C: "OO",4000,3000
	C: "OO",4001,3001
	C: "OO",5000,1000
	C: "OO",5001,5000
	C: "OO",5002,5000
	C: "OO",3000,5001
	C: "OO",3001,5002
	C: "OO",6001,6000
	C: "OO",6002,6001
	C: "OP",6002,3001, "Lcl Rotation"
	C: "OP",6003,6002, "d|Z"
}}
"#,
            nv = verts.len(),
            verts = verts.join(","),
            np = polys.len(),
            polys = polys.join(","),
            root = list(&root),
            tip = list(&tip),
            w8 = ones(8),
            w4 = ones(4),
        )
    }

    /// The bones of the bar and the take, as a program writes them "without skin".
    pub fn bare_fbx() -> String {
        let text = bar_fbx();
        let cut = |text: &str, from: &str, to: &str| {
            let (before, rest) = text.split_once(from).unwrap();
            format!("{before}{to}{}", rest.split_once(to).unwrap().1)
        };
        let text = cut(&cut(&text, "\tGeometry: 1000", "\tModel: 3000"), "\tMaterial: 7000", "\tAnimationStack: 6000");
        text.lines().filter(|l| !["1000", "2000", "5000", "5001", "5002"].iter().any(|id| l.contains("C: \"OO\"") && l.contains(id))).map(|l| format!("{l}\n")).collect()
    }

    #[test]
    fn a_file_with_nothing_but_clips() {
        let dir = std::env::temp_dir().join(format!("cryo_fbx_bare_{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let (bare, whole) = (dir.join("Bend.fbx"), dir.join("Bar.fbx"));
        std::fs::write(&bare, bare_fbx()).unwrap();
        std::fs::write(&whole, bar_fbx()).unwrap();
        assert!(is_bare(&bare) && !is_bare(&whole) && !is_bare(&dir.join("no.fbx")));
        let e = crate::assets::load_model(&bare).err().unwrap();
        assert!(e.contains("Clips…") || e.contains("Clipes…"), "it says what the file is for: {e}");
        let sk = movers(&bare).unwrap();
        assert_eq!((sk.clips.len(), sk.clips[0].name.as_str(), sk.skins.len()), (1, "Wave", 0));
        assert!(sk.node("Root").is_some() && sk.node("Tip").is_some());
        let sk = movers(&whole).unwrap();
        assert_eq!((sk.clips.len(), sk.skins[0].joints.len()), (1, 2));
        std::fs::remove_dir_all(&dir).ok();
    }

    #[test]
    fn bones_that_do_not_take_the_scale_of_the_one_above() {
        // as some programs write them: each bone at a hundredth, and what is between them in centimetres
        let model = |id: usize, at: &str| {
            format!(
                "Model: {id}, \"Model::{}\", \"LimbNode\" {{\n\t\tVersion: 232\n\t\tProperties70:  {{\n\t\t\tP: \"InheritType\", \"enum\", \"\", \"\",2\n\
                 \t\t\tP: \"Lcl Translation\", \"Lcl Translation\", \"\", \"A\",{at}\n\t\t\tP: \"Lcl Scaling\", \"Lcl Scaling\", \"\", \"A\",0.01,0.01,0.01\n\t\t}}\n\t}}\n\t",
                if id == 3000 { "Root" } else { "Tip" }
            )
        };
        let text = bar_fbx();
        let (before, rest) = text.split_once("Model: 3000").unwrap();
        let (_, after) = rest.split_once("NodeAttribute: 4000").unwrap();
        let text = format!("{before}{}{}NodeAttribute: 4000{after}", model(3000, "0,0,0"), model(3001, "0,100,0"));
        let (before, clusters) = text.split_once("Deformer: 5001").unwrap();
        let scaled = |at: &str, scale: &str| format!("a: {scale},0,0,0,0,{scale},0,0,0,0,{scale},0,{at},1");
        let clusters = clusters
            .replacen("a: 1,0,0,0,0,1,0,0,0,0,1,0,0,0,0,1", &scaled("0,0,0", "100"), 1)
            .replacen("a: 1,0,0,0,0,1,0,0,0,0,1,0,0,0,0,1", &scaled("0,0,0", "0.01"), 1)
            .replacen("a: 1,0,0,0,0,1,0,0,0,0,1,0,0,-1,0,1", &scaled("0,-100,0", "100"), 1)
            .replacen("a: 1,0,0,0,0,1,0,0,0,0,1,0,0,1,0,1", &scaled("0,1,0", "0.01"), 1);
        let model = Arc::new(read_text("inherit", &format!("{before}Deformer: 5001{clusters}")));
        assert!((model.half.y - 1.0).abs() < 0.01, "two metres tall: {:?}", model.half);
        let sk = model.skeleton.as_ref().unwrap();
        let tip = sk.globals(&sk.rest)[sk.node("Tip").unwrap()];
        assert!(tip.w_axis.truncate().distance(Vec3::Y) < 0.01 && (tip.x_axis.length() - 0.01).abs() < 1e-4, "{tip}");
        let bent = posed(&model, "Wave", 1.0, &[]);
        assert!(bent.iter().any(|p| p.distance(Vec3::new(-1.0, 1.1, 0.1)) < 0.02), "{bent:?}");
    }

    #[test]
    fn an_fbx_keeps_the_maps_of_its_materials() {
        let dir = std::env::temp_dir().join(format!("cryo_fbx_maps_{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let maps = [("base", "base_color_map", 200u8), ("gloss", "roughness_map", 55), ("metal", "metalness_map", 180), ("glow", "emit_color_map", 90)];
        let (mut objects, mut links) = (String::new(), String::new());
        for (i, (name, property, grey)) in maps.iter().enumerate() {
            image::RgbImage::from_pixel(2, 2, image::Rgb([*grey; 3])).save(dir.join(format!("{name}.png"))).unwrap();
            let id = 8000 + i;
            objects += &format!("\tTexture: {id}, \"Texture::{name}\", \"\" {{\n\t\tFileName: \"C:/x/{name}.png\"\n\t\tRelativeFilename: \"{name}.png\"\n\t}}\n");
            links += &format!("\tC: \"OP\",{id},7000, \"3dsMax|Parameters|{property}\"\n");
        }
        // a Physical Material of 3ds Max, with gloss in the place of roughness
        let fields = "P: \"3dsMax|ClassIDa\", \"int\", \"Integer\", \"\",1030429932\n\
                      P: \"3dsMax|ClassIDb\", \"int\", \"Integer\", \"\",-559038463\n\
                      P: \"3dsMax|Parameters|roughness_inv\", \"Bool\", \"\", \"A\",1\n\
                      P: \"3dsMax|Parameters|emission\", \"Float\", \"\", \"A\",2\n";
        let text = bar_fbx()
            .replace("\tMaterial: 7000", &format!("{objects}\tMaterial: 7000"))
            .replace("ShadingModel: \"phong\"", "ShadingModel: \"unknown\"")
            .replace("P: \"DiffuseColor\"", &format!("{fields}P: \"DiffuseColor\""))
            .replace("Connections:  {\n", &format!("Connections:  {{\n{links}"));
        let file = dir.join("Bar.fbx");
        std::fs::write(&file, text).unwrap();
        let model = crate::assets::load_model(&file).unwrap();
        let look = &model.subs[0].material;
        let pixel = |t: &Option<Arc<TextureData>>| t.as_ref().map(|t| [t.rgba[0], t.rgba[1], t.rgba[2]]);
        assert_eq!(pixel(&look.texture), Some([200; 3]));
        assert_eq!(pixel(&look.finish), Some([255, 200, 180]), "roughness is the opposite of gloss");
        assert_eq!((look.rough, look.metal), (1.0, 1.0), "the pictures take the place of the numbers");
        assert_eq!((pixel(&look.glow), look.emissive), (Some([90; 3]), [2.0; 3]));
        std::fs::remove_dir_all(&dir).ok();
    }

    /// The bar with a morph "Bulge" that takes the four corners at the top a metre away along X, half of
    /// it already half way, and a take "Swell" that goes from nothing to all of it. As Maya writes it.
    fn morphing_bar() -> String {
        let shape = |id: usize, name: &str, x: f32, points: &str| {
            let to = vec![format!("{x},0,0"); 4].join(",");
            format!(
                "\tGeometry: {id}, \"Geometry::{name}\", \"Shape\" {{\n\t\tVersion: 100\n\t\tIndexes: *4 {{\n\t\t\ta: {points}\n\t\t}}\n\
                 \t\tVertices: *12 {{\n\t\t\ta: {to}\n\t\t}}\n\t}}\n"
            )
        };
        let sec = 46186158000i64;
        let objects = shape(8000, "Half", 0.1, "8,9,10,11")
            + &shape(8001, "Whole", 1.0, "8,9,10,11")
            + &format!(
                "\tDeformer: 8002, \"Deformer::face\", \"BlendShape\" {{\n\t\tVersion: 100\n\t}}\n\
                 \tDeformer: 8003, \"SubDeformer::face.Bulge\", \"BlendShapeChannel\" {{\n\t\tVersion: 100\n\t\tDeformPercent: 0\n\
                 \t\tFullWeights: *2 {{\n\t\t\ta: 50,100\n\t\t}}\n\t\tProperties70:  {{\n\t\t\tP: \"DeformPercent\", \"Number\", \"\", \"A\",25\n\t\t}}\n\t}}\n\
                 \tAnimationStack: 8010, \"AnimStack::Swell\", \"\" {{\n\t\tProperties70:  {{\n\t\t\tP: \"LocalStop\", \"KTime\", \"Time\", \"\",{sec}\n\t\t}}\n\t}}\n\
                 \tAnimationLayer: 8011, \"AnimLayer::Base\", \"\" {{\n\t}}\n\
                 \tAnimationCurveNode: 8012, \"AnimCurveNode::DeformPercent\", \"\" {{\n\t\tProperties70:  {{\n\t\t\tP: \"d|DeformPercent\", \"Number\", \"\", \"A\",0\n\t\t}}\n\t}}\n\
                 \tAnimationCurve: 8013, \"AnimCurve::\", \"\" {{\n\t\tDefault: 0\n\t\tKeyVer: 4009\n\t\tKeyTime: *2 {{\n\t\t\ta: 0,{sec}\n\t\t}}\n\
                 \t\tKeyValueFloat: *2 {{\n\t\t\ta: 0,100\n\t\t}}\n\t\tKeyAttrFlags: *1 {{\n\t\t\ta: 260\n\t\t}}\n\
                 \t\tKeyAttrDataFloat: *4 {{\n\t\t\ta: 0,0,0,0\n\t\t}}\n\t\tKeyAttrRefCount: *1 {{\n\t\t\ta: 2\n\t\t}}\n\t}}\n"
            );
        let links = "\tC: \"OO\",8002,1000\n\tC: \"OO\",8003,8002\n\tC: \"OO\",8000,8003\n\tC: \"OO\",8001,8003\n\
                     \tC: \"OO\",8011,8010\n\tC: \"OO\",8012,8011\n\tC: \"OP\",8012,8003, \"DeformPercent\"\n\tC: \"OP\",8013,8012, \"d|DeformPercent\"\n";
        bar_fbx()
            .replace("\tMaterial: 7000", &format!("{objects}\tMaterial: 7000"))
            .replace("Connections:  {\n", &format!("Connections:  {{\n{links}"))
    }

    fn read_text(name: &str, text: &str) -> crate::assets::ModelData {
        let dir = std::env::temp_dir().join(format!("cryo_fbx_{name}_{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let file = dir.join("Bar.fbx");
        std::fs::write(&file, text).unwrap();
        let model = crate::assets::load_model(&file).expect("the FBX loads");
        std::fs::remove_dir_all(&dir).ok();
        model
    }

    /// Where the corners are for a clip at a time, with some morphs set by hand.
    fn posed(model: &Arc<crate::assets::ModelData>, clip: &str, t: f32, morphs: &[(&str, f32)]) -> Vec<Vec3> {
        let mut m = crate::scene::MeshRenderer::primitive(crate::scene::Shape::Cube);
        (m.animation, m.anim.time, m.anim_loop) = (clip.into(), t, false);
        m.morphs = morphs.iter().map(|(name, w)| (name.to_string(), *w)).collect();
        let posed = crate::assets::Assets::new(std::env::temp_dir()).posed(1, model, &m, None);
        posed.subs[0].vertices.chunks_exact(8).map(|c| Vec3::new(c[0], c[1], c[2])).collect()
    }

    #[test]
    fn an_fbx_brings_its_morphs() {
        let model = Arc::new(read_text("morphs", &morphing_bar()));
        let sk = model.skeleton.as_ref().unwrap();
        assert_eq!(sk.morphs.len(), 1);
        let bulge = &sk.morphs[0];
        assert_eq!((bulge.name.as_str(), bulge.rest, bulge.bone), ("Bulge", 0.25, sk.node("Tip")));
        assert!((bulge.reach - 1.0).abs() < 1e-3, "{}", bulge.reach);
        assert_eq!(sk.clips.iter().map(|c| c.name.as_str()).collect::<Vec<_>>(), ["Swell", "Wave"]);
        // the farthest corner at the top: slowly until the middle of the way, and then fast
        let far = |all: Vec<Vec3>| all.iter().filter(|p| p.y > 1.9).map(|p| p.x).fold(f32::MIN, f32::max);
        for (weight, x) in [(-0.5, 0.0), (0.0, 0.1), (0.25, 0.15), (0.5, 0.2), (0.75, 0.65), (1.0, 1.1), (1.2, 1.46)] {
            let now = far(posed(&model, "", 0.0, &[("Bulge", weight)]));
            assert!((now - x).abs() < 1e-3, "{weight}: {now}");
        }
        assert!((far(posed(&model, "", 0.0, &[])) - 0.15).abs() < 1e-3, "as the file leaves it");
        assert!((far(posed(&model, "Swell", 1.0, &[])) - 1.1).abs() < 1e-3 && (far(posed(&model, "Swell", 0.5, &[])) - 0.2).abs() < 1e-3);
        // and it bends with the bone: up there, X points up
        let bent = posed(&model, "Wave", 1.0, &[("Bulge", 1.0)]);
        assert!(bent.iter().any(|p| p.distance(Vec3::new(-1.0, 2.1, 0.1)) < 1e-2), "{bent:?}");
        // the file says nothing about the normals: they come from the faces
        let turned = model.subs[0].bends.iter().flat_map(|b| &b.moves).filter(|m| m[1].length() > 0.1).count();
        assert!(turned > 0);
    }

    #[test]
    fn faces_look_to_the_same_side_as_their_normals() {
        // the bar as it is; from a program where Z points the other way; and turned inside out
        let mirrored = bar_fbx().replace("P: \"FrontAxisSign\", \"int\", \"Integer\", \"\",1", "P: \"FrontAxisSign\", \"int\", \"Integer\", \"\",-1");
        let alone = |text: &str| text.lines().filter(|l| !l.contains("5000,1000")).collect::<Vec<_>>().join("\n");
        let scaled = alone(&bar_fbx()).replacen("Version: 232\n", "Version: 232\n\t\tProperties70:  {\n\t\t\tP: \"Lcl Scaling\", \"Lcl Scaling\", \"\", \"A\",-2,1,1\n\t\t}\n", 1);
        for (name, text) in [("plain", bar_fbx()), ("mirrored", mirrored.clone()), ("mirrored alone", alone(&mirrored)), ("scaled", scaled)] {
            let model = read_text(name, &text);
            let s = &model.subs[0];
            let corner = |i: u32| Vec3::from_slice(&s.vertices[i as usize * 8..]);
            let normal = |i: u32| Vec3::from_slice(&s.vertices[i as usize * 8 + 3..]);
            for t in s.indices.chunks_exact(3) {
                let side = (corner(t[1]) - corner(t[0])).cross(corner(t[2]) - corner(t[0]));
                assert!(t.iter().all(|i| normal(*i).dot(side) > 0.0), "{name}: {side} {}", normal(t[0]));
            }
            let sk = model.skeleton.as_ref();
            assert!(sk.is_none_or(|sk| sk.globals(&sk.rest).iter().all(|m| m.determinant() > 0.0)), "{name}: bones do not mirror");
        }
    }

    #[test]
    fn an_fbx_model_loads_with_its_skeleton_material_and_take() {
        let dir = std::env::temp_dir().join(format!("cryo_fbx_{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let file = dir.join("Bar.fbx");
        std::fs::write(&file, bar_fbx()).unwrap();
        let model = crate::assets::load_model(&file).expect("the FBX loads");
        assert_eq!(model.triangles, 16, "8 quads, two triangles each");
        assert!((model.half.y - 1.0).abs() < 0.01, "two metres tall in metres: {:?}", model.half);
        let sub = &model.subs[0];
        assert!(sub.material.color[0] > 0.7 && sub.material.color[1] < 0.2, "red material: {:?}", sub.material.color);
        let sk = model.skeleton.as_ref().expect("a skeleton");
        let tip = sk.node("Tip").expect("the Tip bone");
        assert!(sk.node("Root").is_some());
        let clip = sk.clip_index("Wave").expect("the Wave take");
        assert!((sk.clips[clip].duration - 1.0).abs() < 0.05, "one second: {}", sk.clips[clip].duration);
        // at the end of the take the top of the bar has bent over to -X
        let locals = sk.locals(Some(clip), 1.0);
        let mats = sk.skin_matrices(&sk.globals(&locals));
        let mut v = sub.vertices.clone();
        sub.skin.as_ref().unwrap().apply(&mats, &mut v);
        let top: Vec<Vec3> = v.chunks_exact(8).map(|c| Vec3::new(c[0], c[1], c[2])).filter(|p| p.x < -0.5).collect();
        assert!(!top.is_empty(), "the tip vertices swung to -X");
        for p in top {
            assert!((p.y - 1.0).abs() < 0.15 && (p.x + 1.0).abs() < 0.15, "top ring near (-1, 1): {p:?}");
        }
        // and at rest it stands straight
        let rest = sk.locals(None, 0.0);
        let g = sk.globals(&rest);
        assert!((g[tip].w_axis.y - 1.0).abs() < 0.01);
        std::fs::remove_dir_all(&dir).ok();
    }
}
