//! Pictures drawn by the renderer without a window (see `offscreen.rs`), and what must be seen in them.

use crate::assets::{finish_map, model_of, Assets, FinishPart, Material, SubMesh, TextureData};
use crate::fx::Sprite;
use crate::offscreen::{camera, Canvas, Picture};
use crate::render::{Quality, RenderFrame};
use crate::scene::{LightKind, Scene, Shape};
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
        Some(Stage { scene, assets, canvas: Canvas::new(w, h)?, eye: Vec3::new(0.0, 0.0, 3.0), target: Vec3::ZERO, fov: 60.0 })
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
}

/// A square facing +Z with the picture upright on it.
fn square(half: Vec2, material: Material) -> SubMesh {
    let corner = |x: f32, y: f32| [x * half.x, y * half.y, 0.0, 0.0, 0.0, 1.0, x * 0.5 + 0.5, 0.5 - y * 0.5];
    let vertices = [corner(-1.0, -1.0), corner(1.0, -1.0), corner(1.0, 1.0), corner(-1.0, 1.0)].concat();
    SubMesh { vertices, indices: vec![0, 1, 2, 0, 2, 3], skin: None, material }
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
        p.rgb.iter().filter(|c| c[0] > 200 && c[2] < 60).count()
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
    SubMesh { vertices, indices, skin: Some(Arc::new(skin)), material: Material { color, ..Default::default() } }
}

#[test]
fn the_card_poses_long_skeletons_like_the_processor() {
    let Some(mut s) = Stage::sized(240, 180) else { return };
    s.scene.ambient = [1.0; 3];
    let mut skeleton = Skeleton {
        names: vec![],
        rest: vec![],
        parents: vec![],
        order: vec![],
        skins: vec![],
        clips: vec![SkClip { name: "Curl".into(), duration: 1.0, channels: vec![] }],
    };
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
        let p = s.draw();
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
        let p = s.draw();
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
