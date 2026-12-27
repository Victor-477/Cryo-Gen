//! The meshes of the simple shapes: position, normal and texture coordinates of each corner.

use crate::scene::Shape;
use glam::Vec3;

struct Builder {
    v: Vec<f32>,
    i: Vec<u32>,
}

impl Builder {
    fn vert(&mut self, p: Vec3, n: Vec3, u: f32, v: f32) -> u32 {
        self.v.extend_from_slice(&[p.x, p.y, p.z, n.x, n.y, n.z, u, v]);
        (self.v.len() / 8 - 1) as u32
    }
    /// Triangle whose winding is fixed automatically to face along the normal.
    fn tri(&mut self, a: u32, b: u32, c: u32) {
        let p = |i: u32| {
            let k = i as usize * 8;
            (
                Vec3::new(self.v[k], self.v[k + 1], self.v[k + 2]),
                Vec3::new(self.v[k + 3], self.v[k + 4], self.v[k + 5]),
            )
        };
        let (pa, na) = p(a);
        let (pb, nb) = p(b);
        let (pc, nc) = p(c);
        let face = (pb - pa).cross(pc - pa);
        if face.dot(na + nb + nc) >= 0.0 {
            self.i.extend_from_slice(&[a, b, c]);
        } else {
            self.i.extend_from_slice(&[a, c, b]);
        }
    }
    fn quad(&mut self, a: u32, b: u32, c: u32, d: u32) {
        self.tri(a, b, c);
        self.tri(a, c, d);
    }
}

const SEG: usize = 32;

fn ring(i: usize) -> (f32, f32) {
    let a = i as f32 / SEG as f32 * std::f32::consts::TAU;
    (a.cos(), a.sin())
}

pub fn build_mesh(shape: Shape) -> (Vec<f32>, Vec<u32>) {
    let mut b = Builder { v: vec![], i: vec![] };
    match shape {
        Shape::Cube => {
            for n in [Vec3::X, Vec3::NEG_X, Vec3::Y, Vec3::NEG_Y, Vec3::Z, Vec3::NEG_Z] {
                let u = if n.y.abs() > 0.5 { Vec3::X } else { Vec3::Y };
                let w = n.cross(u);
                let c = n * 0.5;
                let q = [
                    b.vert(c - u * 0.5 - w * 0.5, n, 0.0, 1.0),
                    b.vert(c + u * 0.5 - w * 0.5, n, 0.0, 0.0),
                    b.vert(c + u * 0.5 + w * 0.5, n, 1.0, 0.0),
                    b.vert(c - u * 0.5 + w * 0.5, n, 1.0, 1.0),
                ];
                b.quad(q[0], q[1], q[2], q[3]);
            }
        }
        Shape::Plane => {
            let q = [
                b.vert(Vec3::new(-0.5, 0.0, -0.5), Vec3::Y, 0.0, 0.0),
                b.vert(Vec3::new(0.5, 0.0, -0.5), Vec3::Y, 1.0, 0.0),
                b.vert(Vec3::new(0.5, 0.0, 0.5), Vec3::Y, 1.0, 1.0),
                b.vert(Vec3::new(-0.5, 0.0, 0.5), Vec3::Y, 0.0, 1.0),
            ];
            b.quad(q[0], q[1], q[2], q[3]);
        }
        Shape::Sphere => sphere_part(&mut b, 0.0, true, true),
        Shape::Capsule => {
            sphere_part(&mut b, 0.5, true, false);
            sphere_part(&mut b, -0.5, false, true);
            side(&mut b, 0.5, 0.5, -0.5, 0.5);
        }
        Shape::Cylinder => {
            side(&mut b, 0.5, 0.5, -0.5, 0.5);
            cap(&mut b, 0.5, Vec3::Y);
            cap(&mut b, -0.5, Vec3::NEG_Y);
        }
        Shape::Cone => {
            side(&mut b, 0.5, 0.0, -0.5, 0.5);
            cap(&mut b, -0.5, Vec3::NEG_Y);
        }
    }
    (b.v, b.i)
}

/// Sphere of radius 0.5 (or only the top/bottom hemisphere), offset in Y.
fn sphere_part(b: &mut Builder, y_off: f32, top: bool, bottom: bool) {
    let stacks = SEG / 2;
    let (s0, s1) = match (top, bottom) {
        (true, true) => (0, stacks),
        (true, false) => (0, stacks / 2),
        _ => (stacks / 2, stacks),
    };
    let mut rows: Vec<Vec<u32>> = vec![];
    for s in s0..=s1 {
        let phi = s as f32 / stacks as f32 * std::f32::consts::PI;
        let mut row = vec![];
        for i in 0..=SEG {
            let (c, sn) = ring(i);
            let n = Vec3::new(phi.sin() * c, phi.cos(), phi.sin() * sn);
            row.push(b.vert(n * 0.5 + Vec3::Y * y_off, n, 1.0 - i as f32 / SEG as f32, s as f32 / stacks as f32));
        }
        rows.push(row);
    }
    for r in 0..rows.len() - 1 {
        for i in 0..SEG {
            b.quad(rows[r][i], rows[r][i + 1], rows[r + 1][i + 1], rows[r + 1][i]);
        }
    }
}

/// Side of a truncated cone between y0 (radius r0) and y1 (radius r1).
fn side(b: &mut Builder, r0: f32, r1: f32, y0: f32, y1: f32) {
    let slope = (r0 - r1) / (y1 - y0);
    let mut lo = vec![];
    let mut hi = vec![];
    for i in 0..=SEG {
        let (c, s) = ring(i);
        let n = Vec3::new(c, slope, s).normalize();
        let u = 1.0 - i as f32 / SEG as f32;
        lo.push(b.vert(Vec3::new(c * r0, y0, s * r0), n, u, 1.0));
        hi.push(b.vert(Vec3::new(c * r1, y1, s * r1), n, u, 0.0));
    }
    for i in 0..SEG {
        if r1 > 0.0 {
            b.quad(lo[i], lo[i + 1], hi[i + 1], hi[i]);
        } else {
            b.tri(lo[i], lo[i + 1], hi[i]);
        }
    }
}

fn cap(b: &mut Builder, y: f32, n: Vec3) {
    let center = b.vert(Vec3::new(0.0, y, 0.0), n, 0.5, 0.5);
    let mut rim = vec![];
    for i in 0..=SEG {
        let (c, s) = ring(i);
        rim.push(b.vert(Vec3::new(c * 0.5, y, s * 0.5), n, 0.5 + c * 0.5, 0.5 + s * 0.5));
    }
    for i in 0..SEG {
        b.tri(center, rim[i], rim[i + 1]);
    }
}
