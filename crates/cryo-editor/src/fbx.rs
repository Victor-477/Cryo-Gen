//! FBX models (binary and text, 6.x and 7.x) through the ufbx library: meshes with their
//! materials and textures, skeletons with skin weights and every animation take.
//!
//! The file is converted to the engine's space when loaded (Y up, right-handed, metres), so a
//! model from Blender, Maya, 3ds Max or Mixamo comes in standing up and at its real size.

use crate::assets::{finish_map, FinishPart, Material, SubMesh, TextureData};
use crate::skel::{Channel, SkClip, Skeleton, Skin, SkinData, Target};
use glam::{Mat3, Mat4, Quat, Vec2, Vec3};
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

/// Loads the sub-meshes and, when the model is rigged, its skeleton and clips.
pub fn load(path: &Path) -> Result<(Vec<SubMesh>, Option<Skeleton>), String> {
    let opts = ufbx::LoadOpts {
        target_axes: ufbx::CoordinateAxes::right_handed_y_up(),
        target_unit_meters: 1.0,
        space_conversion: ufbx::SpaceConversion::AdjustTransforms,
        geometry_transform_handling: ufbx::GeometryTransformHandling::ModifyGeometry,
        generate_missing_normals: true,
        load_external_files: true,
        ignore_missing_external_files: true,
        clean_skin_weights: true,
        // files made by Blender carry roughness and metal in fields of the old format
        use_blender_pbr_material: true,
        ..Default::default()
    };
    let name = path.to_str().ok_or_else(|| tr!("invalid file name", "nome de arquivo inválido"))?;
    let scene = ufbx::load_file(name, opts).map_err(|e| tr!("invalid FBX ({})", "FBX inválido ({})", e.description.as_ref() as &str))?;
    let dir = path.parent().unwrap_or(Path::new(".")).to_path_buf();
    let stem = path.file_stem().and_then(|s| s.to_str()).unwrap_or("Animation").to_string();

    let rigged = !scene.skin_deformers.is_empty();
    let mut skeleton = rigged.then(|| skeleton_of(&scene, &stem));
    let rest_mats: Vec<Vec<Mat4>> = Vec::new();
    let mut textures = TextureCache { dir, loaded: HashMap::new() };
    let mut looks: HashMap<Option<u32>, Material> = HashMap::new();
    let mut subs = vec![];
    let mut skins: Vec<Skin> = vec![];

    for node in scene.nodes.iter() {
        let Some(mesh) = node.mesh.as_ref() else { continue };
        if !node.visible && node.parent.is_some() {
            // hidden helper objects (collision proxies, rigs' widgets) stay out
            continue;
        }
        let skin = mesh.skin_deformers.first().filter(|_| skeleton.is_some());
        let skin_index = skin.map(|s| {
            let joints = s.clusters.iter().map(|c| c.bone_node.as_ref().map(|b| b.element.typed_id as usize).unwrap_or(0)).collect();
            let inverse_bind = s.clusters.iter().map(|c| mat(&c.geometry_to_bone)).collect();
            skins.push(Skin { joints, inverse_bind });
            skins.len() - 1
        });
        let world = mat(&node.geometry_to_world);
        let normal_mat = Mat3::from_mat4(world).inverse().transpose();

        // one sub-mesh per material used by the mesh
        let mut tri = vec![0u32; mesh.max_face_triangles * 3];
        for part in mesh.material_parts.iter() {
            if part.num_triangles == 0 {
                continue;
            }
            let material = node
                .materials
                .get(part.index as usize)
                .or_else(|| mesh.materials.get(part.index as usize))
                .map(|m| &**m);
            let mut map: HashMap<(u32, u32, u32), u32> = HashMap::new();
            let mut vertices: Vec<f32> = vec![];
            let mut indices: Vec<u32> = vec![];
            let mut raw_pos: Vec<Vec3> = vec![];
            let mut raw_nrm: Vec<Vec3> = vec![];
            let mut joints: Vec<[u16; 4]> = vec![];
            let mut weights: Vec<[f32; 4]> = vec![];
            for &face_index in part.face_indices.iter() {
                let face = mesh.faces[face_index as usize];
                let n = ufbx::triangulate_face(&mut tri, mesh, face) as usize;
                for &corner in &tri[..n * 3] {
                    let c = corner as usize;
                    let vid = mesh.vertex_indices[c];
                    let ni = if mesh.vertex_normal.exists { mesh.vertex_normal.indices[c] } else { u32::MAX };
                    let ui = if mesh.vertex_uv.exists { mesh.vertex_uv.indices[c] } else { u32::MAX };
                    let key = (vid, ni, ui);
                    let idx = match map.get(&key) {
                        Some(i) => *i,
                        None => {
                            let p = v3(mesh.vertex_position[c]);
                            let nr = if mesh.vertex_normal.exists { v3(mesh.vertex_normal[c]) } else { Vec3::Y };
                            let uv = if mesh.vertex_uv.exists {
                                let t = mesh.vertex_uv[c];
                                Vec2::new(t.x as f32, 1.0 - t.y as f32)
                            } else {
                                Vec2::ZERO
                            };
                            let i = (vertices.len() / 8) as u32;
                            let (wp, wn) = if skin.is_some() {
                                raw_pos.push(p);
                                raw_nrm.push(nr.normalize_or_zero());
                                (p, nr)
                            } else {
                                (world.transform_point3(p), (normal_mat * nr).normalize_or_zero())
                            };
                            vertices.extend_from_slice(&[wp.x, wp.y, wp.z, wn.x, wn.y, wn.z, uv.x, uv.y]);
                            if let Some(s) = skin {
                                let (j, w) = weights_of(s, vid as usize);
                                joints.push(j);
                                weights.push(w);
                            }
                            map.insert(key, i);
                            i
                        }
                    };
                    indices.push(idx);
                }
            }
            if mesh.reversed_winding {
                for t in indices.chunks_exact_mut(3) {
                    t.swap(1, 2);
                }
            }
            let skin = skin_index.map(|skin| Arc::new(SkinData { skin, positions: raw_pos, normals: raw_nrm, joints, weights }));
            let material = looks
                .entry(material.map(|m| m.element.element_id))
                .or_insert_with(|| material_of(material, &mut textures))
                .clone();
            subs.push(SubMesh { vertices, indices, skin, material });
        }
    }
    drop(rest_mats);
    if let Some(sk) = skeleton.as_mut() {
        sk.skins = skins;
        // vertices start in the rest pose, like glTF models
        let mats = sk.skin_matrices(&sk.globals(&sk.rest));
        for s in &mut subs {
            if let Some(data) = s.skin.clone() {
                data.apply(&mats, &mut s.vertices);
            }
        }
    }
    if subs.is_empty() {
        return Err(tr!("the FBX file has no meshes (animation-only files are not supported yet)", "o arquivo FBX não tem malhas (arquivos só com animação ainda não são aceitos)"));
    }
    Ok((subs, skeleton))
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
    let opts = ufbx::LoadOpts { ignore_geometry: true, ignore_animation: true, ignore_embedded: true, ..Default::default() };
    let Some(name) = path.to_str() else { return vec![] };
    let Ok(scene) = ufbx::load_file(name, opts) else { return vec![] };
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

/// Every node of the file as a joint (most are bones), and every animation take as a clip.
fn skeleton_of(scene: &ufbx::Scene, stem: &str) -> Skeleton {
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
        clips.push(SkClip { name, duration, channels });
    }
    Skeleton { names, rest, parents, order, skins: vec![], clips }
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
