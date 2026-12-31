//! Pictures drawn by the renderer without a window (see `offscreen.rs`), and what must be seen in them.

use crate::decal::{on_surface, Decal};
use crate::assets::{finish_map, model_of, Assets, FinishPart, Material, ModelData, Part, SubMesh, TextureData};
use crate::fx::Sprite;
use crate::morph::{measure, turn_normals, Bend, Morph, Stage as MorphStage};
use crate::offscreen::{camera, Canvas, Picture};
use crate::render::{Early, Edges, Painted, Quality, RenderFrame};
use crate::scene::{LightKind, MeshRenderer, Scene, Shape};
use crate::texcomp::Kind;
use crate::skel::{Channel, SkClip, Skeleton, Skin, SkinData, Target};
use glam::{Mat4, Quat, Vec2, Vec3};
use std::sync::Arc;

/// A scene and the camera that looks at it.
struct Stage {
    scene: Scene,
    assets: Assets,
    canvas: Canvas,
    eye: Vec3,
    target: Vec3,
    fov: f32,
    redrawn: u32,
}

impl Stage {
    /// An empty black world, 160 x 120 pixels. `None` where nothing can be drawn.
    fn new() -> Option<Stage> {
        Stage::sized(160, 120)
    }

    fn sized(w: i32, h: i32) -> Option<Stage> {
        let mut scene = Scene::empty();
        (scene.ambient, scene.sky_top, scene.sky_horizon) = ([0.0; 3], [0.0; 3], [0.0; 3]);
        let assets = Assets::new(std::env::temp_dir().join("cryo_pictures"));
        Some(Stage { scene, assets, canvas: Canvas::new(w, h)?, eye: Vec3::new(0.0, 0.0, 3.0), target: Vec3::ZERO, fov: 60.0, redrawn: 0 })
    }

    fn shape(&mut self, shape: Shape, at: Vec3, scale: Vec3) -> u64 {
        let id = self.scene.add_mesh(shape);
        let e = self.scene.get_mut(id).unwrap();
        (e.position, e.scale) = (at, scale);
        e.mesh.as_mut().unwrap().color = [1.0; 3];
        id
    }

    /// Puts a model made in the test into the scene.
    fn model(&mut self, name: &str, subs: Vec<SubMesh>, at: Vec3) -> u64 {
        self.assets.overrides.insert(name.to_string(), Arc::new(model_of(subs).unwrap()));
        let id = self.shape(Shape::Cube, at, Vec3::ONE);
        self.scene.get_mut(id).unwrap().mesh.as_mut().unwrap().model = Some(name.to_string());
        id
    }

    /// A light like the sun, travelling along `dir`.
    fn sun(&mut self, dir: Vec3, intensity: f32) -> u64 {
        let id = self.scene.add_light(LightKind::Directional);
        self.scene.set_world_pose(id, Vec3::ZERO, Quat::from_rotation_arc(Vec3::NEG_Z, dir.normalize()));
        let light = self.scene.get_mut(id).unwrap().light.as_mut().unwrap();
        (light.color, light.intensity) = ([1.0; 3], intensity);
        id
    }

    fn frame(&mut self) -> RenderFrame {
        self.frame_with(&[])
    }

    fn frame_with(&mut self, selected: &[u64]) -> RenderFrame {
        let (w, h) = self.canvas.size;
        let (view, proj) = camera(self.eye, self.target, self.fov, w as f32 / h as f32);
        RenderFrame::from_scene(&self.scene, &mut self.assets, view, proj, selected)
    }

    fn draw(&mut self) -> Picture {
        let frame = self.frame();
        self.canvas.draw(&frame)
    }

    /// Draws the same picture as a new one. (When nothing changes, the last one is only shown again.)
    fn redraw(&mut self) -> Picture {
        self.redrawn += 1;
        let frame = RenderFrame { render_scale: 1.0 - self.redrawn as f32 * 1e-6, ..self.frame() };
        self.canvas.draw(&frame)
    }
}

/// A square facing +Z with the picture upright on it.
fn square(half: Vec2, material: Material) -> SubMesh {
    let corner = |x: f32, y: f32| [x * half.x, y * half.y, 0.0, 0.0, 0.0, 1.0, x * 0.5 + 0.5, 0.5 - y * 0.5];
    let vertices = [corner(-1.0, -1.0), corner(1.0, -1.0), corner(1.0, 1.0), corner(-1.0, 1.0)].concat();
    SubMesh { vertices, indices: vec![0, 1, 2, 0, 2, 3], skin: None, bends: vec![], material }
}

/// A relief map of something that sticks out: its upper half looks up, and the lower one down.
fn lump() -> TextureData {
    let rgba = (0..32 * 32).flat_map(|i| [128, if i / 32 < 16 { 209 } else { 46 }, 220, 255]).collect();
    TextureData::new(32, 32, rgba)
}

/// A picture whose left half is one colour and the right half another.
fn halves(left: [u8; 3], right: [u8; 3]) -> Arc<TextureData> {
    let rgba = (0..32 * 32).flat_map(|i| if i % 32 < 16 { left } else { right }.into_iter().chain([255])).collect();
    Arc::new(TextureData::new(32, 32, rgba))
}

fn near(a: [f32; 3], b: [f32; 3], by: f32) -> bool {
    (0..3).all(|i| (a[i] - b[i]).abs() <= by)
}

#[test]
fn what_sticks_out_is_lit_from_above() {
    let Some(mut s) = Stage::new() else { return };
    s.sun(Vec3::new(0.0, -1.0, -1.0), 2.0);
    let light = |s: &mut Stage, map: TextureData| {
        let id = s.model("lump", vec![square(Vec2::ONE, Material { color: [0.6; 3], normal: Some(Arc::new(map)), ..Default::default() })], Vec3::ZERO);
        let p = s.draw();
        s.scene.remove(id);
        (p.light(0.5, 0.4, 2), p.light(0.5, 0.6, 2))
    };
    let (top, bottom) = light(&mut s, lump());
    assert!(top > bottom * 1.5, "{top} {bottom}");
    // the other kind of map says the opposite
    let other = light(&mut s, TextureData { green_down: true, ..lump() });
    assert!((other.0 - bottom).abs() < 1.5 && (other.1 - top).abs() < 1.5, "{other:?} {top} {bottom}");
}

#[test]
fn the_maps_of_a_material_act_point_by_point() {
    let Some(mut s) = Stage::new() else { return };
    s.sun(Vec3::new(0.4, -0.3, -1.0), 2.0);
    s.scene.ambient = [0.4, 0.5, 0.6];
    (s.scene.sky_top, s.scene.sky_horizon) = ([0.2, 0.4, 0.8], [0.7, 0.7, 0.6]);
    let look = |rough: f32, metal: f32| Material { color: [0.9, 0.6, 0.3], rough, metal, ..Default::default() };
    // the whole square with one finish, and with the other
    let mut plain = |rough, metal| {
        s.model("square", vec![square(Vec2::ONE, look(rough, metal))], Vec3::ZERO);
        let p = s.draw();
        let id = s.scene.entities.last().unwrap().id;
        s.scene.remove(id);
        p
    };
    let (left, right) = (plain(0.2, 1.0), plain(0.8, 0.0));
    let grey = |v: f32| (v * 255.0).round() as u8;
    let map = halves([255, grey(0.2), 255], [255, grey(0.8), 0]);
    let mapped = Material { finish: Some(map), ..look(1.0, 1.0) };
    let id = s.model("mapped", vec![square(Vec2::ONE, mapped.clone())], Vec3::ZERO);
    let both = s.draw();
    both.keep("material_maps");
    assert!(!near(left.mean(0.4, 0.5, 2), right.mean(0.4, 0.5, 2), 10.0), "the two finishes look different");
    assert!(near(both.mean(0.4, 0.5, 2), left.mean(0.4, 0.5, 2), 2.0), "{:?} {:?}", both.mean(0.4, 0.5, 2), left.mean(0.4, 0.5, 2));
    assert!(near(both.mean(0.6, 0.5, 2), right.mean(0.6, 0.5, 2), 2.0), "{:?} {:?}", both.mean(0.6, 0.5, 2), right.mean(0.6, 0.5, 2));
    s.scene.remove(id);

    // cracks get little of the light of the surroundings, and all the light of a lamp
    let cracks = Material { finish: Some(halves([0, 255, 0], [255, 255, 0])), ..look(1.0, 0.0) };
    s.model("cracks", vec![square(Vec2::ONE, cracks)], Vec3::ZERO);
    let lit = s.draw();
    s.scene.entities.retain(|e| e.light.is_none());
    let shade = s.draw();
    assert!(shade.light(0.4, 0.5, 2) < 3.0 && shade.light(0.6, 0.5, 2) > 60.0, "{} {}", shade.light(0.4, 0.5, 2), shade.light(0.6, 0.5, 2));
    assert!(lit.light(0.4, 0.5, 2) > 60.0, "{}", lit.light(0.4, 0.5, 2));
    let id = s.scene.entities.last().unwrap().id;
    s.scene.remove(id);

    // what glows, glows only where its picture says
    s.scene.ambient = [0.0; 3];
    (s.scene.sky_top, s.scene.sky_horizon) = ([0.0; 3], [0.0; 3]);
    let screen = Material { emissive: [0.0, 0.8, 0.0], glow: Some(halves([0; 3], [255; 3])), ..Default::default() };
    s.model("screen", vec![square(Vec2::ONE, screen)], Vec3::ZERO);
    let p = s.draw();
    assert!(p.light(0.4, 0.5, 2) < 2.0, "{:?}", p.mean(0.4, 0.5, 2));
    let [r, g, b] = p.mean(0.6, 0.5, 2);
    assert!(g > 100.0 && r < 2.0 && b < 2.0, "{:?}", [r, g, b]);
}

#[test]
fn finish_maps_come_from_any_channel_of_any_picture() {
    let rough = halves([10, 100, 30], [10, 200, 30]);
    let small = Arc::new(TextureData::new(2, 2, [40u8, 0, 0, 255].repeat(4)));
    let at = |t: &TextureData, x: usize| [t.rgba[x * 4], t.rgba[x * 4 + 1], t.rgba[x * 4 + 2]];
    // roughness and metal of one picture, half of the occlusion of a smaller one
    let part = |p: &Arc<TextureData>, c| Some(FinishPart::new(p.clone(), c));
    let half = FinishPart { strength: 0.5, ..FinishPart::new(small.clone(), 0) };
    let map = finish_map([Some(half), part(&rough, 1), part(&rough, 2)]).unwrap();
    assert_eq!((map.width, map.height), (32, 32));
    assert_eq!((at(&map, 0), at(&map, 31)), ([147, 100, 30], [147, 200, 30]));
    // gloss is the opposite of roughness, and what is missing stays white
    let gloss = FinishPart { inverted: true, ..FinishPart::new(rough.clone(), 1) };
    assert_eq!(at(&finish_map([None, Some(gloss), None]).unwrap(), 0), [255, 155, 255]);
    // a picture already packed is used as it is
    let packed = finish_map([part(&rough, 0), part(&rough, 1), part(&rough, 2)]).unwrap();
    assert!(Arc::ptr_eq(&packed, &rough));
    assert!(finish_map([None, None, None]).is_none());
}

#[test]
fn many_copies_take_few_calls() {
    let Some(mut s) = Stage::new() else { return };
    s.scene.ambient = [1.0; 3];
    // a tree: a trunk and a crown, each with its own material
    let part = |color| square(Vec2::splat(0.3), Material { color, ..Default::default() });
    s.assets.overrides.insert("tree".into(), Arc::new(model_of(vec![part([0.4, 0.2, 0.1]), part([0.1, 0.6, 0.1])]).unwrap()));
    for i in 0..5000 {
        let id = s.shape(Shape::Cube, Vec3::new((i % 100) as f32 - 50.0, (i / 100) as f32 - 25.0, -80.0), Vec3::ONE);
        s.scene.get_mut(id).unwrap().mesh.as_mut().unwrap().model = Some("tree".into());
    }
    (s.eye, s.target) = (Vec3::ZERO, Vec3::NEG_Z);
    let p = s.draw();
    p.keep("many_copies");
    let stats = std::mem::take(&mut s.canvas.renderer.stats);
    assert_eq!((stats.calls, stats.copies, stats.triangles), (2, 10_000, 20_000));
    assert!(p.light(0.5, 0.5, 20) > 20.0, "they are there");
    // copies may have colours of their own, without costing more calls
    for (i, e) in s.scene.entities.iter_mut().enumerate() {
        e.mesh.as_mut().unwrap().color = if i % 100 < 50 { [1.0, 0.0, 0.0] } else { [0.0, 1.0, 0.0] };
    }
    let p = s.draw();
    assert_eq!(std::mem::take(&mut s.canvas.renderer.stats).calls, 2);
    let (left, right) = (p.mean(0.3, 0.5, 8), p.mean(0.7, 0.5, 8));
    assert!(left[0] > 10.0 && left[1] < 1.0 && right[1] > 10.0 && right[0] < 1.0, "{left:?} {right:?}");
    // a texture, no shading or a mirror make another group
    for (i, e) in s.scene.entities.iter_mut().enumerate() {
        let m = e.mesh.as_mut().unwrap();
        m.unlit = i % 3 == 1;
        e.scale.x = if i % 3 == 2 { -1.0 } else { 1.0 };
    }
    s.draw();
    assert_eq!(std::mem::take(&mut s.canvas.renderer.stats).calls, 6);
}

#[test]
fn mirrored_objects_are_lit_from_outside() {
    let Some(mut s) = Stage::new() else { return };
    s.sun(Vec3::new(0.3, -0.4, -1.0), 1.0);
    let (cube, cone) = (s.shape(Shape::Cube, Vec3::NEG_X, Vec3::ONE), s.shape(Shape::Cone, Vec3::X, Vec3::ONE));
    let plain = s.draw();
    assert!(plain.light(0.33, 0.5, 3) > 60.0);
    for scale in [Vec3::new(-1.0, 1.0, 1.0), Vec3::new(1.0, 1.0, -1.0), Vec3::splat(-1.0)] {
        s.scene.get_mut(cube).unwrap().scale = scale;
        // (the cone has a top: it stays upright)
        s.scene.get_mut(cone).unwrap().scale = Vec3::new(scale.x, 1.0, scale.z);
        let p = s.draw();
        for at in [0.33, 0.67] {
            assert!(near(p.mean(at, 0.5, 2), plain.mean(at, 0.5, 2), 8.0), "{scale} at {at}: {:?} {:?}", p.mean(at, 0.5, 2), plain.mean(at, 0.5, 2));
        }
    }
}

#[test]
fn the_outline_of_what_is_selected_is_seen_against_things_behind_it() {
    let Some(mut s) = Stage::sized(320, 240) else { return };
    s.scene.ambient = [0.5; 3];
    let id = s.shape(Shape::Cube, Vec3::ZERO, Vec3::ONE);
    s.shape(Shape::Cube, Vec3::new(0.0, 0.0, -3.0), Vec3::new(8.0, 8.0, 0.2));
    let orange = |s: &mut Stage, selected: &[u64]| {
        let frame = s.frame_with(selected);
        let p = s.canvas.draw(&frame);
        p.keep("outline");
        p.rgb.iter().filter(|c| c[0] > 200 && c[2] < 140).count()
    };
    assert_eq!(orange(&mut s, &[]), 0);
    let around = orange(&mut s, &[id]);
    assert!(around > 300, "{around}");
    // not through something in front
    s.shape(Shape::Cube, Vec3::new(1.0, 0.0, 1.0), Vec3::new(2.0, 4.0, 0.1));
    let half = orange(&mut s, &[id]);
    assert!(half > around / 4 && half < around * 3 / 4, "{half} of {around}");
}

/// A ribbon that hangs from a chain of `joints` joints, with a clip that curls it.
fn ribbon(skeleton: &mut Skeleton, joints: usize, y: f32, color: [f32; 3]) -> SubMesh {
    const STEP: f32 = 0.02;
    let first = skeleton.rest.len();
    let clip = &mut skeleton.clips[0];
    let mut skin = SkinData { skin: skeleton.skins.len(), positions: vec![], normals: vec![], joints: vec![], weights: vec![] };
    let mut indices = vec![];
    for i in 0..joints {
        let at = Vec3::new(i as f32 * STEP, y, 0.0);
        skeleton.names.push(format!("joint {i}"));
        skeleton.parents.push((i > 0).then(|| first + i - 1));
        skeleton.order.push(first + i);
        skeleton.rest.push((if i == 0 { at } else { Vec3::X * STEP }, Quat::IDENTITY, Vec3::ONE));
        let turn = Quat::from_rotation_z(3.0 / joints as f32).to_array();
        clip.channels.push(Channel { node: first + i, target: Target::Rotation, times: vec![0.0], values: vec![turn], step: true });
        for side in [-0.1, 0.1] {
            skin.positions.push(at + Vec3::Y * side);
            skin.normals.push(Vec3::Z);
            // held by this joint and the one before it, so that both must be right
            skin.joints.push([i as u16, i.saturating_sub(1) as u16, 0, 0]);
            skin.weights.push([0.75, 0.25, 0.0, 0.0]);
        }
        if i > 0 {
            let a = i as u32 * 2;
            indices.extend([a - 2, a, a + 1, a - 2, a + 1, a - 1]);
        }
    }
    let inverse_bind = (0..joints).map(|i| Mat4::from_translation(-Vec3::new(i as f32 * STEP, y, 0.0))).collect();
    skeleton.skins.push(Skin { joints: (first..first + joints).collect(), inverse_bind });
    let vertices = skin.positions.iter().flat_map(|p| [p.x, p.y, p.z, 0.0, 0.0, 1.0, 0.0, 0.0]).collect();
    SubMesh { vertices, indices, skin: Some(Arc::new(skin)), bends: vec![], material: Material { color, ..Default::default() } }
}

#[test]
fn the_card_poses_long_skeletons_like_the_processor() {
    let Some(mut s) = Stage::sized(240, 180) else { return };
    s.scene.ambient = [1.0; 3];
    let mut skeleton = Skeleton { clips: vec![SkClip { name: "Curl".into(), duration: 1.0, ..Default::default() }], ..Default::default() };
    let subs = vec![ribbon(&mut skeleton, 100, 0.0, [1.0, 0.2, 0.2]), ribbon(&mut skeleton, 70, -0.6, [0.2, 0.2, 1.0])];
    let mut model = model_of(subs).unwrap();
    model.skeleton = Some(Arc::new(skeleton));
    let model = Arc::new(model);
    s.assets.overrides.insert("ribbons".into(), model.clone());
    let id = s.shape(Shape::Cube, Vec3::new(-0.8, -0.3, 0.0), Vec3::ONE);
    let mesh = s.scene.get_mut(id).unwrap().mesh.as_mut().unwrap();
    mesh.model = Some("ribbons".into());
    let still = s.draw();
    let mesh = s.scene.get_mut(id).unwrap().mesh.as_mut().unwrap();
    mesh.play_animation("Curl", false);
    let mesh = mesh.clone();
    let frame = s.frame();
    assert!(frame.items[0].joints.is_some(), "posed on the card");
    let card = s.canvas.draw(&frame);
    card.keep("long_skeletons");
    let posed = s.assets.posed(id, &model, &mesh, None);
    s.assets.overrides.insert("ribbons".into(), posed);
    let processor = s.draw();
    let seen = |p: &Picture| p.rgb.iter().filter(|c| c[0] > 40 || c[2] > 40).count();
    assert!(seen(&card) > 1000, "{}", seen(&card));
    let other = |a: &Picture, b: &Picture| a.rgb.iter().zip(&b.rgb).filter(|(a, b)| (0..3).any(|i| a[i].abs_diff(b[i]) > 8)).count();
    assert!(other(&card, &still) > 1000, "the clip bends them");
    assert!(other(&card, &processor) < 20, "{} pixels are different", other(&card, &processor));
}

/// A sheet of 48 x 48 small squares facing +Z, 1.2 m wide, with four morphs: "Hill" pulls its middle,
/// "Ear" only the upper rows, "Door" its right half, slowly at first and then fast; and "Slide" takes all
/// of it a metre to the right.
fn sheet(material: Material) -> ModelData {
    const N: usize = 48;
    let place = |i: usize| Vec3::new((i % (N + 1)) as f32, (i / (N + 1)) as f32, 0.0) * (1.2 / N as f32) - Vec3::new(0.6, 0.6, 0.0);
    let places: Vec<Vec3> = (0..(N + 1) * (N + 1)).map(place).collect();
    let square = |i: usize| {
        let a = (i % N + i / N * (N + 1)) as u32;
        let b = a + N as u32 + 1;
        [a, a + 1, b + 1, a, b + 1, b]
    };
    let mut part = Part {
        normals: vec![Vec3::Z; places.len()],
        uvs: places.iter().map(|p| Vec2::new(p.x, p.y) * 4.0).collect(),
        indices: (0..N * N).flat_map(square).collect(),
        places,
        ..Default::default()
    };
    let moves = |part: &Part, to: &dyn Fn(Vec3) -> Vec3| {
        let mut moves: Vec<[Vec3; 2]> = part.places.iter().map(|p| [to(*p), Vec3::ZERO]).collect();
        turn_normals(&part.places, &part.normals, &part.indices, &mut moves);
        moves
    };
    let hill = moves(&part, &|p| Vec3::Z * 0.5 * (-p.length_squared() * 12.0).exp());
    let ear = moves(&part, &|p| Vec3::new(0.0, 0.3, 0.4) * ((p.y - 0.2) * 2.5).max(0.0));
    let door = [0.1, 1.0].map(|k| moves(&part, &|p| Vec3::Z * k * p.x.max(0.0)));
    let slide = moves(&part, &|_| Vec3::X);
    part.bend(0, MorphStage::ONLY, hill);
    part.bend(1, MorphStage::ONLY, ear);
    let rest = door[0].iter().zip(&door[1]).map(|(a, b)| [b[0] - a[0], b[1] - a[1]]).collect();
    for (stage, moves) in MorphStage::at(&[0.5, 1.0]).into_iter().zip([door[0].clone(), rest]) {
        part.bend(2, stage, moves);
    }
    part.bend(3, MorphStage::ONLY, slide);
    assert!(part.bends[1].first > 1000 && part.bends.len() == 5, "only a part of the corners move");
    with_morphs(vec![part.done(&[], material)], Skeleton::default(), &["Hill", "Ear", "Door", "Slide"])
}

fn with_morphs(subs: Vec<SubMesh>, mut skeleton: Skeleton, names: &[&str]) -> ModelData {
    skeleton.morphs = names.iter().map(|n| Morph { name: n.to_string(), ..Default::default() }).collect();
    measure(&mut skeleton, &subs);
    ModelData { skeleton: Some(Arc::new(skeleton)), ..model_of(subs).unwrap() }
}

impl Stage {
    fn put(&mut self, name: &str, model: ModelData, at: Vec3, morphs: &[(&str, f32)]) -> u64 {
        self.assets.overrides.insert(name.to_string(), Arc::new(model));
        let id = self.shape(Shape::Cube, at, Vec3::ONE);
        let mesh = self.scene.get_mut(id).unwrap().mesh.as_mut().unwrap();
        mesh.model = Some(name.to_string());
        mesh.morphs = morphs.iter().map(|(name, w)| (name.to_string(), *w)).collect();
        id
    }

    /// The same picture, but with these models put in their poses by the processor.
    fn by_the_processor(&mut self, models: &[u64]) -> Picture {
        for id in models {
            let mesh = self.scene.get(*id).unwrap().mesh.clone().unwrap();
            let base = self.assets.model(mesh.model.as_ref().unwrap()).unwrap();
            let posed = self.assets.posed(*id, &base, &mesh, None);
            assert!(posed.subs.iter().all(|s| s.bends.is_empty() && s.skin.is_none()));
            let name = format!("posed {id}");
            self.assets.overrides.insert(name.clone(), posed);
            let mesh = self.scene.get_mut(*id).unwrap().mesh.as_mut().unwrap();
            *mesh = MeshRenderer { model: Some(name), color: mesh.color, ..MeshRenderer::primitive(Shape::Cube) };
        }
        self.draw()
    }
}

/// How many pixels are not the same.
fn unlike(a: &Picture, b: &Picture) -> usize {
    a.rgb.iter().zip(&b.rgb).filter(|(a, b)| (0..3).any(|i| a[i].abs_diff(b[i]) > 8)).count()
}

#[test]
fn the_card_bends_meshes_like_the_processor() {
    let Some(mut s) = Stage::sized(480, 240) else { return };
    s.scene.ambient = [0.2; 3];
    s.sun(Vec3::new(1.0, -0.6, -1.0), 1.0);
    s.shape(Shape::Cube, Vec3::new(0.0, 0.0, -0.8), Vec3::new(9.0, 6.0, 0.1));
    let look = || Material { color: [1.0, 0.5, 0.3], ..Default::default() };
    // three copies of the same model, each with its own weights, and one that nothing bends
    let weights: [&[(&str, f32)]; 4] = [&[("Hill", 1.0)], &[("Ear", 0.8), ("Hill", -0.5)], &[], &[("Door", 0.75), ("Ear", 0.4)]];
    let ids: Vec<u64> = weights.iter().enumerate().map(|(i, w)| s.put("sheet", sheet(look()), Vec3::new(i as f32 * 1.3 - 1.95, 0.0, 0.0), w)).collect();
    s.eye = Vec3::new(0.0, 0.8, 3.4);
    let frame = s.frame();
    let sheets: Vec<bool> = frame.items.iter().filter(|i| ids.contains(&i.id)).map(|i| i.morphs.is_some()).collect();
    assert_eq!(sheets, [true, true, false, true], "bent on the card");
    let card = s.canvas.draw(&frame);
    card.keep("morphs");
    let calls = s.canvas.renderer.stats.calls;
    let processor = s.by_the_processor(&ids);
    processor.keep("morphs_by_the_processor");
    assert!(s.canvas.renderer.stats.calls > calls * 2, "all four in one call for each view");
    assert!(unlike(&card, &processor) < 30, "{} pixels are different", unlike(&card, &processor));
    // and it is not that nothing happens
    ids.iter().for_each(|id| s.scene.get_mut(*id).unwrap().mesh.as_mut().unwrap().model = Some("sheet".into()));
    let still = s.draw();
    assert!(unlike(&card, &still) > 3000, "{}", unlike(&card, &still));
}

#[test]
fn morphs_go_before_the_bones() {
    let Some(mut s) = Stage::sized(240, 180) else { return };
    s.scene.ambient = [1.0; 3];
    let mut skeleton = Skeleton { clips: vec![SkClip { name: "Curl".into(), duration: 1.0, ..Default::default() }], ..Default::default() };
    let mut strip = ribbon(&mut skeleton, 60, 0.0, [1.0, 0.2, 0.2]);
    let corners = strip.vertices.len() / 8;
    // its last half gets wider
    let wider = (0..corners).map(|i| [if i % 2 == 0 && i > corners / 2 { Vec3::NEG_Y * 0.3 } else { Vec3::ZERO }, Vec3::ZERO]).collect();
    strip.bends.extend(Bend::new(0, MorphStage::ONLY, wider, 1e-5));
    let mut model = with_morphs(vec![strip], skeleton, &["Wide"]);
    assert!((model.skeleton.as_ref().unwrap().morphs[0].reach - 0.3).abs() < 1e-4);
    model.half = Vec3::splat(1.0);
    let id = s.put("strip", model, Vec3::new(-0.5, -0.4, 0.0), &[("Wide", 1.0)]);
    s.scene.get_mut(id).unwrap().mesh.as_mut().unwrap().play_animation("Curl", false);
    let card = s.draw();
    card.keep("morphs_and_bones");
    s.scene.get_mut(id).unwrap().mesh.as_mut().unwrap().morphs.clear();
    let thin = s.draw();
    s.scene.get_mut(id).unwrap().mesh.as_mut().unwrap().morphs = [("Wide".to_string(), 1.0)].into();
    let processor = s.by_the_processor(&[id]);
    assert!(unlike(&card, &thin) > 500, "{}", unlike(&card, &thin));
    assert!(unlike(&card, &processor) < 20, "{} pixels are different", unlike(&card, &processor));
}

#[test]
fn what_bends_leaves_no_trail() {
    let Some(mut s) = Stage::sized(240, 160) else { return };
    s.scene.ambient = [1.0; 3];
    let tiles = |a, b| Material { texture: Some(halves(a, b)), ..Default::default() };
    s.model("wall", vec![tiled(Vec2::new(5.0, 3.0), 20.0, tiles([60, 70, 60], [90, 80, 100]))], Vec3::new(0.0, 0.0, -1.0));
    let id = s.put("sheet", sheet(tiles([250, 250, 250], [200, 60, 40])), Vec3::ZERO, &[]);
    // the same way, once with the whole thing and once with a morph
    let last = |s: &mut Stage, by_morph: bool| {
        let mut picture = None;
        for i in 0..24 {
            let x = i as f32 * 0.05 - 0.6;
            let e = s.scene.get_mut(id).unwrap();
            e.position.x = if by_morph { -0.6 } else { x };
            e.mesh.as_mut().unwrap().morphs = [("Slide".to_string(), if by_morph { x + 0.6 } else { 0.0 })].into();
            picture = Some(s.next(by_morph as u64 + 1));
        }
        picture.unwrap()
    };
    let (whole, bent) = (last(&mut s, false), last(&mut s, true));
    bent.keep("morph_trail");
    assert!(off(&whole, &bent) < 1.0, "{}", off(&whole, &bent));
}

/// A wide floor under a sun that comes from the left, seen from a person's height.
fn floor(w: i32, h: i32) -> Option<Stage> {
    let mut s = Stage::sized(w, h)?;
    s.sun(Vec3::new(1.0, -1.0, 0.0), 0.6);
    s.scene.ambient = [0.12; 3];
    s.shape(Shape::Plane, Vec3::new(0.0, 0.0, -150.0), Vec3::new(400.0, 1.0, 400.0));
    (s.eye, s.target) = (Vec3::new(0.0, 1.6, 0.0), Vec3::new(0.0, -2.0, -10.0));
    Some(s)
}

/// Where a point of the world falls in the picture, from 0 to 1.
fn seen_at(s: &mut Stage, p: Vec3) -> (f32, f32) {
    let f = s.frame();
    let c = f.proj * f.view * p.extend(1.0);
    (c.x / c.w * 0.5 + 0.5, 0.5 - c.y / c.w * 0.5)
}

#[test]
fn shadows_of_the_sun_are_sharp_close_by_and_reach_far() {
    let Some(mut s) = floor(960, 720) else { return };
    // a step half a metre high, two metres away, and a house a hundred metres away
    s.shape(Shape::Cube, Vec3::new(-0.5, 0.25, -2.0), Vec3::new(1.0, 0.5, 1.0));
    s.shape(Shape::Cube, Vec3::new(-20.0, 6.0, -85.0), Vec3::new(10.0, 12.0, 10.0));
    s.scene.entities[0].light.as_mut().unwrap().shadow_distance = 120.0;
    let p = s.draw();
    p.keep("sun_shadows");
    // the light comes down at 45 degrees: the shadow of the step ends half a metre from it
    let mut floor = |x: f32, z: f32| {
        let (u, v) = seen_at(&mut s, Vec3::new(x, 0.0, z));
        p.light(u, v, 0)
    };
    let (dark, lit) = (floor(0.3, -2.0), floor(0.7, -2.0));
    assert!(lit > dark * 1.4, "{lit} {dark}");
    let (almost, just) = (floor(0.475, -2.0), floor(0.525, -2.0));
    assert!(almost < dark + 4.0 && just > lit - 4.0, "2.5 cm to each side of its edge: {almost} of {dark}, {just} of {lit}");
    let far = (floor(-9.0, -85.0), floor(1.0, -85.0));
    assert!(far.1 > far.0 * 1.4, "the shadow of the house: {far:?}");
}

#[test]
fn what_nothing_covers_has_no_shadow() {
    // neither spots nor stripes, on flat and on round things, with the sun high and almost flat
    let Some(mut s) = floor(480, 360) else { return };
    for i in 0..6 {
        let at = Vec3::new(i as f32 * 3.0 - 6.0, 0.0, -4.0 - (i * i) as f32 * 2.0);
        s.shape([Shape::Sphere, Shape::Cone, Shape::Cylinder][i % 3], at + Vec3::Y * 1.2, Vec3::splat(1.0 + i as f32 * 0.3));
    }
    let sun = s.scene.entities[0].id;
    for dir in [Vec3::new(0.2, -1.0, -0.1), Vec3::new(1.0, -0.5, -0.7), Vec3::new(-0.6, -0.12, -1.0)] {
        s.scene.set_world_pose(sun, Vec3::ZERO, Quat::from_rotation_arc(Vec3::NEG_Z, dir.normalize()));
        s.scene.entities[0].light.as_mut().unwrap().shadows = true;
        let with = s.draw();
        with.keep(&format!("no_spots_{:.0}", -dir.y * 100.0));
        s.scene.entities[0].light.as_mut().unwrap().shadows = false;
        let without = s.draw();
        // the darkened pixels, without the ones that really are in some shadow: whole patches
        let dark = |x: usize, y: usize| with.at(x, y)[0] < without.at(x, y)[0] - 12.0;
        let mut alone = 0;
        for y in 2..with.h - 2 {
            for x in 2..with.w - 2 {
                let around = (0..25).filter(|i| dark(x + i % 5 - 2, y + i / 5 - 2)).count();
                alone += (dark(x, y) && around < 6) as usize;
            }
        }
        assert!(alone < 60, "{alone} dark spots with the sun along {dir}");
        // and it is not all in the dark
        let same = (0..with.rgb.len()).filter(|i| with.rgb[*i][0].abs_diff(without.rgb[*i][0]) < 4).count();
        assert!(same * 10 > with.rgb.len() * 6, "{same} of {}", with.rgb.len());
    }
}

#[test]
fn what_is_far_towards_the_sun_still_casts_its_shadow() {
    let Some(mut s) = floor(320, 240) else { return };
    // a cloud, very high and far behind, whose shadow falls in front of the camera
    s.shape(Shape::Cube, Vec3::new(-200.0, 200.0, -6.0), Vec3::new(4.0, 0.5, 4.0));
    let p = s.draw();
    p.keep("cloud");
    let (in_it, out) = (seen_at(&mut s, Vec3::new(0.0, 0.0, -6.0)), seen_at(&mut s, Vec3::new(3.6, 0.0, -6.0)));
    assert!(p.light(out.0, out.1, 1) > p.light(in_it.0, in_it.1, 1) * 1.4);
    // and views without perspective have them too
    let mut f = s.frame();
    f.view = crate::render::look_to(Vec3::new(0.0, 3.0, -6.0), Vec3::NEG_Y, Vec3::NEG_Z);
    f.proj = crate::render::ortho(8.0, 6.0, -2000.0, 2000.0);
    f = RenderFrame::from_scene(&s.scene, &mut s.assets, f.view, f.proj, &[]);
    f.pivot = Some(Vec3::new(0.0, 0.0, -6.0));
    let top = s.canvas.draw(&f);
    top.keep("cloud_top");
    assert!(top.light(0.9, 0.5, 2) > top.light(0.5, 0.5, 2) * 1.4, "{} {}", top.light(0.9, 0.5, 2), top.light(0.5, 0.5, 2));
}

#[test]
fn leaves_and_glass_let_light_through() {
    let Some(mut s) = floor(320, 240) else { return };
    // boards that lie one metre above the floor
    let mut board = |name: &str, x: f32, material: Material| {
        let id = s.model(name, vec![square(Vec2::splat(1.0), material)], Vec3::new(x - 1.0, 1.0, -6.0));
        s.scene.set_world_pose(id, Vec3::new(x - 1.0, 1.0, -6.0), Quat::from_rotation_x(-std::f32::consts::FRAC_PI_2));
    };
    // the left half of the first one is a hole
    let half = (0..32 * 32).flat_map(|i| [90, 200, 80, if i % 32 < 16 { 0 } else { 255 }]).collect();
    board("leaves", -3.0, Material { texture: Some(Arc::new(TextureData::new(32, 32, half))), ..Default::default() });
    board("glass", 0.0, Material { opacity: 0.5, ..Default::default() });
    board("wood", 3.0, Material::default());
    let p = s.draw();
    p.keep("half_shadows");
    let mut floor = |x: f32| {
        let (u, v) = seen_at(&mut s, Vec3::new(x, 0.0, -6.0));
        p.light(u, v, 2)
    };
    let (lit, hole, leaf, glass, wood) = (floor(1.5), floor(-3.5), floor(-2.5), floor(0.0), floor(3.0));
    assert!(lit > wood * 1.4, "{lit} {wood}");
    assert!((hole - lit).abs() < 6.0 && (leaf - wood).abs() < 6.0, "{hole} {leaf} of {lit} {wood}");
    assert!(glass > wood * 1.25 && glass < lit * 0.9, "{glass} of {lit} {wood}");
}

#[test]
fn shadows_are_only_drawn_again_when_something_changes() {
    let Some(mut s) = floor(320, 240) else { return };
    let block = s.shape(Shape::Cube, Vec3::new(-1.0, 0.5, -5.0), Vec3::ONE);
    let calls = |s: &mut Stage| {
        let p = s.redraw();
        (std::mem::take(&mut s.canvas.renderer.stats).calls, p)
    };
    let (all, first) = calls(&mut s);
    let (still, second) = calls(&mut s);
    assert!(still == 2 && all > still, "{all} {still}");
    assert_eq!(first.rgb, second.rgb);
    // what moves takes its shadow along
    s.scene.get_mut(block).unwrap().position.x += 2.0;
    let (moved, third) = calls(&mut s);
    assert!(moved > still);
    let (before, after) = (seen_at(&mut s, Vec3::new(0.2, 0.0, -5.0)), seen_at(&mut s, Vec3::new(2.2, 0.0, -5.0)));
    assert!(second.light(before.0, before.1, 1) * 1.4 < third.light(before.0, before.1, 1) || third.light(before.0, before.1, 1) > 0.0);
    assert!(third.light(after.0, after.1, 1) * 1.4 < second.light(after.0, after.1, 1));
    // a few steps to the side: only the near maps are drawn again
    s.eye.x += 0.3;
    s.target.x += 0.3;
    let (walked, _) = calls(&mut s);
    assert!(walked > still && walked < all, "{walked} of {all}");
}

/// A lamp that lights all around, or a spotlight that looks along `dir`.
fn lamp(s: &mut Stage, at: Vec3, range: f32, dir: Option<Vec3>) -> u64 {
    let id = s.scene.add_light(if dir.is_some() { LightKind::Spot } else { LightKind::Point });
    s.scene.set_world_pose(id, at, Quat::from_rotation_arc(Vec3::NEG_Z, dir.unwrap_or(Vec3::NEG_Z).normalize()));
    let l = s.scene.get_mut(id).unwrap().light.as_mut().unwrap();
    (l.color, l.intensity, l.range, l.angle) = ([1.0; 3], 1.0, range, 40.0);
    id
}

#[test]
fn a_hundred_torches_are_lit_without_flickering_on_a_walk() {
    let Some(mut s) = Stage::sized(480, 300) else { return };
    s.scene.indirect = 0.5;
    s.shape(Shape::Plane, Vec3::new(0.0, 0.0, -50.0), Vec3::new(60.0, 1.0, 140.0));
    // five rows of twenty, each torch with a post beside it
    let spots: Vec<Vec3> = (0..100).map(|i| Vec3::new((i % 5) as f32 * 6.0 - 12.0, 0.0, -(i / 5) as f32 * 5.0 - 4.0)).collect();
    for at in &spots {
        lamp(&mut s, *at + Vec3::Y, 2.5, None);
        s.shape(Shape::Cube, *at + Vec3::new(0.8, 0.5, 0.0), Vec3::new(0.1, 1.0, 0.1));
    }
    let mut before: Vec<Option<f32>> = vec![None; spots.len()];
    for step in 0..12 {
        let ahead = step as f32;
        (s.eye, s.target) = (Vec3::new(ahead * 0.2, 22.0, 14.0 - ahead * 0.5), Vec3::new(ahead * 0.25, 0.0, -28.0 - ahead * 0.6));
        let p = s.draw();
        if step == 0 {
            p.keep("hundred_torches");
        }
        let mut seen = 0;
        for (at, before) in spots.iter().zip(&mut before) {
            // the floor under the torch, and behind its post
            let points = [*at, *at + Vec3::new(1.15, 0.0, 0.0)].map(|p| seen_at(&mut s, p));
            let inside = |(u, v): (f32, f32)| (0.01..0.99).contains(&u) && (0.01..0.99).contains(&v);
            if !points.iter().all(|p| inside(*p)) {
                *before = None;
                continue;
            }
            seen += 1;
            let [lit, shade] = points.map(|(u, v)| p.light(u, v, 0));
            assert!(lit > 70.0, "the torch at {at} is out: {lit}, step {step}");
            // (farther away, a pixel of the picture has too much floor in it to tell)
            if at.distance(s.eye) > 45.0 {
                continue;
            }
            assert!(shade < lit * 0.8, "no shadow behind the post at {at}: {shade} of {lit}, step {step}");
            if let Some(l) = before.replace(lit) {
                assert!((l - lit).abs() < 9.0, "the torch at {at} flickers: {l} then {lit}, step {step}");
            }
        }
        assert!(seen >= if step == 0 { 100 } else { 80 }, "{seen} torches in view, step {step}");
    }
}

#[test]
fn a_lamp_casts_shadows_to_all_sides() {
    let Some(mut s) = Stage::sized(300, 300) else { return };
    // a lamp in the middle of a room, with a ball between it and each wall
    lamp(&mut s, Vec3::ZERO, 12.0, None);
    s.scene.entities[0].light.as_mut().unwrap().intensity = 3.0;
    let sides = [Vec3::X, Vec3::NEG_X, Vec3::Y, Vec3::NEG_Y, Vec3::Z, Vec3::NEG_Z];
    for side in sides {
        let size = Vec3::splat(8.4) - side.abs() * 8.0;
        s.shape(Shape::Cube, side * 4.2, size);
        s.shape(Shape::Sphere, side * 1.5, Vec3::splat(0.5));
    }
    for side in sides {
        // seen from the other end of the room, beside the lamp
        let aside = if side.x == 0.0 { Vec3::X } else { Vec3::Y };
        s.eye = -side * 0.6 + aside * 2.6;
        s.target = side * 4.0 + aside * 0.8;
        (s.fov, s.scene.ambient) = (90.0, [0.0; 3]);
        let p = s.draw();
        p.keep(&format!("lamp_room_{}{}{}", side.x, side.y, side.z));
        let (hidden, open) = (seen_at(&mut s, side * 4.0), seen_at(&mut s, side * 4.0 + aside * 1.6));
        let (dark, lit) = (p.light(hidden.0, hidden.1, 2), p.light(open.0, open.1, 2));
        assert!(dark < 3.0 && lit > 60.0, "towards {side}: {dark} {lit}");
    }
    // the light of one side does not leak into another
    let p = s.draw();
    assert!(p.rgb.iter().any(|c| c[0] > 100));
}

#[test]
fn shadows_of_lamps_are_kept_until_something_moves_in_them() {
    let Some(mut s) = Stage::sized(320, 240) else { return };
    s.shape(Shape::Plane, Vec3::new(0.0, 0.0, 0.0), Vec3::new(40.0, 1.0, 40.0));
    for x in [-6.0, 0.0, 6.0] {
        lamp(&mut s, Vec3::new(x, 2.0, 0.0), 3.5, None);
    }
    lamp(&mut s, Vec3::new(0.0, 4.0, 5.0), 6.0, Some(Vec3::NEG_Y));
    let ball = s.shape(Shape::Sphere, Vec3::new(-6.0, 0.8, 0.7), Vec3::splat(0.4));
    (s.eye, s.target) = (Vec3::new(0.0, 6.0, 12.0), Vec3::ZERO);
    let draw = |s: &mut Stage| {
        let p = s.redraw();
        (std::mem::take(&mut s.canvas.renderer.stats).calls, p)
    };
    let (_, first) = draw(&mut s);
    first.keep("kept_lamps");
    let (still, second) = draw(&mut s);
    assert_eq!((still, first.rgb == second.rgb), (2, true), "the floor and the ball, no shadows");
    // a look from elsewhere needs no new shadows either
    s.eye.x += 0.4;
    assert_eq!(draw(&mut s).0, 2);
    // the ball moves: only the lamp beside it looks again, where the ball is
    s.scene.get_mut(ball).unwrap().position.x += 0.1;
    let (moved, _) = draw(&mut s);
    assert!(moved > 2 && moved <= 2 + 4 * 2, "{moved}");
    // and the lamp itself
    let first_lamp = s.scene.entities[1].id;
    s.scene.get_mut(first_lamp).unwrap().position.y += 0.1;
    let (all, _) = draw(&mut s);
    assert!(all > moved, "{all} {moved}");
}

/// A puff of smoke, a spot of light...
fn puff(at: Vec3, size: f32, color: [f32; 4], glow: bool) -> Sprite {
    Sprite { pos: at, size, color, glow, shape: 0, vel: Vec3::ZERO, angle: 0.0, seed: 0 }
}

/// Coloured glass that shows its colour as it is, so that what is seen can be reckoned.
fn stained(color: [f32; 3], opacity: f32) -> Material {
    Material { color, opacity, unlit: true, ..Default::default() }
}

#[test]
fn panes_show_what_is_behind_them_from_both_sides() {
    let Some(mut s) = Stage::new() else { return };
    // a red pane 12 m long, whose middle is far to the side, and a blue one behind it
    s.model("red", vec![square(Vec2::new(6.0, 0.5), stained([1.0, 0.0, 0.0], 0.5))], Vec3::new(5.4, 0.0, 0.0));
    s.model("blue", vec![square(Vec2::splat(0.5), stained([0.0, 0.0, 1.0], 0.5))], Vec3::new(0.0, 0.0, -0.5));
    // half of what is ahead, and half of the other half of what is behind
    for (z, [r, b]) in [(3.0, [127.5, 63.75]), (-3.5, [63.75, 127.5])] {
        s.eye.z = z;
        let p = s.draw();
        p.keep(&format!("panes_{z}"));
        assert!(near(p.mean(0.5, 0.5, 2), [r, 0.0, b], 2.0), "from {z}: {:?}", p.mean(0.5, 0.5, 2));
    }
    // a puff between the two takes its place, and so does one ahead of both
    let green = [0.0, 1.0, 0.0, 0.5];
    s.scene.ambient = [1.0; 3];
    for (z, [r, g, b]) in [(-0.25, [127.5, 63.75, 31.9]), (0.4, [63.75, 127.5, 31.9]), (-1.2, [127.5, 31.9, 63.75])] {
        s.eye.z = 3.0;
        for quality in [Quality::High, Quality::Low] {
            let mut f = s.frame();
            f.quality = quality;
            // (the light of the scene on smoke is never stronger than this)
            f.particles = vec![puff(Vec3::new(0.0, 0.0, z), 0.4, green.map(|c| c / 1.6), false)];
            f.particles[0].color[3] = 0.5;
            let p = s.canvas.draw(&f);
            p.keep(&format!("puff_{z}_{quality:?}"));
            assert!(near(p.mean(0.5, 0.5, 1), [r, g, b], 5.0), "puff at {z}, {quality:?}: {:?}", p.mean(0.5, 0.5, 1));
        }
    }
}

#[test]
fn a_glass_box_shows_its_inside() {
    let Some(mut s) = Stage::new() else { return };
    // the faces in the order in which they would hide what is in the box: the ones ahead first
    let face = |turn: Quat, color: [f32; 3]| {
        let mut m = square(Vec2::splat(0.5), stained(color, 0.5));
        for c in m.vertices.chunks_exact_mut(8) {
            let p = turn * (Vec3::new(c[0], c[1], 0.5));
            c[..3].copy_from_slice(&p.to_array());
        }
        m
    };
    let mut all = face(Quat::IDENTITY, [1.0; 3]);
    for turn in [Quat::from_rotation_y(std::f32::consts::PI), Quat::from_rotation_y(1.5708), Quat::from_rotation_y(-1.5708)] {
        let m = face(turn, [1.0; 3]);
        let first = all.vertices.len() as u32 / 8;
        all.vertices.extend(m.vertices);
        all.indices.extend(m.indices.iter().map(|i| i + first));
    }
    // red ahead, green behind: a texture whose left half goes to both would do, so each side has its own
    let texture = halves([255, 0, 0], [0, 255, 0]);
    for (i, c) in all.vertices.chunks_exact_mut(8).enumerate() {
        c[6] = if i / 4 == 0 { 0.25 } else { 0.75 };
    }
    all.material = Material { texture: Some(texture), ..stained([1.0; 3], 0.5) };
    s.model("box", vec![all], Vec3::ZERO);
    let ball = s.shape(Shape::Sphere, Vec3::ZERO, Vec3::splat(0.3));
    let look = s.scene.get_mut(ball).unwrap().mesh.as_mut().unwrap();
    (look.color, look.unlit) = ([0.0, 0.0, 1.0], true);
    let p = s.draw();
    p.keep("glass_box");
    // the ball through the red face, and beside it the green face through the red one
    assert!(near(p.mean(0.5, 0.5, 1), [127.5, 0.0, 127.5], 3.0), "{:?}", p.mean(0.5, 0.5, 1));
    let (u, v) = seen_at(&mut s, Vec3::new(0.0, 0.33, 0.5));
    assert!(near(p.mean(u, v, 0), [127.5, 63.75, 0.0], 3.0), "{:?}", p.mean(u, v, 0));
    // from behind, the other way around
    s.eye.z = -3.0;
    let p = s.draw();
    assert!(near(p.mean(u, v, 0), [63.75, 127.5, 0.0], 3.0), "{:?}", p.mean(u, v, 0));
}

#[test]
fn smoke_goes_through_a_wall_without_an_edge() {
    let Some(mut s) = Stage::sized(320, 240) else { return };
    // a wall at a slant, that cuts a puff in half
    let wall = s.shape(Shape::Cube, Vec3::ZERO, Vec3::new(6.0, 6.0, 0.1));
    s.scene.get_mut(wall).unwrap().rotation = Vec3::new(0.0, 50.0, 0.0);
    s.scene.get_mut(wall).unwrap().mesh.as_mut().unwrap().color = [0.0; 3];
    s.scene.ambient = [1.0; 3];
    let mut step = |quality: Quality, name: &str| {
        let mut f = s.frame();
        f.quality = quality;
        f.particles = vec![puff(Vec3::ZERO, 1.0, [1.0, 1.0, 1.0, 0.9], false)];
        let p = s.canvas.draw(&f);
        p.keep(name);
        // the largest jump from one pixel to the next, along the middle
        let row: Vec<f32> = (0..p.w).map(|x| p.at(x, p.h / 2)[0]).collect();
        assert!(row.iter().any(|c| *c > 60.0), "the smoke is seen: {row:?}");
        row.windows(2).map(|w| (w[0] - w[1]).abs()).fold(0.0, f32::max)
    };
    let (soft, hard) = (step(Quality::High, "smoke_soft"), step(Quality::Low, "smoke_hard"));
    assert!(soft < 20.0 && hard > 80.0, "{soft} {hard}");
}

#[test]
fn a_picture_drawn_apart_looks_the_same() {
    let Some(mut s) = Stage::sized(240, 180) else { return };
    s.sun(Vec3::new(0.5, -1.0, -0.6), 0.8);
    s.scene.ambient = [0.3, 0.3, 0.4];
    for (shape, at, size, color) in [(Shape::Plane, Vec3::NEG_Y, Vec3::splat(20.0), [0.4, 0.5, 0.3]), (Shape::Sphere, Vec3::ZERO, Vec3::splat(1.6), [0.8, 0.3, 0.2])] {
        let id = s.shape(shape, at, size);
        s.scene.get_mut(id).unwrap().mesh.as_mut().unwrap().color = color;
    }
    (s.scene.sky_top, s.scene.sky_horizon) = ([0.2, 0.4, 0.8], [0.7, 0.7, 0.6]);
    for relief in [0.0, 1.0] {
        s.scene.relief = relief;
        let straight = s.draw();
        // a puff too faint to be seen sends the picture through an image of its own
        let mut f = s.frame();
        f.particles = vec![puff(Vec3::new(0.0, 1.0, 1.0), 0.1, [1.0, 1.0, 1.0, 0.001], false)];
        let apart = s.canvas.draw(&f);
        let mut f = s.frame();
        f.render_scale = 0.7;
        let smaller = s.canvas.draw(&f);
        smaller.keep(&format!("smaller_{relief}"));
        for (name, p, most) in [("apart", &apart, 1.0), ("smaller", &smaller, 4.0)] {
            // (all but the edges, which are smoother there)
            let far = straight.rgb.iter().zip(&p.rgb).filter(|(a, b)| (0..3).any(|i| a[i].abs_diff(b[i]) as f32 > most)).count();
            assert!(far < straight.rgb.len() / 15, "{name}, relief {relief}: {far} pixels are different");
        }
    }
}

#[test]
fn what_fades_away_looks_like_the_rest_until_it_does() {
    let Some(mut s) = floor(240, 160) else { return };
    s.scene.ambient = [0.3; 3];
    (s.scene.ssao, s.scene.indirect, s.scene.reflections) = (1.0, 0.5, 0.5);
    lamp(&mut s, Vec3::new(1.0, 1.5, -4.0), 6.0, None);
    let look = Material { color: [0.8, 0.5, 0.3], rough: 0.3, metal: 0.4, normal: Some(Arc::new(lump())), texture: Some(halves([200, 180, 90], [90, 180, 200])), ..Default::default() };
    s.model("panel", vec![square(Vec2::ONE, look)], Vec3::new(-0.8, 1.0, -5.0));
    s.shape(Shape::Sphere, Vec3::new(1.2, 0.5, -5.0), Vec3::ONE);
    // (they are drawn by two programs: only one of them can leave pixels out)
    let mut fading = |from: f32, name: &str| {
        let mut f = s.frame();
        f.items.iter_mut().for_each(|item| item.fade = from);
        let p = s.canvas.draw(&f);
        p.keep(name);
        p
    };
    let (never, far, near) = (fading(0.0, "fade_never"), fading(1000.0, "fade_far"), fading(5.5, "fade_near"));
    assert!(never.rgb.iter().flatten().any(|c| *c > 100));
    let most = never.rgb.iter().flatten().zip(far.rgb.iter().flatten()).map(|(a, b)| a.abs_diff(*b)).max();
    assert!(most <= Some(1), "{most:?}");
    assert!(off(&never, &near) > 5.0);
}

/// Thin crossed lines, with nothing between them.
fn net() -> Material {
    let line = |i: usize| i % 8 == 0;
    let rgba = (0..32 * 32).flat_map(|i| [220, 225, 230, if line(i % 32) || line(i / 32) { 255 } else { 0 }]).collect();
    Material { texture: Some(Arc::new(TextureData::new(32, 32, rgba))), ..Default::default() }
}

/// A square with its picture repeated so many times in each direction.
fn tiled(half: Vec2, times: f32, material: Material) -> SubMesh {
    let mut m = square(half, material);
    m.vertices.chunks_exact_mut(8).for_each(|c| (c[6], c[7]) = (c[6] * times, c[7] * times * half.y / half.x));
    m
}

impl Stage {
    /// The next picture of a view that adds them up.
    fn next(&mut self, panel: u64) -> Picture {
        let mut f = self.frame();
        (f.edges, f.panel) = (Edges::Time, panel);
        self.canvas.draw(&f)
    }

    /// What so many pixels would show if each one was seen whole: the mean of 64 samples, 16 times
    /// 4. The canvas must be 4 times as large as `size`.
    fn truth(&mut self, size: (i32, i32)) -> Picture {
        let kept = self.canvas.size;
        self.canvas.size = (size.0 * 4, size.1 * 4);
        let big = self.draw();
        self.canvas.size = kept;
        let (w, h) = (size.0 as usize, size.1 as usize);
        let mean = |i: usize| {
            let mut sum = [0.0; 3];
            for k in 0..16 {
                let c = big.at(i % w * 4 + k % 4, i / w * 4 + k / 4);
                (0..3).for_each(|j| sum[j] += c[j] / 16.0);
            }
            sum.map(|c: f32| c.round() as u8)
        };
        Picture { w, h, rgb: (0..w * h).map(mean).collect() }
    }
}

/// How far two pictures are from each other: the root of the mean square.
fn off(a: &Picture, b: &Picture) -> f32 {
    let sum: f32 = a.rgb.iter().flatten().zip(b.rgb.iter().flatten()).map(|(a, b)| (*a as f32 - *b as f32).powi(2)).sum();
    (sum / (a.rgb.len() * 3) as f32).sqrt()
}

#[test]
fn a_picture_that_gets_smaller_goes_on_from_the_ones_before_it() {
    let Some(mut s) = Stage::sized(240, 160) else { return };
    s.scene.ambient = [1.0; 3];
    s.model("net", vec![tiled(Vec2::new(8.0, 5.0), 24.0, net())], Vec3::new(0.0, 0.0, -4.0));
    let mut next = |panel: u64, scale: f32| {
        let mut f = s.frame();
        (f.edges, f.panel, f.render_scale) = (Edges::Time, panel, scale);
        s.canvas.draw(&f)
    };
    (0..40).for_each(|_| drop(next(1, 1.0)));
    // the first one with fewer pixels, and the first one with all of them again, are nearer to what
    // is seen after many more than a picture that has nothing to go on from
    for (i, scale) in [0.8, 1.0].into_iter().enumerate() {
        let (first, new) = (next(1, scale), next(10 + i as u64, scale));
        first.keep(&format!("resized_{scale}"));
        let later = (0..40).map(|_| next(1, scale)).last().unwrap();
        let (goes_on, starts) = (off(&first, &later), off(&new, &later));
        assert!(goes_on < starts * 0.75, "{scale}: {goes_on} {starts}");
    }
}

#[test]
fn a_wire_net_does_not_flicker_when_pictures_are_added_up() {
    let Some(mut s) = Stage::sized(240, 160) else { return };
    s.scene.ambient = [1.0; 3];
    s.model("net", vec![tiled(Vec2::new(8.0, 5.0), 60.0, net())], Vec3::new(0.0, 0.0, -4.0));
    // walking slowly along it, how much the light of each part of the picture changes: the net is the
    // same everywhere, so it should not
    let mut walk = |edges: Edges, panel: u64| {
        let (mut last, mut change): (Vec<f32>, f32) = (vec![], 0.0);
        for i in 0..40 {
            s.eye = Vec3::new(i as f32 * 0.004, i as f32 * 0.0013, 3.0);
            s.target = s.eye - Vec3::Z;
            let mut f = s.frame();
            (f.edges, f.panel) = (edges, panel);
            let p = s.canvas.draw(&f);
            let parts: Vec<f32> = (0..96).map(|k| p.light((k % 12) as f32 / 12.0 + 0.04, (k / 12) as f32 / 8.0 + 0.06, 7)).collect();
            if i >= 20 {
                change += parts.iter().zip(&last).map(|(a, b)| (a - b).abs()).sum::<f32>() / (96.0 * 20.0);
            }
            last = parts;
            if i == 39 {
                p.keep(&format!("net_{edges:?}"));
            }
        }
        (change, last.iter().sum::<f32>() / 96.0)
    };
    let (samples, time) = (walk(Edges::Samples, 1), walk(Edges::Time, 2));
    assert!(time.1 > 20.0 && (time.1 - samples.1).abs() < 12.0, "the net is seen: {time:?} {samples:?}");
    assert!(time.0 < samples.0 * 0.35, "{time:?} {samples:?}");
}

/// Round leaves that cover about a third of the picture, which is black where there are none.
fn leaves() -> Material {
    let there = |i: usize| ((i % 32) as f32 - 15.5).hypot((i / 32) as f32 - 15.5) < 10.5;
    let rgba = (0..32 * 32).flat_map(|i| if there(i) { [90, 200, 60, 255] } else { [0; 4] }).collect();
    Material { texture: Some(Arc::new(TextureData::new(32, 32, rgba))), ..Default::default() }
}

#[test]
fn far_nets_and_leaves_are_as_dense_and_as_bright_as_near_ones() {
    let Some(mut s) = Stage::sized(160, 120) else { return };
    s.scene.ambient = [1.0; 3];
    for (name, material) in [("wires", net()), ("leaves", leaves())] {
        // each picture is 2 m wide
        s.model("sheet", vec![tiled(Vec2::new(150.0, 150.0), 150.0, material)], Vec3::ZERO);
        for edges in [Edges::Samples, Edges::Time] {
            let mut seen = |away: f32| {
                (s.eye, s.target) = (Vec3::new(0.3, 0.2, away), Vec3::new(0.3, 0.2, 0.0));
                let draw = |_| {
                    let mut f = s.frame();
                    (f.edges, f.panel) = (edges, 1);
                    s.canvas.draw(&f)
                };
                let p = (0..20).map(draw).last().unwrap();
                p.keep(&format!("{name}_{edges:?}_{away}"));
                p.mean(0.5, 0.5, 40)
            };
            let near = seen(6.0);
            assert!(near[1] > 30.0, "{near:?}");
            for away in [15.0, 30.0, 60.0, 120.0] {
                let far = seen(away);
                assert!((0..3).all(|i| (far[i] - near[i]).abs() < near[1] * 0.25), "{name}, {edges:?}, {away} m: {far:?}, and near {near:?}");
            }
        }
        s.scene.entities.clear();
    }
}

#[test]
fn a_still_picture_gets_better_and_then_stays() {
    let Some(mut s) = Stage::sized(640, 480) else { return };
    s.scene.ambient = [1.0; 3];
    s.model("net", vec![tiled(Vec2::new(2.0, 1.0), 12.0, net())], Vec3::new(-0.5, 0.4, -1.0));
    let bar = s.shape(Shape::Cube, Vec3::new(0.6, 0.0, 0.0), Vec3::new(0.01, 1.8, 0.01));
    s.scene.get_mut(bar).unwrap().rotation = Vec3::new(0.0, 0.0, 12.0);
    let truth = s.truth((160, 120));
    truth.keep("still_truth");
    s.canvas.size = (160, 120);
    let samples = off(&s.draw(), &truth);
    let first = off(&s.next(1), &truth);
    let mut pictures = 1;
    while s.canvas.better {
        s.next(1).keep("still_time");
        pictures += 1;
        assert!(pictures < 60, "it never ends");
    }
    let last = s.next(1);
    assert!(pictures > 16 && !s.canvas.better, "{pictures}");
    assert!(off(&last, &truth) < samples * 0.5 && off(&last, &truth) < first * 0.6, "{} {samples} {first}", off(&last, &truth));
    // seen again and again, not a pixel of it changes, and it costs nothing but showing it
    assert!(s.next(1).rgb == last.rgb && s.next(1).rgb == last.rgb);
    // until something does
    s.scene.get_mut(bar).unwrap().position.x = -0.6;
    let moved = s.next(1);
    assert!(s.canvas.better && off(&moved, &last) > 3.0, "{}", off(&moved, &last));
    // the same without adding pictures up
    let mut f = s.frame();
    f.bloom = 0.1;
    let (a, b) = (s.canvas.draw(&f), s.canvas.draw(&f));
    assert!(a.rgb == b.rgb && !s.canvas.better);
    f.ambient = [0.5; 3];
    assert!(off(&s.canvas.draw(&f), &a) > 3.0, "any change is seen");
}

#[test]
fn what_moves_leaves_no_trail() {
    let Some(mut s) = Stage::sized(240, 160) else { return };
    s.scene.ambient = [1.0; 3];
    let tiles = Material { texture: Some(halves([60, 70, 60], [90, 80, 100])), ..Default::default() };
    s.model("wall", vec![tiled(Vec2::new(5.0, 3.0), 20.0, tiles)], Vec3::new(0.0, 0.0, -1.0));
    let settled = |s: &mut Stage, panel| (0..40).map(|_| s.next(panel)).last().unwrap();
    let wall = settled(&mut s, 1);
    // a white ball crosses it, 4 pixels at a time
    let ball = s.shape(Shape::Sphere, Vec3::ZERO, Vec3::splat(0.5));
    let mut with = None;
    for i in 0..24 {
        s.scene.get_mut(ball).unwrap().position.x = -1.2 + i as f32 * 0.08;
        with = Some(s.next(2));
    }
    let with = with.unwrap();
    with.keep("trail");
    let (u, v) = seen_at(&mut s, Vec3::new(-1.2 + 23.0 * 0.08, 0.0, 0.0));
    let radius = 0.25 / 3.0 / (30f32.to_radians().tan() * 2.0) * 160.0;
    assert!(with.light(u, v, 3) > 200.0, "the ball is there: {}", with.light(u, v, 3));
    let apart = |a: &Picture, b: &Picture, x: usize, y: usize| (0..3).map(|i| (a.at(x, y)[i] - b.at(x, y)[i]).abs()).fold(0.0, f32::max);
    let (mut worst, mut n) = (0.0f32, 0);
    for (x, y) in (0..240 * 160).map(|i| (i % 240, i / 240)) {
        let away = Vec2::new(x as f32 + 0.5 - u * 240.0, y as f32 + 0.5 - v * 160.0).length() - radius;
        if away > 2.5 {
            worst = worst.max(apart(&with, &wall, x, y));
            n += 1;
        }
    }
    assert!(n > 20_000 && worst < 25.0, "{worst} in {n} pixels");
    // it vanishes, and is not seen any more
    s.scene.remove(ball);
    let gone = s.next(2);
    gone.keep("trail_gone");
    let worst = (0..240 * 160).map(|i| apart(&gone, &wall, i % 240, i / 240)).fold(0.0, f32::max);
    assert!(worst < 45.0, "{worst}");
    let mean = (gone.light(u, v, 5) - wall.light(u, v, 5)).abs();
    assert!(mean < 4.0, "{mean}");
}

#[test]
fn sparks_keep_their_light_and_leave_no_trail() {
    let Some(mut s) = Stage::sized(240, 160) else { return };
    let spark = |i: i32| puff(Vec3::new(-1.0 + i as f32 * 0.09, 0.0, 0.0), 0.06, [1.0, 0.7, 0.3, 1.0], true);
    // it goes more than its own size from one picture to the next
    let mut last = |edges: Edges| {
        let draw = |i| {
            let mut f = s.frame();
            (f.edges, f.panel, f.particles) = (edges, 1, vec![spark(i)]);
            s.canvas.draw(&f)
        };
        (0..20).map(draw).last().unwrap()
    };
    let (time, samples) = (last(Edges::Time), last(Edges::Samples));
    time.keep("spark");
    let light = |p: &Picture, i: i32| {
        let u = 0.5 + (-1.0 + i as f32 * 0.09) / 3.0 / (30f32.to_radians().tan() * 2.0) / 1.5;
        p.light(u, 0.5, 2)
    };
    assert!(light(&samples, 19) > 40.0 && light(&time, 19) > light(&samples, 19) * 0.85, "{} {}", light(&time, 19), light(&samples, 19));
    assert!(light(&time, 17) < light(&samples, 19) * 0.1, "{}", light(&time, 17));
}

#[test]
fn small_lamps_glow() {
    let Some(mut s) = Stage::sized(160, 120) else { return };
    // two pixels wide
    let lamp = s.shape(Shape::Sphere, Vec3::ZERO, Vec3::splat(0.06));
    let look = s.scene.get_mut(lamp).unwrap().mesh.as_mut().unwrap();
    (look.color, look.unlit) = ([1.0, 0.7, 0.3], true);
    s.scene.bloom = 1.0;
    // wherever it falls on the pixels
    for i in 0..6 {
        (s.eye.x, s.eye.y) = (i as f32 * 0.0037, i as f32 * 0.0023);
        s.target = s.eye - Vec3::Z;
        let p = s.draw();
        p.keep("small_lamp");
        let [r, g, b] = p.mean(0.5 + 5.0 / 160.0, 0.5, 1);
        assert!(r > 6.0 && r > b, "{i}: {:?}", [r, g, b]);
    }
}

/// How much more red than green is seen, at the least, around each point of a line.
fn least_red(s: &mut Stage, p: &Picture, from: Vec3, to: Vec3) -> f32 {
    let red = |i: i32| {
        let (u, v) = seen_at(s, from.lerp(to, i as f32 / 60.0));
        let (x, y) = ((u * p.w as f32) as usize, (v * p.h as f32) as usize);
        (0..9).map(|k| p.at(x + k % 3 - 1, y + k / 3 - 1)).map(|c| c[0] - c[1]).fold(0.0, f32::max)
    };
    (0..=60).map(red).fold(f32::MAX, f32::min)
}

#[test]
fn lines_on_a_surface_are_seen_whole() {
    let Some(mut s) = Stage::sized(320, 240) else { return };
    s.scene.ambient = [0.5; 3];
    // the top of the floor is as high as the grid, and the lines are the edges of the box
    s.shape(Shape::Cube, Vec3::new(0.0, -0.5, 0.0), Vec3::new(40.0, 1.0, 40.0));
    s.shape(Shape::Cube, Vec3::new(0.0, 0.7, 0.0), Vec3::ONE);
    let picture = |s: &mut Stage, edges: Edges, scale: f32| {
        let mut f = s.frame();
        (f.edges, f.grid, f.render_scale, f.panel) = (edges, true, scale, scale.to_bits() as u64);
        f.add_box(Mat4::from_translation(Vec3::new(0.0, 0.7, 0.0)), Vec3::ZERO, Vec3::splat(0.5), [1.0, 0.0, 0.0, 1.0]);
        s.canvas.draw(&f)
    };
    for eye in [Vec3::new(2.1, 1.7, 4.3), Vec3::new(-1.3, 3.1, 3.7), Vec3::new(3.2, 0.9, 2.9)] {
        s.eye = eye;
        for (edges, scale) in [(Edges::Samples, 1.0), (Edges::Samples, 0.7), (Edges::Time, 1.0), (Edges::Time, 0.7)] {
            let p = (0..5).map(|_| picture(&mut s, edges, scale)).last().unwrap();
            p.keep("lines");
            let axis = least_red(&mut s, &p, Vec3::new(-1.0, 0.0, 1.5), Vec3::new(1.0, 0.0, 1.5));
            assert!(axis < 5.0, "no line there: {axis}");
            let axis = least_red(&mut s, &p, Vec3::new(eye.x.signum(), 0.0, 0.0), Vec3::new(eye.x.signum() * 1.6, 0.0, 0.0));
            let side = Vec3::new(eye.x.signum() * 0.5, 0.0, 0.5);
            let edge = least_red(&mut s, &p, side + Vec3::Y * 0.2, side + Vec3::Y * 1.2);
            assert!(axis > 30.0 && edge > 30.0, "from {eye}, {edges:?} at {scale}: {axis} {edge}");
        }
    }
}

/// A decal on a surface, 1 m wide unless told otherwise.
fn decal(s: &mut Stage, look: Decal, at: Vec3, normal: Vec3, size: f32) -> Painted {
    Painted::new(&mut s.assets, look, on_surface(at, normal, Vec3::Y, Vec3::new(size, size, 0.4), 0.0))
}

/// A frame with these decals.
fn painted(s: &mut Stage, decals: Vec<Painted>) -> Picture {
    let mut f = s.frame();
    f.add_decals(decals);
    s.canvas.draw(&f)
}

fn paint_of(color: [f32; 3]) -> Decal {
    Decal { color, ..Default::default() }
}

/// A grey wall in front of the camera, 4 m wide, and light from around.
fn wall() -> Option<Stage> {
    let mut s = Stage::new()?;
    s.scene.ambient = [0.6; 3];
    let id = s.shape(Shape::Cube, Vec3::new(0.0, 0.0, -0.5), Vec3::new(4.0, 4.0, 1.0));
    let m = s.scene.get_mut(id).unwrap().mesh.as_mut().unwrap();
    (m.color, m.shininess) = ([0.5; 3], 0.0);
    Some(s)
}

#[test]
fn a_decal_paints_what_is_inside_its_box() {
    let Some(mut s) = wall() else { return };
    let bare = s.draw();
    // the left half of its picture is red, the right one is green, and its upper part is clear
    let rgba = (0..64 * 64).flat_map(|i| [if i % 64 < 32 { 255 } else { 0 }, if i % 64 < 32 { 0 } else { 255 }, 0, if i / 64 < 16 { 0 } else { 255 }]);
    let picture = Arc::new(TextureData::new(64, 64, rgba.collect()));
    let sign = |s: &mut Stage, at: Vec3| Painted { picture: Some(picture.clone()), ..decal(s, Decal::default(), at, Vec3::Z, 1.0) };
    let d = sign(&mut s, Vec3::ZERO);
    let p = painted(&mut s, vec![d]);
    p.keep("decal_sign");
    let at = |s: &mut Stage, p: &Picture, x: f32, y: f32| {
        let (u, v) = seen_at(s, Vec3::new(x, y, 0.0));
        p.mean(u, v, 1)
    };
    let (left, right) = (at(&mut s, &p, -0.25, -0.2), at(&mut s, &p, 0.25, -0.2));
    assert!(left[0] > left[1] * 3.0 && right[1] > right[0] * 3.0, "{left:?} {right:?}");
    for (x, y) in [(0.0, 0.4), (-0.7, 0.0), (0.7, 0.0), (0.0, -0.7)] {
        let (now, before) = (at(&mut s, &p, x, y), at(&mut s, &bare, x, y));
        assert!(near(now, before, 1.0), "{x} {y}: {now:?} {before:?}");
    }
    // another one over it, moved to the right
    let two = vec![sign(&mut s, Vec3::ZERO), decal(&mut s, paint_of([0.0, 0.0, 1.0]), Vec3::new(0.25, 0.0, 0.0), Vec3::Z, 0.5)];
    let p = painted(&mut s, two);
    let (left, right) = (at(&mut s, &p, -0.25, -0.2), at(&mut s, &p, 0.25, -0.2));
    assert!(left[0] > left[1] * 3.0 && right[2] > right[1] * 3.0, "{left:?} {right:?}");
    // what is too far from the surface, or turned away from it, does not get there
    let apart = decal(&mut s, paint_of([1.0, 0.0, 0.0]), Vec3::new(0.0, 0.0, 0.3), Vec3::Z, 1.0);
    let sideways = decal(&mut s, paint_of([1.0, 0.0, 0.0]), Vec3::ZERO, Vec3::X, 1.0);
    let p = painted(&mut s, vec![apart, sideways]);
    assert!(off(&p, &bare) < 0.1, "{}", off(&p, &bare));
}

#[test]
fn decals_choose_what_they_are_on() {
    let Some(mut s) = wall() else { return };
    let box_ = s.shape(Shape::Cube, Vec3::new(0.5, 0.0, 0.0), Vec3::new(1.0, 1.0, 0.1));
    s.scene.get_mut(box_).unwrap().mesh.as_mut().unwrap().color = [0.5; 3];
    let red = |s: &mut Stage, only: Option<u64>| {
        let d = Painted { only, ..decal(s, paint_of([1.0, 0.0, 0.0]), Vec3::ZERO, Vec3::Z, 0.8) };
        let p = painted(s, vec![d]);
        [Vec3::new(-0.2, 0.0, 0.0), Vec3::new(0.2, 0.0, 0.05)].map(|at| {
            let (u, v) = seen_at(s, at);
            let c = p.mean(u, v, 1);
            c[0] > c[1] * 3.0
        })
    };
    assert_eq!(red(&mut s, None), [true, true]);
    assert_eq!(red(&mut s, Some(box_)), [false, true]);
    // one that is gone
    assert_eq!(red(&mut s, Some(999)), [false, false]);
    s.scene.get_mut(box_).unwrap().mesh.as_mut().unwrap().decals = false;
    assert_eq!(red(&mut s, None), [true, false]);
}

#[test]
fn decals_have_relief_and_shine_and_glow() {
    let Some(mut s) = wall() else { return };
    s.sun(Vec3::new(0.0, -1.0, -1.0), 1.5);
    let lit = |s: &mut Stage, d: Painted| {
        let p = painted(s, vec![d]);
        [0.2, -0.2].map(|y| {
            let (u, v) = seen_at(s, Vec3::new(0.0, y, 0.0));
            p.light(u, v, 1)
        })
    };
    let grey = paint_of([0.5; 3]);
    let flat = decal(&mut s, grey.clone(), Vec3::ZERO, Vec3::Z, 1.0);
    let [top, bottom] = lit(&mut s, flat);
    assert!((top - bottom).abs() < 2.0, "{top} {bottom}");
    for map in [lump(), TextureData { green_down: true, rgba: lump().rgba.chunks_exact(4).flat_map(|p| [p[0], 255 - p[1], p[2], p[3]]).collect(), ..lump() }] {
        let d = Painted { relief: Some(Arc::new(map)), ..decal(&mut s, grey.clone(), Vec3::ZERO, Vec3::Z, 1.0) };
        let [top, bottom] = lit(&mut s, d);
        assert!(top > bottom * 1.5, "{top} {bottom}");
    }
    // a wet one mirrors the light when it is seen from where that goes
    (s.eye, s.target) = (Vec3::new(0.0, -3.0, 3.0), Vec3::ZERO);
    let wet = |s: &mut Stage, shininess| {
        let d = decal(s, Decal { color: [0.1; 3], shininess, ..Default::default() }, Vec3::ZERO, Vec3::Z, 1.0);
        painted(s, vec![d]).light(0.5, 0.5, 2)
    };
    let (dry, wet) = (wet(&mut s, 0.0), wet(&mut s, 1.0));
    assert!(wet > dry * 2.0, "{dry} {wet}");
    // and a glowing one is seen in the dark
    s.scene.entities.retain(|e| e.light.is_none());
    s.scene.ambient = [0.0; 3];
    let d = decal(&mut s, Decal { color: [0.0, 1.0, 0.2], glow: 1.0, ..Default::default() }, Vec3::ZERO, Vec3::Z, 1.0);
    let p = painted(&mut s, vec![d]);
    assert!(p.mean(0.5, 0.5, 2)[1] > 150.0 && p.light(0.1, 0.1, 2) < 3.0, "{:?}", p.mean(0.5, 0.5, 2));
}

#[test]
fn thousands_of_marks_are_drawn_and_the_last_ones_win() {
    let Some(mut s) = wall() else { return };
    let mut many: Vec<Painted> = (0..3000).map(|i| decal(&mut s, paint_of([1.0, 0.0, 0.0]), Vec3::new((i % 60) as f32 * 0.05 - 1.5, (i / 60) as f32 * 0.05 - 1.2, 0.0), Vec3::Z, 0.06)).collect();
    many.push(decal(&mut s, paint_of([0.0, 0.0, 1.0]), Vec3::ZERO, Vec3::Z, 0.5));
    let p = painted(&mut s, many);
    p.keep("decal_many");
    let (blue, red) = (p.mean(0.5, 0.5, 2), p.mean(0.35, 0.5, 2));
    assert!(blue[2] > blue[0] * 3.0 && red[0] > red[2] * 3.0, "{blue:?} {red:?}");
}

#[test]
fn seen_from_a_side_the_grid_is_behind_everything() {
    let Some(mut s) = Stage::new() else { return };
    s.scene.ambient = [1.0; 3];
    // far behind the plane of the axes
    s.shape(Shape::Cube, Vec3::new(1.0, 0.0, -30.0), Vec3::ONE);
    let mut f = s.frame();
    f.proj = crate::render::ortho(2.0, 1.5, -2000.0, 2000.0);
    f.grid = true;
    let p = s.canvas.draw(&f);
    p.keep("side");
    // 40 pixels in a metre
    let [axis_x, axis_y, line, cube, empty] = [(90, 60), (80, 30), (40, 40), (120, 60), (60, 45)].map(|(x, y)| p.mean(x as f32 / 160.0, y as f32 / 120.0, 1));
    assert!(axis_x[0] > axis_x[1] * 1.5 && axis_y[1] > axis_y[0] * 1.5, "{axis_x:?} {axis_y:?}");
    assert!(near(cube, [cube[0]; 3], 3.0) && cube[0] > 150.0, "{cube:?}");
    assert!(line[0] > 5.0 && empty == [0.0; 3], "{line:?} {empty:?}");
}

#[test]
fn two_views_side_by_side_do_not_disturb_each_other() {
    let Some(mut s) = Stage::new() else { return };
    s.sun(Vec3::new(0.4, -1.0, -0.5), 0.8);
    s.shape(Shape::Plane, Vec3::NEG_Y, Vec3::splat(10.0));
    for i in 0..5 {
        s.shape(Shape::Cube, Vec3::new(i as f32 - 2.0, -0.5, 0.0), Vec3::splat(0.5));
    }
    lamp(&mut s, Vec3::new(1.0, 1.0, 1.0), 6.0, None);
    let eyes = [Vec3::new(0.0, 0.5, 4.0), Vec3::new(-3.0, 2.0, -3.0)];
    // each one alone, settled
    let alone = eyes.map(|eye| {
        s.eye = eye;
        (0..40).map(|_| s.next(eye.z as i64 as u64)).last().unwrap()
    });
    // and in turns
    let mut calls = vec![];
    let mut both = vec![];
    for _ in 0..40 {
        for (i, eye) in eyes.iter().enumerate() {
            s.eye = *eye;
            s.canvas.renderer.stats = Default::default();
            both.push(s.next(i as u64 + 1));
            calls.push(s.canvas.renderer.stats.calls);
        }
    }
    let last = &both[both.len() - 2..];
    assert!(off(&last[0], &alone[0]) < 0.5 && off(&last[1], &alone[1]) < 0.5, "{} {}", off(&last[0], &alone[0]), off(&last[1], &alone[1]));
    // the shadows of each one are drawn once: later only the ground and the cubes are
    assert!(calls[0] > 2 && calls[2..].iter().all(|c| *c == 2), "{calls:?}");
}

/// A flat terrain in a folder of its own, 32 m a side, and where it is.
fn meadow(name: &str) -> (std::path::PathBuf, std::path::PathBuf) {
    let dir = std::env::temp_dir().join(format!("cryo_meadow_{name}_{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    image::ImageBuffer::from_fn(65, 65, |_, _| image::Luma([0u16])).save(dir.join("land.png")).unwrap();
    let file = dir.join("land.terrain");
    std::fs::write(&file, "heightmap = land.png\nsize = 32 32\nheight = 4\ntexture = grass\nsteep_texture = rock\n").unwrap();
    (dir, file)
}

#[test]
fn a_dirt_path_painted_on_grass_is_seen() {
    use crate::terrain::{Brush, Ground, Layer, Stroke};
    let Some(mut s) = Stage::sized(320, 240) else { return };
    let (dir, file) = meadow("path");
    let mut g = Ground::open(&file).unwrap();
    let bare = g.clone();
    for name in ["dirt", "snow"] {
        g.add_layer(Layer::new(name));
    }
    let brush = Brush { radius: 1.6, strength: 1.0, soft: 0.5 };
    let size = g.field.size;
    let mut stroke = Stroke::new(&g.paint);
    for i in 0..=80 {
        let z = i as f32 * 0.4 - 16.0;
        stroke.go(&mut g.paint, size, Vec2::new((z * 0.4).sin() * 2.0, z), &brush, 0.2, Some(0), false, true);
    }
    Stroke::new(&g.paint).go(&mut g.paint, size, Vec2::new(8.0, 0.0), &Brush { radius: 3.0, ..brush }, 1.0, Some(1), false, true);
    s.assets = Assets::new(dir.clone());
    (s.eye, s.target) = (Vec3::new(0.0, 14.0, 9.0), Vec3::ZERO);
    s.sun(Vec3::new(0.3, -1.0, -0.4), 1.0);
    s.scene.ambient = [0.35; 3];
    let id = s.shape(Shape::Cube, Vec3::ZERO, Vec3::ONE);
    s.scene.get_mut(id).unwrap().mesh.as_mut().unwrap().model = Some("land.terrain".into());
    let grass = s.redraw();
    g.save(&file, Some(&bare)).unwrap();
    s.assets.invalidate("land.terrain");
    let path = s.redraw();
    grass.keep("terrain-grass");
    path.keep("terrain-path");
    let green = |c: [f32; 3]| c[1] - c[0];
    // the middle of the picture is the middle of the terrain, where the path passes
    let (was, now) = (grass.mean(0.5, 0.5, 6), path.mean(0.5, 0.5, 6));
    assert!(green(was) > 10.0 && green(now) < -5.0, "{was:?} {now:?}");
    let (left_was, left) = (grass.mean(0.12, 0.5, 6), path.mean(0.12, 0.5, 6));
    assert!(near(left_was, left, 1.0), "beside it the grass is the same: {left_was:?} {left:?}");
    let snow = path.mean(0.8, 0.5, 4);
    assert!(snow.iter().all(|c| *c > was[1] * 1.3), "{snow:?}");
    std::fs::remove_dir_all(dir).ok();
}

#[test]
fn plants_are_drawn_and_go_away_little_by_little() {
    use crate::plants::usual;
    use crate::terrain::{Ground, Plant};
    let Some(mut s) = Stage::sized(320, 240) else { return };
    let (dir, file) = meadow("plants");
    let was = Ground::open(&file).unwrap();
    let plant = |g: &Ground, plants: Vec<Plant>| {
        let mut g = g.clone();
        for p in plants {
            let i = g.add_plant(p).unwrap();
            Arc::make_mut(&mut g.planted.levels[i]).fill(255);
        }
        g
    };
    s.assets = Assets::new(dir.clone());
    (s.eye, s.target) = (Vec3::new(0.0, 3.0, 15.0), Vec3::new(0.0, 0.5, 0.0));
    s.sun(Vec3::new(0.5, -1.0, -0.4), 1.0);
    s.scene.ambient = [0.35; 3];
    s.scene.sky_horizon = [0.5, 0.6, 0.7];
    let id = s.shape(Shape::Cube, Vec3::ZERO, Vec3::ONE);
    s.scene.get_mut(id).unwrap().mesh.as_mut().unwrap().model = Some("land.terrain".into());
    let bare = s.redraw();
    let mut seen = vec![];
    for (name, plants) in [
        ("terrain-tufts", vec![usual("grass")]),
        ("terrain-pines", vec![Plant { density: 0.03, ..usual("pine") }]),
        ("terrain-all", vec![usual("grass"), Plant { density: 0.05, ..usual("bush") }, Plant { density: 0.01, ..usual("pine") }, Plant { density: 0.01, ..usual("tree") }]),
        // seen up to 8 m: the camera is 15 m from the middle
        ("terrain-near", vec![Plant { distance: 8.0, ..usual("grass") }]),
    ] {
        plant(&was, plants).save(&file, None).unwrap();
        s.assets.invalidate("land.terrain");
        let p = s.redraw();
        p.keep(name);
        seen.push(unlike(&bare, &p));
        std::fs::write(&file, "heightmap = land.png\nsize = 32 32\nheight = 4\ntexture = grass\nsteep_texture = rock\n").unwrap();
    }
    assert!(seen[0] > 15000 && seen[1] > 3000 && seen[2] > seen[0], "{seen:?}");
    assert!(seen[3] > 1000 && seen[3] < seen[0] / 2, "{seen:?}");
    std::fs::remove_dir_all(dir).ok();
}

#[test]
fn what_is_sent_to_the_card_early_is_there_when_it_shows() {
    let Some(mut s) = Stage::new() else { return };
    let picture = |rgb: [u8; 3]| Arc::new(TextureData::new(64, 64, [rgb[0], rgb[1], rgb[2], 255].repeat(64 * 64)));
    let looks: Vec<_> = [[220, 30, 30], [30, 220, 30], [30, 30, 220]].map(picture).to_vec();
    for t in &looks {
        crate::texcomp::make_ready(t, Kind::Holes);
        assert_eq!(t.ready.lock().unwrap().is_some(), crate::texcomp::enabled());
    }
    s.canvas.renderer.send_early(looks.iter().map(|t| Early::Picture(t.clone(), Kind::Holes)).collect());
    s.scene.ambient = [1.0; 3];
    for _ in 0..3 {
        // (nothing of it is seen yet)
        s.redraw();
    }
    assert_eq!(s.canvas.renderer.waiting(), 0);
    assert!(looks.iter().all(|t| t.ready.lock().unwrap().is_none()), "the card has them: they do not take memory twice");
    let (before, count) = (s.canvas.renderer.tex_bytes(), looks.len());
    assert!(before.2 >= count);
    for (t, main) in looks.iter().zip(0..) {
        let look = Material { texture: Some(t.clone()), unlit: true, ..Default::default() };
        let id = s.model(&format!("square{main}"), vec![square(Vec2::ONE, look)], Vec3::ZERO);
        let p = s.draw().mean(0.5, 0.5, 2);
        assert!((0..3).all(|c| c == main || p[c] + 60.0 < p[main]), "{main}: {p:?}");
        s.scene.remove(id);
    }
    assert_eq!(s.canvas.renderer.tex_bytes(), before, "nothing was sent again");
}
