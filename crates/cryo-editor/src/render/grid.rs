//! The grid of the editor: squares of 1 m, with stronger lines at every 10 and 100 m, and the axes.
//! It lies on the ground, or hangs behind everything when a view without perspective looks from a side.

use super::gpu::Program;
use super::RenderFrame;
use eframe::glow::{self, HasContext};
use glam::Vec3;

/// Pieces of the sheet that it is drawn on, along each side. They get larger away from the camera:
/// on a single large one the lines would be some millimetres out of place.
const PIECES: i32 = 12;

pub fn vs() -> String {
    format!("const int PIECES = {PIECES};\n{VS}")
}

const VS: &str = r#"
const int CORNERS[6] = int[6](0, 1, 3, 0, 3, 2);
uniform mat4 u_view_proj;
uniform vec3 u_eye;
// the two directions of the sheet
uniform vec3 u_right;
uniform vec3 u_up;
uniform int u_behind;
out vec2 v_at;
void main() {
    int piece = gl_VertexID / 6, corner = CORNERS[gl_VertexID % 6];
    vec2 p = vec2(piece % PIECES + corner % 2, piece / PIECES + corner / 2) / float(PIECES) * 2.0 - 1.0;
    v_at = p * abs(p * p * p) * 4000.0;
    vec3 under = u_right * dot(u_eye, u_right) + u_up * dot(u_eye, u_up);
    gl_Position = u_view_proj * vec4(under + u_right * v_at.x + u_up * v_at.y, 1.0);
    if (u_behind == 1) gl_Position.z = gl_Position.w * 0.9999;
}
"#;

pub const FS: &str = r#"
in vec2 v_at; // metres from the camera, along the two directions
out vec4 frag;
uniform vec2 u_from; // where the camera is
uniform vec3 u_colors[2];
// how much of the pixel is covered by lines that are so many metres apart (`wide`: metres in a pixel)
vec2 lines(vec2 wide, float apart) {
    vec2 at = (v_at + mod(u_from, apart)) / apart;
    vec2 away = abs(fract(at - 0.5) - 0.5) * apart / wide;
    // squares of a few pixels would only be a stain
    return max(1.0 - away, 0.0) * (1.0 - smoothstep(0.1, 0.35, wide / apart));
}
void main() {
    vec2 across = dFdx(v_at), along = dFdy(v_at);
    vec2 wide = max(sqrt(across * across + along * along), 1e-6);
    vec2 a = max(lines(wide, 1.0) * 0.16, max(lines(wide, 10.0), lines(wide, 100.0)) * 0.38);
    frag = vec4(0.75, 0.75, 0.78, max(a.x, a.y));
    vec2 axes = clamp(1.25 - abs(v_at + u_from) / wide, 0.0, 1.0) * 0.8;
    if (axes.y > frag.a) frag = vec4(u_colors[0], axes.y);
    if (axes.x > frag.a) frag = vec4(u_colors[1], axes.x);
    if (frag.a < 0.003) discard;
}
"#;

/// The two directions of the sheet with the colours of their axes, and whether it hangs behind
/// everything.
fn sheet(f: &RenderFrame) -> ([(Vec3, [f32; 3]); 2], bool) {
    let x = (Vec3::X, [0.90, 0.25, 0.25]);
    let y = (Vec3::Y, [0.35, 0.80, 0.30]);
    let z = (Vec3::Z, [0.25, 0.45, 0.95]);
    let ahead = f.view.row(2).truncate().abs();
    if f.flat() && ahead.x > 0.999 {
        ([z, y], true)
    } else if f.flat() && ahead.z > 0.999 {
        ([x, y], true)
    } else {
        ([x, z], false)
    }
}

/// Draws it on the finished picture. Any array of corners may be bound, as long as it reads none.
pub unsafe fn draw(gl: &glow::Context, p: &Program, f: &RenderFrame) {
    let ([(right, first), (up, second)], behind) = sheet(f);
    p.choose(gl);
    p.mat4(gl, "u_view_proj", &(f.proj * f.view));
    p.vec3(gl, "u_eye", f.cam_pos.to_array());
    p.vec3(gl, "u_right", right.to_array());
    p.vec3(gl, "u_up", up.to_array());
    p.int(gl, "u_behind", behind as i32);
    p.vec2(gl, "u_from", [f.cam_pos.dot(right), f.cam_pos.dot(up)]);
    p.vec3s(gl, "u_colors[0]", &[first, second]);
    // on a floor at the same height, all of it is seen
    gl.enable(glow::POLYGON_OFFSET_FILL);
    gl.polygon_offset(-2.0, -2.0);
    gl.draw_arrays(glow::TRIANGLES, 0, PIECES * PIECES * 6);
    gl.disable(glow::POLYGON_OFFSET_FILL);
}
