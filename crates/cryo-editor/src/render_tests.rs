//! Pictures drawn by the renderer without a window (see `offscreen.rs`), and what must be seen in them.

use crate::assets::{finish_map, model_of, Assets, FinishPart, Material, SubMesh, TextureData};
use crate::offscreen::{camera, Canvas, Picture};
use crate::render::RenderFrame;
use crate::scene::{LightKind, Scene, Shape};
use glam::{Vec2, Vec3};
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
        self.scene.set_world_pose(id, Vec3::ZERO, glam::Quat::from_rotation_arc(Vec3::NEG_Z, dir.normalize()));
        let light = self.scene.get_mut(id).unwrap().light.as_mut().unwrap();
        (light.color, light.intensity) = ([1.0; 3], intensity);
        id
    }

    fn frame(&mut self) -> RenderFrame {
        let (w, h) = self.canvas.size;
        let (view, proj) = camera(self.eye, self.target, self.fov, w as f32 / h as f32);
        RenderFrame::from_scene(&self.scene, &mut self.assets, view, proj, &[])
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
