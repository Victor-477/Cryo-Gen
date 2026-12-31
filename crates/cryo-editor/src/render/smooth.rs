//! Smooth edges by adding pictures up. Each picture is drawn moved by a fraction of a pixel, and
//! what it saw is joined to what the ones before it saw of the same places of the world: after a
//! few, a pixel holds what many samples in it would. It also calms what more samples for the edges
//! of the meshes do not help with: leaves, wire fences, glints. (Other engines call this TAA.)

use super::post::{framebuffer, texture, Kind, SEEN, SHARP};
use super::shaders::{COPIES, HOLES, LISTS};
use super::RenderFrame;
use eframe::glow::{self, HasContext};
use glam::{DMat4, Mat4, Vec2, Vec3};
use std::collections::HashMap;
use std::sync::Arc;

/// After this many pictures, moved to as many places, all of a pixel was seen evenly.
const TURNS: u32 = 16;
/// And after so many of them that show the same, one more would not change what is seen.
pub const SETTLED: u32 = TURNS * 2;
/// How much finer than the pixels textures are read, as a power of two: all that is added up shows it.
pub const FINER: f32 = -1.0;
/// Frames of any view after which the last picture of this one is too old to go on from it.
const OLD: u64 = 12;

/// The programs that write how far what moves went, on what was drawn already.
pub fn moving_vs() -> String {
    format!(
        "{LISTS}{COPIES}{}",
        r#"
uniform mat4 u_view_proj;
uniform mat4 u_last;
// it must fall on the same pixels as when it was drawn
invariant gl_Position;
out vec2 v_uv;
out vec3 v_now;
out vec3 v_last;
void main() {
    int copy = listed(u_first + gl_InstanceID) * 8;
    vec4 more = number(copy + 3);
    vec3 p = a_pos, q = a_pos, n = a_normal;
    bend(more.w, false, p, n);
    bend(more.w, true, q, n);
    if (u_skin >= 0 && more.x >= 0.0) {
        p = moved(held(int(more.x) + u_skin), p);
        q = moved(held(int(more.y) + u_skin), q);
    }
    v_uv = a_uv;
    vec3 world = moved(move_at(copy), p);
    gl_Position = u_view_proj * vec4(world, 1.0);
    v_now = gl_Position.xyw;
    v_last = (u_last * vec4(moved(move_at(copy + 5), q), 1.0)).xyw;
}
"#
    )
}

pub fn moving_fs() -> String {
    format!(
        "{HOLES}{}",
        r#"
in vec2 v_uv;
in vec3 v_now;
in vec3 v_last;
out vec4 frag;
uniform sampler2D u_tex;
uniform vec2 u_aside;
void main() {
    float far;
    if (texture(u_tex, v_uv, u_finer).a < hole_under(v_uv * vec2(textureSize(u_tex, 0)), far)) discard;
    frag = vec4((v_now.xy / v_now.z - v_last.xy / v_last.z) * 0.5 - u_aside, 0.0, 0.0);
}
"#
    )
}

/// Joins a picture to the sum of the ones before it.
pub fn add_fs() -> String {
    format!(
        "in vec2 v_uv;\nout vec4 frag;\nout vec4 motion;\n{SHARP}{SEEN}{}",
        r#"
uniform sampler2D u_color;
uniform sampler2D u_depth;
// how far what moves went since the last picture, or more than 9 for what stands still; and where
// see-through things and particles are on top, how much of this picture must be seen
uniform sampler2D u_motion;
// the sum so far, and how many pictures it is made of
uniform sampler2D u_sum;
// of the nearest thing around each place of the last picture: how far it went, how near it was, and
// more than 0 if it is so thin that a picture may miss it
uniform sampler2D u_paces;
uniform mat4 u_back;   // from a place in this picture to where it was in the last one
uniform mat4 u_older;  // and in the one before the last
uniform vec2 u_aside;  // how far this picture was moved
uniform int u_fresh;   // there is nothing to add to
uniform int u_light;   // the colours are amounts of light, with no limit
uniform int u_flat;    // things do not look smaller far away
uniform vec3 u_soft[3]; // how much each of the 3 x 3 pixels around counts, for the place not moved
vec3 color_at(ivec2 p) {
    vec3 c = texelFetch(u_color, p, 0).rgb;
    if (any(isnan(c)) || any(isinf(c))) return vec3(0.0);
    return u_light == 1 ? seen(c) : c;
}
vec3 split(vec3 c) { return vec3(dot(c, vec3(0.25, 0.5, 0.25)), (c.r - c.b) * 0.5, dot(c, vec3(-0.25, 0.5, -0.25))); }
vec3 joined(vec3 c) { return max(vec3(c.x + c.y - c.z, c.x + c.z, c.x - c.y - c.z), vec3(0.0)); }
vec2 on_screen(vec4 p) { return p.xy / p.w * 0.5 + 0.5; }
bool inside(vec2 p) { return p.x > 0.0 && p.y > 0.0 && p.x < 1.0 && p.y < 1.0; }
float depth_at(ivec2 p) { return texelFetch(u_depth, clamp(p, ivec2(0), textureSize(u_depth, 0) - 1), 0).r; }
void main() {
    ivec2 at = ivec2(gl_FragCoord.xy), size = textureSize(u_color, 0), nearest = at;
    // the colours around, and the nearest thing there: the edge of what moves moves with it
    vec3 here = vec3(0.0), sum = vec3(0.0), squares = vec3(0.0);
    vec3 soft = vec3(0.0);
    float depth = 2.0;
    for (int x = -1; x <= 1; x++)
        for (int y = -1; y <= 1; y++) {
            ivec2 p = clamp(at + ivec2(x, y), ivec2(0), size - 1);
            vec3 c = split(color_at(p));
            sum += c;
            squares += c * c;
            if (x == 0 && y == 0) here = c;
            soft += c * u_soft[x + 1][y + 1];
            float d = depth_at(p);
            if (d < depth) { depth = d; nearest = p; }
        }
    // what is seen for the first time takes something from the pixels around: smoother than nothing
    frag = vec4(joined(soft), 1.0);

    // where it was
    vec2 place = (vec2(nearest) + 0.5) / vec2(size);
    vec4 spot = vec4(vec3(place, depth) * 2.0 - 1.0, 1.0), last = u_back * spot;
    vec2 by_camera = place - u_aside - on_screen(last);
    vec2 went = texelFetch(u_motion, nearest, 0).xy;
    if (went.x > 9.0) went = by_camera;
    // thinner than a pixel: what is on both sides of it is farther
    float near = 1.0 - depth, far = 1.0 - near * 0.95;
    bool upright = depth_at(nearest - ivec2(1, 0)) > far && depth_at(nearest + ivec2(1, 0)) > far;
    bool lying = depth_at(nearest - ivec2(0, 1)) > far && depth_at(nearest + ivec2(0, 1)) > far;
    motion = vec4(went, near, upright || lying ? 1.0 : 0.0);
    vec2 from = v_uv - went;
    if (u_fresh == 1 || !inside(from)) return;

    // what was there in the last picture, and how it would have gone on: as before, plus what the
    // camera does differently now
    ivec2 there = ivec2(from * vec2(size));
    vec4 had = texelFetch(u_paces, there, 0);
    vec2 goes_on = had.xy + by_camera - (on_screen(last) - on_screen(u_older * spot));
    float nearer = had.z / max(0.5 - last.z / last.w * 0.5, 1e-7);
    float apart = length((goes_on - went) * vec2(size));
    // it was thin and must still be here: this picture missed it
    bool missed = false;
    if (had.w > 0.05 && nearer > 1.03 && apart < 1.0 && inside(v_uv - goes_on)) {
        ivec2 was = ivec2((v_uv - goes_on) * vec2(size));
        vec4 same = texelFetch(u_paces, was, 0);
        if (same.w > 0.05 && abs(1.0 - same.z / had.z) < 0.05) {
            missed = true;
            went = goes_on;
            from = v_uv - went;
            there = was;
            // (for so many pictures it is remembered)
            motion = vec4(went, same.z, same.w - 0.125);
        }
    }
    vec3 old = split(sharp_sample(u_sum, from).rgb);
    float count = texelFetch(u_sum, there, 0).a;
    float still = max(1.0 - 3.0 * length(went * vec2(size)), 0.0);
    if (!missed) {
        // what is far from all the colours around is not there any more: a trail, an old shadow
        vec3 mean = sum / 9.0;
        vec3 most = sqrt(max(squares / 9.0 - mean * mean, vec3(0.0))) * (1.0 + 1.5 * still) + 0.002;
        vec3 off = abs(old - mean) / most;
        old = mean + (old - mean) / max(max(max(off.x, off.y), off.z), 1.0);
        // it was behind something, or not there at all, if something else was: nearer or farther, and
        // that went another way
        float other = u_flat == 1 ? 1.0 : smoothstep(0.02, 0.08, abs(1.0 - nearer));
        count *= 1.0 - other * smoothstep(0.5, 1.5, apart);
    }
    // the sum of what moves gets softer each time that it is read between its pixels: it is made of
    // fewer pictures
    count = min(count, mix(5.0, 32.0, still));
    // what is drawn on top does not move with what is behind it
    float share = max(1.0 / (count + 1.0), min(texelFetch(u_motion, at, 0).z, 0.95));
    here = mix(soft, here, clamp(count / 3.0, 0.0, 1.0));
    frag = vec4(joined(mix(old, here, share)), 1.0 / share);
}
"#
    )
}

type Joints = Arc<Vec<Vec<Mat4>>>;

/// How something was in the last picture.
#[derive(Clone)]
pub struct Thing {
    mark: u64,
    pub model: Mat4,
    pub joints: Option<Joints>,
    pub morphs: Option<Arc<Vec<f32>>>,
}

/// What is kept of a picture for the next one: the sum so far, and how far things went.
pub struct Kept {
    pub buffer: glow::Framebuffer,
    pub sum: glow::Texture,
    pub paces: glow::Texture,
}

/// The sum of the last pictures of a view.
#[derive(Default)]
pub struct Sum {
    /// The last one, and the one before it, to add to: they take turns.
    images: Option<([Kept; 2], [i32; 2])>,
    turn: u32,
    last: Option<Last>,
}

struct Last {
    frame: u64,
    view_proj: DMat4,
    /// The one of the picture before it.
    older: DMat4,
    place: Vec3,
    ahead: Vec3,
    things: HashMap<u64, Thing>,
}

/// How a picture is joined to the ones before it.
pub struct Step {
    pub turn: u32,
    /// How far it is moved, in pixels.
    pub aside: Vec2,
    /// What the camera saw is drawn with this one: moved.
    pub view_proj: Mat4,
    /// The one of the last picture, not moved.
    pub last_view_proj: Mat4,
    /// From a place in this picture (as in OpenGL, from -1 to 1) to where it was in the last one.
    pub back: Mat4,
    /// And in the one before the last.
    pub older: Mat4,
    /// The last picture shows something else: it is of no use.
    pub fresh: bool,
    /// Of each thing that moved since the last picture, how it was in it.
    pub before: Vec<Option<Thing>>,
}

impl Step {
    /// How much each of the 3 x 3 pixels around one counts, for a picture that was not moved: the
    /// columns, each from the bottom to the top.
    pub fn soft(&self) -> [[f32; 3]; 3] {
        let away = |x: usize, y: usize| Vec2::new(x as f32 - 1.0, y as f32 - 1.0) - self.aside;
        let some = [0, 1, 2].map(|x| [0, 1, 2].map(|y| (-2.0 * away(x, y).length_squared()).exp()));
        let sum: f32 = some.as_flattened().iter().sum();
        some.map(|column| column.map(|k| k / sum))
    }
}

/// The digits of a number after the point, the other way around: places that fill a line evenly.
fn evenly(mut i: u32, base: u32) -> f32 {
    let (mut place, mut step) = (0.0, 1.0);
    while i > 0 {
        step /= base as f32;
        place += (i % base) as f32 * step;
        i /= base;
    }
    place
}

/// Where in the pixel the samples of a picture fall, from its middle.
fn aside(turn: u32) -> Vec2 {
    let place = |i: u32| Vec2::new(evenly(i, 2), evenly(i, 3));
    let middle = (1..=TURNS).map(place).sum::<Vec2>() / TURNS as f32;
    place(turn % TURNS + 1) - middle
}

impl Sum {
    /// Gets ready for a picture of `size` pixels. `marks`: of its things (see `Groups`).
    pub fn step(&mut self, f: &RenderFrame, marks: &[u64], size: [i32; 2], frame: u64) -> Step {
        self.turn = self.turn.wrapping_add(1);
        let aside = aside(self.turn);
        let moved = (aside * 2.0 / Vec2::new(size[0] as f32, size[1] as f32)).extend(0.0);
        // (with more digits than the card has: the differences between two pictures are very small)
        let view_proj = f.proj.as_dmat4() * f.view.as_dmat4();
        let now_moved = DMat4::from_translation(moved.as_dvec3()) * view_proj;
        let ahead = -f.view.inverse().z_axis.truncate();
        let last = self.last.take().filter(|last| {
            // a cut to another camera, or a jump
            let jumped = last.place.distance(f.cam_pos) > 3.0 || last.ahead.dot(ahead) < 0.9;
            frame - last.frame < OLD && !(jumped && !f.flat())
        });
        let mut things = HashMap::with_capacity(f.items.len());
        let mut before = vec![None; f.items.len()];
        for (i, item) in f.items.iter().enumerate().filter(|(_, item)| item.in_view) {
            let now = Thing { mark: marks[i], model: item.model, joints: item.joints.clone(), morphs: item.morphs.clone() };
            let was = last.as_ref().and_then(|last| last.things.get(&item.id));
            before[i] = was.filter(|was| was.mark != now.mark).cloned();
            things.insert(item.id, now);
        }
        let fresh = last.is_none() || self.images.is_none();
        let (last_view_proj, older) = last.map_or((view_proj, view_proj), |last| (last.view_proj, last.older));
        self.last = Some(Last { frame, view_proj, older: last_view_proj, place: f.cam_pos, ahead, things });
        let unmoved = now_moved.inverse();
        Step {
            turn: self.turn % 64,
            aside,
            view_proj: Mat4::from_translation(moved) * f.proj * f.view,
            last_view_proj: last_view_proj.as_mat4(),
            back: (last_view_proj * unmoved).as_mat4(),
            older: (older * unmoved).as_mat4(),
            fresh,
            before,
        }
    }

    /// Where to add the next picture to: what was kept so far, and where the new one goes.
    pub unsafe fn turn(&mut self, gl: &glow::Context, size: [i32; 2]) -> Option<[&Kept; 2]> {
        if self.images.as_ref().is_none_or(|(_, had)| *had != size) {
            let made = [Kept::new(gl, size).ok()?, Kept::new(gl, size).ok()?];
            // a picture with more pixels, or with fewer, goes on from what there was
            if let Some((had, old)) = &self.images {
                had[0].copy(gl, *old, &made[0], size);
            }
            self.delete(gl);
            self.images = Some((made, size));
        }
        let (images, _) = self.images.as_mut()?;
        images.swap(0, 1);
        Some([&images[1], &images[0]])
    }

    pub unsafe fn delete(&mut self, gl: &glow::Context) {
        if let Some((images, _)) = self.images.take() {
            for image in images {
                gl.delete_framebuffer(image.buffer);
                gl.delete_texture(image.sum);
                gl.delete_texture(image.paces);
            }
        }
    }
}

impl Kept {
    unsafe fn new(gl: &glow::Context, size: [i32; 2]) -> Result<Kept, String> {
        let (sum, paces) = (texture(gl, size, Kind::Color)?, texture(gl, size, Kind::Exact)?);
        Ok(Kept { buffer: framebuffer(gl, &[sum, paces], None)?, sum, paces })
    }

    /// Copies all of it to one with another size.
    unsafe fn copy(&self, gl: &glow::Context, [w, h]: [i32; 2], to: &Kept, [x, y]: [i32; 2]) {
        let both = [glow::COLOR_ATTACHMENT0, glow::COLOR_ATTACHMENT1];
        gl.bind_framebuffer(glow::READ_FRAMEBUFFER, Some(self.buffer));
        gl.bind_framebuffer(glow::DRAW_FRAMEBUFFER, Some(to.buffer));
        for (i, filter) in [glow::LINEAR, glow::NEAREST].into_iter().enumerate() {
            let mut only = [glow::NONE; 2];
            only[i] = both[i];
            gl.read_buffer(both[i]);
            gl.draw_buffers(&only);
            gl.blit_framebuffer(0, 0, w, h, 0, 0, x, y, glow::COLOR_BUFFER_BIT, filter);
        }
        gl.draw_buffers(&both);
        gl.read_buffer(both[0]);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_samples_fill_a_pixel_evenly() {
        let places: Vec<Vec2> = (0..TURNS).map(aside).collect();
        assert!(places.iter().sum::<Vec2>().length() < 1e-4);
        assert!(places.iter().all(|p| p.abs().max_element() <= 0.55), "{places:?}");
        // each quarter of the pixel gets as many
        for (x, y) in [(1.0, 1.0), (-1.0, 1.0), (1.0, -1.0), (-1.0, -1.0)] {
            let n = places.iter().filter(|p| p.x * x > 0.0 && p.y * y > 0.0).count();
            assert!((3..=5).contains(&n), "{n}");
        }
    }
}
