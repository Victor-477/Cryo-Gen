//! Models that the program makes by itself: the examples of "+ Create". They are written as glTF files
//! in the project, like the ones that come from other programs.

use glam::{Mat4, Quat, Vec3};
use serde_json::{json, Value};

/// A glTF file (all in one, as text) being put together: the numbers go to a block of bytes, and the
/// rest of the file says where they are.
#[derive(Default)]
pub struct File {
    bytes: Vec<u8>,
    views: Vec<Value>,
    accessors: Vec<Value>,
}

impl File {
    fn view(&mut self, bytes: Vec<u8>) -> usize {
        self.bytes.resize(self.bytes.len().next_multiple_of(4), 0);
        self.views.push(json!({"buffer": 0, "byteOffset": self.bytes.len(), "byteLength": bytes.len()}));
        self.bytes.extend(bytes);
        self.views.len() - 1
    }

    fn add(&mut self, bytes: Vec<u8>, component: u32, count: usize, kind: &str) -> usize {
        let view = self.view(bytes);
        self.accessors.push(json!({"bufferView": view, "componentType": component, "count": count, "type": kind}));
        self.accessors.len() - 1
    }

    /// Adds a list of numbers; `kind` says how many go together. Returns its place in the file.
    pub fn decimals(&mut self, kind: &str, numbers: &[f32]) -> usize {
        self.add(numbers.iter().flat_map(|x| x.to_le_bytes()).collect(), 5126, numbers.len() / group(kind), kind)
    }

    pub fn wholes(&mut self, kind: &str, numbers: &[u16]) -> usize {
        self.add(numbers.iter().flat_map(|x| x.to_le_bytes()).collect(), 5123, numbers.len() / group(kind), kind)
    }

    /// The same for places and for times, which must say how far they go.
    pub fn places(&mut self, places: &[[f32; 3]]) -> usize {
        let i = self.decimals("VEC3", &places.concat());
        let far = |pick: fn(f32, f32) -> f32, from: f32| places.iter().fold([from; 3], |m, p| [0, 1, 2].map(|k| pick(m[k], p[k])));
        self.accessors[i]["min"] = json!(far(f32::min, f32::MAX));
        self.accessors[i]["max"] = json!(far(f32::max, f32::MIN));
        i
    }

    /// How far corners go. Only those that do go somewhere are written.
    pub fn moves(&mut self, by: &[Vec3]) -> usize {
        let some: Vec<usize> = (0..by.len()).filter(|i| by[*i].length() > 1e-6).collect();
        let far = |pick: fn(Vec3, Vec3) -> Vec3| json!(by.iter().fold(by[0], |m, v| pick(m, *v)).to_array());
        let mut accessor = json!({"componentType": 5126, "count": by.len(), "type": "VEC3", "min": far(Vec3::min), "max": far(Vec3::max)});
        if !some.is_empty() {
            let which = self.view(some.iter().flat_map(|i| (*i as u16).to_le_bytes()).collect());
            let values = self.view(some.iter().flat_map(|i| by[*i].to_array()).flat_map(|x| x.to_le_bytes()).collect());
            accessor["sparse"] = json!({"count": some.len(), "indices": {"bufferView": which, "componentType": 5123}, "values": {"bufferView": values}});
        }
        self.accessors.push(accessor);
        self.accessors.len() - 1
    }

    pub fn times(&mut self, times: &[f32]) -> usize {
        let i = self.decimals("SCALAR", times);
        self.accessors[i]["min"] = json!([times[0]]);
        self.accessors[i]["max"] = json!([times[times.len() - 1]]);
        i
    }

    /// The whole file. `doc`: everything that is not numbers.
    pub fn done(self, mut doc: Value) -> String {
        doc["asset"] = json!({"version": "2.0", "generator": "Cryo Engine"});
        doc["scene"] = json!(0);
        doc["accessors"] = json!(self.accessors);
        doc["bufferViews"] = json!(self.views);
        let uri = format!("data:application/octet-stream;base64,{}", base64(&self.bytes));
        doc["buffers"] = json!([{"byteLength": self.bytes.len(), "uri": uri}]);
        doc.to_string()
    }
}

fn group(kind: &str) -> usize {
    match kind {
        "SCALAR" => 1,
        "VEC3" => 3,
        "VEC4" => 4,
        _ => 16,
    }
}

pub fn base64(data: &[u8]) -> String {
    const T: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let mut out = String::with_capacity(data.len() * 4 / 3 + 4);
    for c in data.chunks(3) {
        let n = (c[0] as u32) << 16 | (*c.get(1).unwrap_or(&0) as u32) << 8 | *c.get(2).unwrap_or(&0) as u32;
        out.push(T[(n >> 18) as usize & 63] as char);
        out.push(T[(n >> 12) as usize & 63] as char);
        out.push(if c.len() > 1 { T[(n >> 6) as usize & 63] as char } else { '=' });
        out.push(if c.len() > 2 { T[n as usize & 63] as char } else { '=' });
    }
    out
}

/// A glTF file (text, self-contained) with a bendy stalk: 5 joints, smooth skin weights
/// and three clips: "Wave", "Curl" and "Nod".
pub fn stalk() -> String {
    const JOINTS: usize = 5;
    const RINGS: usize = 17;
    const SIDES: usize = 10;
    const HEIGHT: f32 = 3.0;
    let seg = HEIGHT / JOINTS as f32;

    let mut pos: Vec<[f32; 3]> = vec![];
    let mut nor: Vec<[f32; 3]> = vec![];
    let mut jnt: Vec<[u16; 4]> = vec![];
    let mut wgt: Vec<[f32; 4]> = vec![];
    let mut idx: Vec<u16> = vec![];
    for r in 0..RINGS {
        let y = HEIGHT * r as f32 / (RINGS - 1) as f32;
        // thinner towards the tip, with a bulb at the end
        let k = r as f32 / (RINGS - 1) as f32;
        let radius = 0.32 - 0.2 * k + if k > 0.86 { 0.22 * ((k - 0.86) / 0.14 * std::f32::consts::PI).sin() } else { 0.0 };
        // each ring follows the joint below it, easing into the next one
        let f = (y / seg - 0.5).clamp(0.0, (JOINTS - 1) as f32);
        let j0 = f.floor() as usize;
        let j1 = (j0 + 1).min(JOINTS - 1);
        let w1 = if j1 == j0 { 0.0 } else { f - j0 as f32 };
        for s in 0..SIDES {
            let a = s as f32 / SIDES as f32 * std::f32::consts::TAU;
            pos.push([a.cos() * radius, y, a.sin() * radius]);
            nor.push([a.cos(), 0.0, a.sin()]);
            jnt.push([j0 as u16, j1 as u16, 0, 0]);
            wgt.push([1.0 - w1, w1, 0.0, 0.0]);
        }
    }
    for r in 0..RINGS - 1 {
        for s in 0..SIDES {
            let a = (r * SIDES + s) as u16;
            let b = (r * SIDES + (s + 1) % SIDES) as u16;
            let c = a + SIDES as u16;
            let d = b + SIDES as u16;
            idx.extend_from_slice(&[a, c, b, b, c, d]);
        }
    }
    // caps
    for (ring, y, up) in [(0usize, 0.0f32, false), (RINGS - 1, HEIGHT, true)] {
        let centre = pos.len() as u16;
        pos.push([0.0, y, 0.0]);
        nor.push([0.0, if up { 1.0 } else { -1.0 }, 0.0]);
        let j = if up { (JOINTS - 1) as u16 } else { 0 };
        jnt.push([j, 0, 0, 0]);
        wgt.push([1.0, 0.0, 0.0, 0.0]);
        for s in 0..SIDES {
            let a = (ring * SIDES + s) as u16;
            let b = (ring * SIDES + (s + 1) % SIDES) as u16;
            idx.extend_from_slice(&if up { [centre, b, a] } else { [centre, a, b] });
        }
    }

    // animation: rotations of every joint at 9 instants of a 2-second loop
    const FRAMES: usize = 9;
    let times: Vec<f32> = (0..FRAMES).map(|i| i as f32 * 0.25).collect();
    let clip = |f: &dyn Fn(usize, f32) -> Quat| -> Vec<[f32; 4]> {
        let mut out = vec![];
        for j in 0..JOINTS {
            for t in &times {
                out.push(f(j, *t / 2.0).to_array());
            }
        }
        out
    };
    let tau = std::f32::consts::TAU;
    let wave = clip(&|j, k| Quat::from_rotation_z(0.35 * (k * tau - j as f32 * 0.9).sin()));
    let curl = clip(&|j, k| Quat::from_rotation_x(if j == 0 { 0.0 } else { 0.55 * (0.5 - 0.5 * (k * tau).cos()) }));
    let nod = clip(&|j, k| if j == JOINTS - 1 { Quat::from_rotation_x(0.7 * (k * tau * 2.0).sin()) } else { Quat::IDENTITY });

    let mut f = File::default();
    let ibm: Vec<f32> =
        (0..JOINTS).flat_map(|j| Mat4::from_translation(Vec3::new(0.0, -(j as f32) * seg, 0.0)).to_cols_array()).collect();
    let mesh = json!({"primitives": [{
        "attributes": {
            "POSITION": f.places(&pos), "NORMAL": f.decimals("VEC3", &nor.concat()),
            "JOINTS_0": f.wholes("VEC4", &jnt.concat()), "WEIGHTS_0": f.decimals("VEC4", &wgt.concat()),
        },
        "indices": f.wholes("SCALAR", &idx), "material": 0
    }]});
    let inverse_bind = f.decimals("MAT4", &ibm);
    let input = f.times(&times);
    let mut animations = vec![];
    for (name, clip) in [("Wave", wave), ("Curl", curl), ("Nod", nod)] {
        let turns = clip.chunks_exact(FRAMES).map(|keys| f.decimals("VEC4", &keys.concat()));
        let samplers: Vec<Value> = turns.map(|output| json!({"input": input, "output": output})).collect();
        let channels = (0..JOINTS).map(|j| json!({"sampler": j, "target": {"node": j + 1, "path": "rotation"}}));
        animations.push(json!({"name": name, "samplers": samplers, "channels": channels.collect::<Vec<_>>()}));
    }
    // node 0 holds the mesh; nodes 1.. are the joints, each the child of the one before
    let mut nodes = vec![json!({"name": "Stalk", "mesh": 0, "skin": 0})];
    for j in 0..JOINTS {
        let mut node = json!({"name": format!("Joint{j}"), "translation": [0.0, if j == 0 { 0.0 } else { seg }, 0.0]});
        if j + 1 < JOINTS {
            node["children"] = json!([j + 2]);
        }
        nodes.push(node);
    }
    f.done(json!({
        "scenes": [{"nodes": [0, 1]}],
        "nodes": nodes,
        "meshes": [mesh],
        "materials": [{"pbrMetallicRoughness": {"baseColorFactor": [0.099, 0.612, 0.268, 1.0], "roughnessFactor": 0.6, "metallicFactor": 0.0}}],
        "skins": [{"joints": (1..=JOINTS).collect::<Vec<usize>>(), "inverseBindMatrices": inverse_bind}],
        "animations": animations,
    }))
}
