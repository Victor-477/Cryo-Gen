//! Post-processing: the scene is drawn into an off-screen HDR image, then ambient
//! occlusion, global illumination and screen-space reflections are added; the picture is joined to
//! the ones before it (see `smooth.rs`); and bloom, a filmic tone curve, vignette and dithering
//! produce what is seen.
//!
//! Turned on per scene (Scene settings > Bloom, Ambient occlusion, Reflections, Bounced light).
//! `CRYO_POST=0` turns it off everywhere, for very old graphics cards.
//!
//! Without effects, a scene still goes through here to be drawn smaller than the screen, or to
//! know how far things are (soft particles): then its picture is only copied, or enlarged.

use super::gpu::Program;
use super::smooth::{add_fs, Step, Sum};
use super::RenderFrame;
use eframe::glow::{self, HasContext};
use glam::Vec3;

const QUAD_VS: &str = r#"
out vec2 v_uv;
void main() {
    vec2 p = vec2(float((gl_VertexID << 1) & 2), float(gl_VertexID & 2));
    v_uv = p;
    gl_Position = vec4(p * 2.0 - 1.0, 0.0, 1.0);
}
"#;

/// Shared by the passes that read depth: rebuilds view-space positions and normals.
const VIEW_FN: &str = r#"
uniform sampler2D u_depth;
uniform mat4 u_inv_proj;
uniform vec2 u_texel;
// (of the matrix only the numbers that are not zero, with perspective or without it)
vec2 view_zw(float d) { return vec2(u_inv_proj[2].z, u_inv_proj[2].w) * (d * 2.0 - 1.0) + vec2(u_inv_proj[3].z, u_inv_proj[3].w); }
float view_z(vec2 uv) {
    vec2 zw = view_zw(texture(u_depth, uv).r);
    return zw.x / zw.y;
}
vec3 view_at(vec2 uv, float d) {
    vec2 zw = view_zw(d);
    return vec3((uv * 2.0 - 1.0) * vec2(u_inv_proj[0].x, u_inv_proj[1].y) + u_inv_proj[3].xy, zw.x) / zw.y;
}
vec3 view_pos(vec2 uv) { return view_at(uv, texture(u_depth, uv).r); }
vec3 view_normal(vec2 uv, vec3 p) {
    // the neighbour with the smaller depth jump avoids smearing normals across edges
    vec3 r = view_pos(uv + vec2(u_texel.x, 0.0)) - p;
    vec3 l = p - view_pos(uv - vec2(u_texel.x, 0.0));
    vec3 u = view_pos(uv + vec2(0.0, u_texel.y)) - p;
    vec3 d = p - view_pos(uv - vec2(0.0, u_texel.y));
    vec3 dx = abs(r.z) < abs(l.z) ? r : l;
    vec3 dy = abs(u.z) < abs(d.z) ? u : d;
    vec3 c = cross(dx, dy);
    if (dot(c, c) < 1e-20) return vec3(0.0, 0.0, 1.0);   // flat neighbourhood: face the camera
    vec3 n = normalize(c);
    return dot(n, p) > 0.0 ? -n : n;
}
float hash(vec2 p) { return fract(sin(dot(p, vec2(12.9898, 78.233))) * 43758.5453); }
// a random number for this pixel; others in the next picture, when pictures are added up
uniform float u_turn;
float chance(vec2 p) { return hash(p + u_turn * vec2(5.3, 11.7)); }
"#;

/// Screen-space ambient occlusion (alpha: how much nearby geometry hides each point from the
/// sky) and screen-space global illumination (rgb: light bounced onto each point by the lit
/// surfaces around it, read from the finished image: sun, lamps, glowing objects, all of them).
fn ao_fs() -> String {
    // the directions to look in: the same around every point, turned by a random angle there
    let chance = |a: f32, b: f32| ((a * 12.9898 + b * 78.233).sin() * 43758.547).rem_euclid(1.0);
    let list = |rays: Vec<Vec3>| rays.iter().map(|r| format!("vec3({:.5}, {:.5}, {:.5})", r.x, r.y, r.z)).collect::<Vec<_>>().join(", ");
    let near = (0..14).map(|i| i as f32).map(|i| {
        let ray = Vec3::new(chance(i, 1.7) * 2.0 - 1.0, chance(i, 9.1) * 2.0 - 1.0, chance(i, 4.3) * 0.9 + 0.1);
        ray.normalize() * (0.12 + 0.88 * (i / 14.0).powi(2))
    });
    let far = (0..12).map(|i| i as f32).map(|i| {
        let (turn, up) = (chance(i, 2.3) * std::f32::consts::TAU, chance(i, 7.7));
        Vec3::new(turn.cos() * up.sqrt(), turn.sin() * up.sqrt(), (1.0 - up).sqrt())
    });
    format!(
        "in vec2 v_uv;\nout vec4 frag;\n{VIEW_FN}
const vec3 near_rays[14] = vec3[]({});
const vec3 far_rays[12] = vec3[]({});
{}",
        list(near.collect()),
        list(far.collect()),
        r#"
uniform mat4 u_proj;
uniform float u_radius;
uniform sampler2D u_color;
uniform float u_gi;
uniform float u_ssao;
void main() {
    float depth = texture(u_depth, v_uv).r;
    if (depth >= 0.99999) { frag = vec4(0.0, 0.0, 0.0, 1.0); return; }
    vec3 p = view_at(v_uv, depth);
    vec3 n = view_normal(v_uv, p);
    float a = chance(gl_FragCoord.xy) * 6.2831;
    vec3 rnd = vec3(cos(a), sin(a), 0.0);
    vec3 t = normalize(rnd - n * dot(rnd, n));
    vec3 b = cross(n, t);
    float radius = u_radius * clamp(-p.z * 0.08, 0.35, 1.0);
    float occ = 0.0;
    for (int i = 0; i < 14; i++) {
        if (u_ssao <= 0.0) break;
        vec3 k = near_rays[i];
        vec3 q = p + (t * k.x + b * k.y + n * k.z) * radius;
        vec4 c = u_proj * vec4(q, 1.0);
        vec2 uv = c.xy / c.w * 0.5 + 0.5;
        if (uv.x < 0.0 || uv.y < 0.0 || uv.x > 1.0 || uv.y > 1.0) continue;
        float sd = view_z(uv);
        float range = smoothstep(0.0, 1.0, radius / max(abs(p.z - sd), 0.0001));
        occ += (sd >= q.z + 0.04 ? 1.0 : 0.0) * range;
    }
    vec3 gi = vec3(0.0);
    if (u_gi > 0.0) {
        // gather: cast short rays over the hemisphere, take the lit surface the screen shows
        // where each ray points, weighted by the angle and the distance
        float reach = 3.0 * clamp(-p.z * 0.1, 0.4, 1.0);
        float a2 = chance(gl_FragCoord.yx + 3.1) * 6.2831;
        vec3 t2 = t * cos(a2) + b * sin(a2), b2 = b * cos(a2) - t * sin(a2);
        for (int i = 0; i < 12; i++) {
            vec3 k = far_rays[i];
            vec3 dir = t2 * k.x + b2 * k.y + n * k.z;
            vec3 q = p + dir * reach * mix(0.15, 1.0, fract(float(i) * 0.618 + a2));
            vec4 c = u_proj * vec4(q, 1.0);
            if (c.w <= 0.0) continue;
            vec2 uv = c.xy / c.w * 0.5 + 0.5;
            if (uv.x < 0.0 || uv.y < 0.0 || uv.x > 1.0 || uv.y > 1.0) continue;
            float there = texture(u_depth, uv).r;
            if (there >= 0.99999) continue;
            vec3 s = view_at(uv, there);
            vec3 v = s - p;
            float d = length(v);
            if (d < 0.05 || d > reach * 2.0) continue;
            float cosine = max(dot(n, v / d), 0.0);
            // very bright samples (lamps, glowing parts) are tamed so a few lucky rays do not sparkle
            vec3 lit = texture(u_color, uv).rgb;
            float peak = max(lit.r, max(lit.g, lit.b));
            lit *= min(1.0, 1.2 / max(peak, 1e-4));
            gi += lit * cosine / (1.0 + d * d * 0.6);
        }
        gi *= 2.0 / 12.0;
    }
    float vis = 1.0 - occ / 14.0;
    // half-float images keep NaN and infinity, and the blur would spread them into black blocks
    if (any(isnan(gi)) || any(isinf(gi))) gi = vec3(0.0);
    if (isnan(vis) || isinf(vis)) vis = 1.0;
    frag = vec4(gi, vis);
}
"#
    )
}

/// Amounts of light are added up about as they will be seen, so that one very bright sample does
/// not decide for the whole pixel.
pub const SEEN: &str = r#"
vec3 seen(vec3 c) { return c / (1.0 + max(max(c.r, c.g), c.b)); }
vec3 unseen(vec3 c) { return c / max(1.0 - max(max(c.r, c.g), c.b), 0.001); }
"#;

/// Keeps what is brighter than white, at half resolution: the start of bloom.
fn bright_fs() -> String {
    format!(
        "{SEEN}{}",
        r#"
in vec2 v_uv;
out vec4 frag;
uniform sampler2D u_src;
uniform vec2 u_texel;
uniform int u_sum;
// what is over white in a pixel. (Not in the mean of some of them: small sparks would have none)
vec3 over(vec2 at) {
    vec3 c = texture(u_src, at).rgb;
    if (u_sum == 1) c = unseen(c);
    if (any(isnan(c)) || any(isinf(c))) return vec3(0.0);
    c = min(c, vec3(64.0));   // many glowing sparks stacked up must not blow the bloom out
    float l = dot(c, vec3(0.2126, 0.7152, 0.0722));
    return c * max(l - 0.85, 0.0) / max(l, 0.0001);
}
void main() {
    vec3 c = vec3(0.0);
    for (int x = -1; x <= 1; x += 2)
        for (int y = -1; y <= 1; y += 2)
            c += over(v_uv + vec2(float(x), float(y)) * u_texel * 0.5);
    frag = vec4(c * 0.25, 1.0);
}
"#
    )
}

/// One direction of a gaussian blur.
const BLUR_FS: &str = r#"
in vec2 v_uv;
out vec4 frag;
uniform sampler2D u_src;
uniform vec2 u_step;
void main() {
    float w[5] = float[](0.227, 0.194, 0.122, 0.054, 0.016);
    vec3 c = texture(u_src, v_uv).rgb * w[0];
    for (int i = 1; i < 5; i++) {
        c += texture(u_src, v_uv + u_step * float(i)).rgb * w[i];
        c += texture(u_src, v_uv - u_step * float(i)).rgb * w[i];
    }
    frag = vec4(c, 1.0);
}
"#;

/// Catmull-Rom filtering in 5 bilinear taps: what is between the pixels of a picture is read sharply
/// instead of softly (bilinear stretching looks blurred and blocky). The four corners of the filter
/// count for less than a hundredth: they are left out.
pub const SHARP: &str = r#"
vec4 sharp_sample(sampler2D map, vec2 uv) {
    vec2 size = vec2(textureSize(map, 0));
    vec2 pos = uv * size;
    vec2 c = floor(pos - 0.5) + 0.5;
    vec2 f = pos - c;
    vec2 w0 = f * (-0.5 + f * (1.0 - 0.5 * f));
    vec2 w1 = 1.0 + f * f * (-2.5 + 1.5 * f);
    vec2 w2 = f * (0.5 + f * (2.0 - 1.5 * f));
    vec2 w3 = f * f * (-0.5 + 0.5 * f);
    vec2 w12 = w1 + w2;
    vec2 t0 = (c - 1.0) / size;
    vec2 t3 = (c + 2.0) / size;
    vec2 t12 = (c + w2 / w12) / size;
    vec4 r = texture(map, t12) * w12.x * w12.y;
    r += texture(map, vec2(t12.x, t0.y)) * w12.x * w0.y;
    r += texture(map, vec2(t0.x, t12.y)) * w0.x * w12.y;
    r += texture(map, vec2(t3.x, t12.y)) * w3.x * w12.y;
    r += texture(map, vec2(t12.x, t3.y)) * w12.x * w3.y;
    // (all of them would count for 1)
    return max(r / (1.0 - (w0.x + w3.x) * (w0.y + w3.y)), vec4(0.0));
}
"#;

/// What the screen shows around each point changes how it is lit: occlusion, bounced light, and
/// reflections.
fn around_fs() -> String {
    format!(
        "in vec2 v_uv;\nout vec4 frag;\n{VIEW_FN}{}",
        r#"
uniform sampler2D u_color;
uniform sampler2D u_ao;
uniform mat4 u_proj;
uniform float u_ssao;
uniform float u_ssr;
uniform float u_gi;
void main() {
    vec4 src = texture(u_color, v_uv);
    vec3 col = src.rgb;
    if (any(isnan(col)) || any(isinf(col))) col = vec3(0.0);
    float depth = texture(u_depth, v_uv).r;
    if (u_ssao > 0.0 || u_gi > 0.0) {
        // a 4 x 4 average removes the noise of the random rays. It takes from 5 x 5 pixels, of which
        // the first and the last ones count only in part: 3 x 3 places between them say it all
        vec2 size = vec2(textureSize(u_ao, 0));
        vec2 corner = v_uv * size - 2.0, first = floor(corner), part = corner - first;
        vec2 at[3] = vec2[](first + 0.5 + 1.0 / (2.0 - part), first + 3.0, first + 4.5);
        vec2 much[3] = vec2[](2.0 - part, vec2(2.0), part);
        vec4 ao = vec4(0.0);
        for (int x = 0; x < 3; x++)
            for (int y = 0; y < 3; y++)
                ao += texture(u_ao, vec2(at[x].x, at[y].y) / size) * much[x].x * much[y].y;
        ao /= 16.0;
        if (u_ssao > 0.0) col *= mix(1.0, ao.a, clamp(u_ssao, 0.0, 1.5));
        if (u_gi > 0.0 && depth < 0.99999) {
            // bounced light takes the colour of the surface it lands on; without an albedo
            // buffer the hue comes from the lit colour, and dark surfaces count as mid grey
            float peak = max(col.r, max(col.g, col.b));
            vec3 hue = col / max(peak, 0.001);
            vec3 albedo = mix(vec3(0.45), hue * 0.6, clamp(peak * 3.0, 0.0, 1.0) * 0.8);
            col += ao.rgb * albedo * u_gi;
        }
    }
    if (u_ssr > 0.0 && src.a > 0.02 && depth < 0.99999) {
        // march the reflected ray in view space and look up what the screen shows there
        vec3 p = view_at(v_uv, depth);
        vec3 n = view_normal(v_uv, p);
        vec3 r = reflect(normalize(p), n);
        float t = 0.2 + chance(gl_FragCoord.xy) * 0.2;
        vec2 hit_uv = vec2(-1.0);
        float travelled = 0.0;
        for (int i = 0; i < 40; i++) {
            vec3 q = p + r * t;
            vec4 c = u_proj * vec4(q, 1.0);
            if (c.w <= 0.0) break;
            vec2 uv = c.xy / c.w * 0.5 + 0.5;
            if (uv.x < 0.0 || uv.y < 0.0 || uv.x > 1.0 || uv.y > 1.0) break;
            float sd = view_z(uv);
            float gap = sd - q.z;
            if (gap > 0.0 && gap < 0.35 + t * 0.06) {
                // refine between the last two steps
                float lo = t - max(0.2, t * 0.12), hi = t;
                for (int k = 0; k < 5; k++) {
                    float m = (lo + hi) * 0.5;
                    vec3 qm = p + r * m;
                    vec4 cm = u_proj * vec4(qm, 1.0);
                    vec2 um = cm.xy / cm.w * 0.5 + 0.5;
                    if (view_z(um) - qm.z > 0.0) { hi = m; uv = um; } else { lo = m; }
                }
                hit_uv = uv;
                travelled = t;
                break;
            }
            t += max(0.2, t * 0.12);
        }
        if (hit_uv.x >= 0.0) {
            vec2 e = smoothstep(0.0, 0.12, hit_uv) * smoothstep(0.0, 0.12, 1.0 - hit_uv);
            float fade = e.x * e.y * (1.0 - smoothstep(18.0, 40.0, travelled));
            col = mix(col, texture(u_color, hit_uv).rgb, clamp(src.a * u_ssr * fade, 0.0, 1.0));
        }
    }
    frag = vec4(col, 1.0);
}
"#
    )
}

/// The last pass, to the screen: enlarges the picture if it is smaller, and puts what makes it look
/// like a photograph on it. `deep`: it also writes the depth back, so that the lines of the editor
/// still sit in the scene.
fn show_fs(deep: bool) -> String {
    format!(
        "{}in vec2 v_uv;\nout vec4 frag;\n{SHARP}{SEEN}{}",
        if deep { "#define DEEP\n" } else { "" },
        r#"
uniform sampler2D u_color;
uniform int u_enlarge;
uniform float u_sharpen;
uniform int u_sum;   // it is made of several pictures (see smooth.rs)
uniform sampler2D u_depth;
uniform vec2 u_aside;
uniform int u_effects;
uniform sampler2D u_bloom;
uniform float u_bloom_amount;
float hash(vec2 p) { return fract(sin(dot(p, vec2(12.9898, 78.233))) * 43758.5453); }
// a picture that was drawn a fraction of a pixel aside shows how deep things are there, not here:
// what is seen at a slant is deeper or less deep
float depth_here() {
    float d = texture(u_depth, v_uv).r;
    if (u_aside == vec2(0.0) || d >= 1.0) return d;
    vec2 t = 1.0 / vec2(textureSize(u_depth, 0));
    float r = texture(u_depth, v_uv + vec2(t.x, 0.0)).r - d, l = d - texture(u_depth, v_uv - vec2(t.x, 0.0)).r;
    float u = texture(u_depth, v_uv + vec2(0.0, t.y)).r - d, b = d - texture(u_depth, v_uv - vec2(0.0, t.y)).r;
    return d + dot(vec2(abs(r) < abs(l) ? r : l, abs(u) < abs(b) ? u : b), u_aside);
}
void main() {
    vec3 col = (u_enlarge == 1 ? sharp_sample(u_color, v_uv) : texture(u_color, v_uv)).rgb;
    if (any(isnan(col)) || any(isinf(col))) col = vec3(0.0);
    float sharpen = u_sharpen;
    // (what moves gets softer when it is added up; what stands still, seen many times, does not)
    if (u_sum == 1) sharpen = max(sharpen, 0.3 - 0.3 * smoothstep(8.0, 16.0, texture(u_color, v_uv).a));
    if (sharpen > 0.0) {
        // brings back some of the detail lost by drawing smaller, or by adding pictures up
        vec2 t = 1.0 / vec2(textureSize(u_color, 0));
        vec3 around = texture(u_color, v_uv + vec2(t.x, 0.0)).rgb + texture(u_color, v_uv - vec2(t.x, 0.0)).rgb
                    + texture(u_color, v_uv + vec2(0.0, t.y)).rgb + texture(u_color, v_uv - vec2(0.0, t.y)).rgb;
        col = max(col + (col - around * 0.25) * sharpen, vec3(0.0));
    }
    if (u_effects == 1) {
        if (u_sum == 1) col = unseen(col);
        col += texture(u_bloom, v_uv).rgb * u_bloom_amount;
        // filmic tone curve, then gamma
        col *= 1.45;
        col = clamp((col * (2.51 * col + 0.03)) / (col * (2.43 * col + 0.59) + 0.14), 0.0, 1.0);
        col = pow(max(col, vec3(0.0)), vec3(1.0 / 2.2));
        // a soft vignette, and a trace of noise that hides colour banding in dark gradients
        vec2 c = v_uv - 0.5;
        col *= 1.0 - dot(c, c) * 0.55;
        col += (hash(gl_FragCoord.xy + 0.37) - 0.5) / 255.0;
    }
    frag = vec4(col, 1.0);
#ifdef DEEP
    gl_FragDepth = depth_here();
#endif
}
"#
    )
}

/// A picture to draw into, and to be read by what is drawn next. Its colours have no limit.
pub struct Image {
    pub buffer: glow::Framebuffer,
    pub texture: glow::Texture,
}

impl Image {
    pub unsafe fn new(gl: &glow::Context, size: [i32; 2], kind: Kind) -> Result<Image, String> {
        let texture = texture(gl, size, kind)?;
        Ok(Image { buffer: framebuffer(gl, &[texture], None)?, texture })
    }

    pub unsafe fn delete(&self, gl: &glow::Context) {
        gl.delete_framebuffer(self.buffer);
        gl.delete_texture(self.texture);
    }
}

/// What an image holds.
#[derive(Clone, Copy, PartialEq)]
pub enum Kind {
    Color,
    /// Colours with fewer digits, in half the space: for what is soft.
    Light,
    /// Numbers that make no sense mixed with the ones next to them.
    Exact,
    Depth,
}

pub unsafe fn texture(gl: &glow::Context, [w, h]: [i32; 2], kind: Kind) -> Result<glow::Texture, String> {
    let (internal, format, ty, filter) = match kind {
        Kind::Color => (glow::RGBA16F, glow::RGBA, glow::HALF_FLOAT, glow::LINEAR),
        Kind::Light => (glow::R11F_G11F_B10F, glow::RGB, glow::HALF_FLOAT, glow::LINEAR),
        Kind::Exact => (glow::RGBA16F, glow::RGBA, glow::HALF_FLOAT, glow::NEAREST),
        Kind::Depth => (glow::DEPTH_COMPONENT24, glow::DEPTH_COMPONENT, glow::FLOAT, glow::NEAREST),
    };
    let t = gl.create_texture()?;
    gl.bind_texture(glow::TEXTURE_2D, Some(t));
    gl.tex_image_2d(glow::TEXTURE_2D, 0, internal as i32, w, h, 0, format, ty, glow::PixelUnpackData::Slice(None));
    gl.tex_parameter_i32(glow::TEXTURE_2D, glow::TEXTURE_MIN_FILTER, filter as i32);
    gl.tex_parameter_i32(glow::TEXTURE_2D, glow::TEXTURE_MAG_FILTER, filter as i32);
    gl.tex_parameter_i32(glow::TEXTURE_2D, glow::TEXTURE_WRAP_S, glow::CLAMP_TO_EDGE as i32);
    gl.tex_parameter_i32(glow::TEXTURE_2D, glow::TEXTURE_WRAP_T, glow::CLAMP_TO_EDGE as i32);
    Ok(t)
}

pub unsafe fn framebuffer(gl: &glow::Context, colors: &[glow::Texture], depth: Option<glow::Texture>) -> Result<glow::Framebuffer, String> {
    let f = gl.create_framebuffer()?;
    gl.bind_framebuffer(glow::FRAMEBUFFER, Some(f));
    let places = [glow::COLOR_ATTACHMENT0, glow::COLOR_ATTACHMENT1];
    for (place, color) in places.iter().zip(colors) {
        gl.framebuffer_texture_2d(glow::FRAMEBUFFER, *place, glow::TEXTURE_2D, Some(*color), 0);
    }
    if colors.is_empty() {
        gl.draw_buffer(glow::NONE);
        gl.read_buffer(glow::NONE);
    } else {
        gl.draw_buffers(&places[..colors.len()]);
    }
    if let Some(d) = depth {
        gl.framebuffer_texture_2d(glow::FRAMEBUFFER, glow::DEPTH_ATTACHMENT, glow::TEXTURE_2D, Some(d), 0);
    }
    if gl.check_framebuffer_status(glow::FRAMEBUFFER) != glow::FRAMEBUFFER_COMPLETE {
        return Err(tr!("incomplete post-processing framebuffer", "framebuffer de pós-processamento incompleto"));
    }
    Ok(f)
}

/// What the images of a view are made for.
#[derive(Clone, Copy, PartialEq)]
pub struct Shape {
    pub panel: u64,
    pub size: [i32; 2],
    /// Pictures are added up, instead of having several samples in each pixel.
    pub smooth: bool,
}

/// What is drawn before it goes to the screen, for one view.
struct Targets {
    shape: Shape,
    last_used: u64,
    /// With several samples in each pixel (smooth edges), what is drawn first: `scene` gets their mean.
    several: Option<(glow::Framebuffer, [glow::Renderbuffer; 2])>,
    scene: glow::Framebuffer,
    color: glow::Texture,
    depth: glow::Texture,
    /// Whether `depth` already holds the one of `several`.
    depth_known: bool,
    /// Without these, a copy of the depth to be read while more is drawn.
    depth_copy: Option<(glow::Framebuffer, glow::Texture)>,
    /// How far things went since the last picture: to write only that, and together with the picture.
    motion: Option<(glow::Texture, [glow::Framebuffer; 2])>,
    /// The picture with the light of the surroundings.
    around: Option<Image>,
    /// At half size: the light of the surroundings, and two for bloom.
    halves: [Image; 3],
    /// What the last pass shows: a picture, whether it is a sum (see `smooth.rs`), and how far it was
    /// moved, in pixels.
    ready: Option<(glow::Texture, bool, [f32; 2])>,
}

impl Targets {
    unsafe fn new(gl: &glow::Context, shape: Shape, samples: i32) -> Result<Targets, String> {
        let screen = gl.get_parameter_framebuffer(glow::DRAW_FRAMEBUFFER_BINDING);
        let made = Targets::make(gl, shape, samples);
        gl.bind_framebuffer(glow::FRAMEBUFFER, screen);
        gl.bind_texture(glow::TEXTURE_2D, None);
        made
    }

    unsafe fn make(gl: &glow::Context, shape: Shape, samples: i32) -> Result<Targets, String> {
        let (color, depth) = (texture(gl, shape.size, Kind::Color)?, texture(gl, shape.size, Kind::Depth)?);
        let motion = if shape.smooth {
            let motion = texture(gl, shape.size, Kind::Exact)?;
            Some((motion, [framebuffer(gl, &[motion], Some(depth))?, framebuffer(gl, &[color, motion], Some(depth))?]))
        } else {
            None
        };
        let half = shape.size.map(|s| (s / 2).max(1));
        Ok(Targets {
            shape,
            last_used: 0,
            several: if shape.smooth || samples < 2 { None } else { several(gl, shape.size, samples) },
            scene: framebuffer(gl, &[color], Some(depth))?,
            color,
            depth,
            depth_known: false,
            depth_copy: None,
            motion,
            around: None,
            halves: [Image::new(gl, half, Kind::Color)?, Image::new(gl, half, Kind::Light)?, Image::new(gl, half, Kind::Light)?],
            ready: None,
        })
    }

    unsafe fn delete(self, gl: &glow::Context) {
        let (mut buffers, mut textures) = (vec![self.scene], vec![self.color, self.depth]);
        if let Some((buffer, texture)) = self.depth_copy {
            buffers.push(buffer);
            textures.push(texture);
        }
        if let Some((texture, both)) = self.motion {
            buffers.extend(both);
            textures.push(texture);
        }
        if let Some((buffer, stores)) = self.several {
            buffers.push(buffer);
            stores.iter().for_each(|r| gl.delete_renderbuffer(*r));
        }
        buffers.iter().for_each(|b| gl.delete_framebuffer(*b));
        textures.iter().for_each(|t| gl.delete_texture(*t));
        self.halves.iter().chain(&self.around).for_each(|image| image.delete(gl));
    }
}

/// Images with several samples in each pixel, when the card has them.
unsafe fn several(gl: &glow::Context, [w, h]: [i32; 2], samples: i32) -> Option<(glow::Framebuffer, [glow::Renderbuffer; 2])> {
    let buffer = gl.create_framebuffer().ok()?;
    gl.bind_framebuffer(glow::FRAMEBUFFER, Some(buffer));
    let stores = [gl.create_renderbuffer().ok()?, gl.create_renderbuffer().ok()?];
    let uses = [(glow::RGBA16F, glow::COLOR_ATTACHMENT0), (glow::DEPTH_COMPONENT24, glow::DEPTH_ATTACHMENT)];
    for (store, (format, place)) in stores.iter().zip(uses) {
        gl.bind_renderbuffer(glow::RENDERBUFFER, Some(*store));
        gl.renderbuffer_storage_multisample(glow::RENDERBUFFER, samples, format, w, h);
        gl.framebuffer_renderbuffer(glow::FRAMEBUFFER, place, glow::RENDERBUFFER, Some(*store));
    }
    gl.bind_renderbuffer(glow::RENDERBUFFER, None);
    if gl.check_framebuffer_status(glow::FRAMEBUFFER) == glow::FRAMEBUFFER_COMPLETE {
        return Some((buffer, stores));
    }
    gl.delete_framebuffer(buffer);
    stores.iter().for_each(|r| gl.delete_renderbuffer(*r));
    None
}

/// The programs of each step, from the image of the scene to the screen.
struct Passes {
    ao: Program,
    around: Program,
    add: Program,
    bright: Program,
    blur: Program,
    show: Program,
    show_deep: Program,
    /// Triangles that cover the whole picture need no corners of their own.
    nothing: glow::VertexArray,
}

pub struct Post {
    passes: Passes,
    targets: Vec<Targets>,
    samples: i32,
}

impl Post {
    pub unsafe fn new(gl: &glow::Context) -> Result<Post, String> {
        let wanted = std::env::var("CRYO_POST_MSAA").ok().and_then(|v| v.parse().ok()).unwrap_or(4);
        let pass = |fs: &str| Program::new(gl, QUAD_VS, fs, &[]);
        let passes = Passes {
            ao: pass(&ao_fs())?,
            around: pass(&around_fs())?,
            add: pass(&add_fs())?,
            bright: pass(&bright_fs())?,
            blur: pass(BLUR_FS)?,
            show: pass(&show_fs(false))?,
            show_deep: pass(&show_fs(true))?,
            nothing: gl.create_vertex_array()?,
        };
        Ok(Post { passes, targets: vec![], samples: gl.get_parameter_i32(glow::MAX_SAMPLES).min(wanted) })
    }

    /// The images for a view, made on first use. The ones not used for a while are freed (resizing a
    /// panel would otherwise pile them up).
    pub unsafe fn targets(&mut self, gl: &glow::Context, shape: Shape, frame: u64) -> Option<usize> {
        if let Some(i) = self.targets.iter().position(|t| t.shape == shape) {
            self.targets[i].last_used = frame;
            return Some(i);
        }
        let mut i = 0;
        while i < self.targets.len() {
            if frame.saturating_sub(self.targets[i].last_used) > 120 {
                self.targets.swap_remove(i).delete(gl);
            } else {
                i += 1;
            }
        }
        let mut t = Targets::new(gl, shape, self.samples).ok()?;
        t.last_used = frame;
        self.targets.push(t);
        Some(self.targets.len() - 1)
    }

    /// Gets ready to draw the scene into the images `target`.
    pub unsafe fn begin(&mut self, gl: &glow::Context, target: usize) {
        let t = &mut self.targets[target];
        (t.depth_known, t.ready) = (false, None);
        gl.bind_framebuffer(glow::FRAMEBUFFER, Some(t.several.map_or(t.scene, |s| s.0)));
        gl.viewport(0, 0, t.shape.size[0], t.shape.size[1]);
        gl.disable(glow::SCISSOR_TEST);
        gl.clear_color(0.0, 0.0, 0.0, 0.0);
        gl.clear(glow::COLOR_BUFFER_BIT);
    }

    /// Gets ready to write how far things went, over what is solid, which was drawn already.
    pub unsafe fn begin_motion(&self, gl: &glow::Context, target: usize) {
        if let Some((_, [alone, _])) = self.targets[target].motion {
            gl.bind_framebuffer(glow::FRAMEBUFFER, Some(alone));
            // more than 9: it stands still
            gl.clear_buffer_f32_slice(glow::COLOR, 0, &[10.0, 0.0, 0.0, 0.0]);
        }
    }

    /// Gets ready to draw what lets the things behind it show through. Tells how far what was drawn
    /// so far is, if someone will read it.
    pub unsafe fn begin_veils(&mut self, gl: &glow::Context, target: usize, reads: bool) -> Option<glow::Texture> {
        let t = &mut self.targets[target];
        let mut depth = None;
        if reads {
            if let Some((several, _)) = t.several {
                blit(gl, several, t.scene, t.shape.size, glow::DEPTH_BUFFER_BIT);
                t.depth_known = true;
                depth = Some(t.depth);
            } else {
                if t.depth_copy.is_none() {
                    let copy = texture(gl, t.shape.size, Kind::Depth);
                    t.depth_copy = copy.and_then(|copy| Ok((framebuffer(gl, &[], Some(copy))?, copy))).ok();
                }
                if let Some((buffer, copy)) = t.depth_copy {
                    blit(gl, t.scene, buffer, t.shape.size, glow::DEPTH_BUFFER_BIT);
                    depth = Some(copy);
                }
            }
        }
        let buffer = match (&t.several, &t.motion) {
            (Some((several, _)), _) => *several,
            (_, Some((_, [_, both]))) => *both,
            _ => t.scene,
        };
        gl.bind_framebuffer(glow::FRAMEBUFFER, Some(buffer));
        depth
    }

    /// From what was drawn into the images `target` to the picture that `show` puts on the screen: the
    /// light of the surroundings, and the pictures before this one. `effects`: without them the
    /// colours are the ones to be seen, and not amounts of light.
    pub unsafe fn finish(&mut self, gl: &glow::Context, target: usize, f: &RenderFrame, effects: bool, smooth: Option<(&mut Sum, &Step)>) {
        let (passes, t) = (&self.passes, &mut self.targets[target]);
        if let Some((several, _)) = t.several {
            blit(gl, several, t.scene, t.shape.size, glow::COLOR_BUFFER_BIT);
            if !t.depth_known {
                blit(gl, several, t.scene, t.shape.size, glow::DEPTH_BUFFER_BIT);
            }
        }
        gl.disable(glow::DEPTH_TEST);
        gl.bind_vertex_array(Some(passes.nothing));
        let turn = smooth.as_ref().map_or(0.0, |(_, step)| step.turn as f32);
        let picture = if f.ssao > 0.0 || f.reflections > 0.0 || f.indirect > 0.0 { passes.surroundings(gl, t, f, turn) } else { None };
        let picture = picture.unwrap_or(t.color);
        t.ready = Some((picture, false, [0.0; 2]));
        if let Some((sum, step)) = smooth {
            if let Some(sum) = passes.add(gl, t, picture, sum, step, effects, f.flat()) {
                t.ready = Some((sum, true, step.aside.to_array()));
            }
        }
    }

    /// Whether `show` has something to show again.
    pub fn ready(&self, target: usize) -> bool {
        self.targets[target].ready.is_some()
    }

    /// Puts the picture on the screen, with bloom, the tone curve and all that.
    pub unsafe fn show(&self, gl: &glow::Context, target: usize, f: &RenderFrame, effects: bool, screen: Option<glow::Framebuffer>, viewport: [i32; 4]) {
        let (passes, t) = (&self.passes, &self.targets[target]);
        let Some((picture, sum, aside)) = t.ready else { return };
        gl.disable(glow::DEPTH_TEST);
        gl.bind_vertex_array(Some(passes.nothing));
        let bloom = effects && f.bloom > 0.0;
        if bloom {
            // (the part of the window where the view is says nothing about the images of bloom)
            gl.disable(glow::SCISSOR_TEST);
            passes.bloom(gl, t, picture, sum);
        }
        gl.viewport(viewport[0], viewport[1], viewport[2], viewport[3]);
        gl.enable(glow::SCISSOR_TEST);
        let deep = f.grid || !f.lines.is_empty();
        if deep {
            gl.enable(glow::DEPTH_TEST);
            gl.depth_func(glow::ALWAYS);
        }
        gl.depth_mask(deep);
        let p = if deep { &passes.show_deep } else { &passes.show };
        p.choose(gl);
        p.picture(gl, "u_color", 0, Some(picture));
        p.picture(gl, "u_depth", 1, Some(t.depth));
        p.picture(gl, "u_bloom", 2, Some(t.halves[1].texture));
        p.int(gl, "u_effects", effects as i32);
        p.int(gl, "u_sum", sum as i32);
        p.float(gl, "u_bloom_amount", if bloom { f.bloom } else { 0.0 });
        p.vec2(gl, "u_aside", aside);
        // enlarging a smaller picture: sharp filter, and sharpening that grows with the stretch
        let scale = t.shape.size[0] as f32 / viewport[2].max(1) as f32;
        let sharpen = std::env::var("CRYO_SHARP").as_deref() != Ok("0");
        p.int(gl, "u_enlarge", (scale < 0.999 && sharpen) as i32);
        let lost = if scale < 0.999 { (0.25 + (1.0 - scale) * 0.6).min(0.55) } else { 0.0 };
        p.float(gl, "u_sharpen", if sharpen { lost } else { 0.0 });
        gl.bind_framebuffer(glow::FRAMEBUFFER, screen);
        gl.draw_arrays(glow::TRIANGLES, 0, 3);
        gl.depth_func(glow::LEQUAL);
        gl.depth_mask(true);
        for unit in (0..5).rev() {
            gl.active_texture(glow::TEXTURE0 + unit);
            gl.bind_texture(glow::TEXTURE_2D, None);
        }
    }
}

/// Draws on the whole of a picture. It is cleared before, for the cards that work on a small piece of
/// it at a time (the ones of Apple): they would first bring there what the picture had.
unsafe fn cover(gl: &glow::Context, buffer: glow::Framebuffer) {
    gl.bind_framebuffer(glow::FRAMEBUFFER, Some(buffer));
    gl.clear(glow::COLOR_BUFFER_BIT);
    gl.draw_arrays(glow::TRIANGLES, 0, 3);
}

impl Passes {
    /// The picture with occlusion, bounced light and reflections.
    unsafe fn surroundings(&self, gl: &glow::Context, t: &mut Targets, f: &RenderFrame, turn: f32) -> Option<glow::Texture> {
        if t.around.is_none() {
            t.around = Image::new(gl, t.shape.size, Kind::Color).ok();
        }
        let around = t.around.as_ref()?;
        let [w, h] = t.shape.size;
        let ready = |p: &Program| {
            p.choose(gl);
            p.picture(gl, "u_depth", 0, Some(t.depth));
            p.picture(gl, "u_color", 1, Some(t.color));
            p.mat4(gl, "u_inv_proj", &f.proj.inverse());
            p.mat4(gl, "u_proj", &f.proj);
            p.vec2(gl, "u_texel", [1.0 / w as f32, 1.0 / h as f32]);
            p.float(gl, "u_turn", turn);
            p.float(gl, "u_gi", f.indirect.clamp(0.0, 3.0));
        };
        // occlusion and bounced light at half size: both are soft, and the next pass smooths them
        if f.ssao > 0.0 || f.indirect > 0.0 {
            gl.viewport(0, 0, (w / 2).max(1), (h / 2).max(1));
            ready(&self.ao);
            self.ao.float(gl, "u_radius", 0.7);
            self.ao.float(gl, "u_ssao", f.ssao);
            cover(gl, t.halves[0].buffer);
        }
        gl.viewport(0, 0, w, h);
        ready(&self.around);
        self.around.picture(gl, "u_ao", 2, Some(t.halves[0].texture));
        self.around.float(gl, "u_ssao", f.ssao);
        self.around.float(gl, "u_ssr", f.reflections);
        cover(gl, around.buffer);
        Some(around.texture)
    }

    /// Joins the picture to the ones before it.
    unsafe fn add(&self, gl: &glow::Context, t: &Targets, picture: glow::Texture, sum: &mut Sum, step: &Step, light: bool, flat: bool) -> Option<glow::Texture> {
        let (motion, _) = t.motion?;
        let [w, h] = t.shape.size;
        let [before, now] = sum.turn(gl, t.shape.size)?;
        gl.viewport(0, 0, w, h);
        let p = &self.add;
        p.choose(gl);
        p.picture(gl, "u_color", 0, Some(picture));
        p.picture(gl, "u_depth", 1, Some(t.depth));
        p.picture(gl, "u_motion", 2, Some(motion));
        p.picture(gl, "u_sum", 3, Some(before.sum));
        p.picture(gl, "u_paces", 4, Some(before.paces));
        p.mat4(gl, "u_back", &step.back);
        p.mat4(gl, "u_older", &step.older);
        p.int(gl, "u_flat", flat as i32);
        p.vec3s(gl, "u_soft[0]", &step.soft());
        p.vec2(gl, "u_aside", [step.aside.x / w as f32, step.aside.y / h as f32]);
        p.int(gl, "u_fresh", step.fresh as i32);
        p.int(gl, "u_light", light as i32);
        cover(gl, now.buffer);
        Some(now.sum)
    }

    /// The bright parts at half size, blurred twice each way.
    unsafe fn bloom(&self, gl: &glow::Context, t: &Targets, picture: glow::Texture, sum: bool) {
        let [w, h] = t.shape.size;
        let half = [(w / 2).max(1), (h / 2).max(1)];
        gl.viewport(0, 0, half[0], half[1]);
        self.bright.choose(gl);
        self.bright.picture(gl, "u_src", 0, Some(picture));
        self.bright.vec2(gl, "u_texel", [1.0 / w as f32, 1.0 / h as f32]);
        self.bright.int(gl, "u_sum", sum as i32);
        cover(gl, t.halves[1].buffer);
        self.blur.choose(gl);
        for pass in 0..4 {
            let (from, to) = (1 + pass % 2, 2 - pass % 2);
            self.blur.picture(gl, "u_src", 0, Some(t.halves[from].texture));
            let spread = 1.0 + (pass / 2) as f32 * 1.5;
            self.blur.vec2(gl, "u_step", if pass % 2 == 0 { [spread / half[0] as f32, 0.0] } else { [0.0, spread / half[1] as f32] });
            cover(gl, t.halves[to].buffer);
        }
    }
}

/// Copies the pixels of one set of images to another of the same size.
unsafe fn blit(gl: &glow::Context, from: glow::Framebuffer, to: glow::Framebuffer, [w, h]: [i32; 2], what: u32) {
    gl.bind_framebuffer(glow::READ_FRAMEBUFFER, Some(from));
    gl.bind_framebuffer(glow::DRAW_FRAMEBUFFER, Some(to));
    gl.blit_framebuffer(0, 0, w, h, 0, 0, w, h, what, glow::NEAREST);
}
