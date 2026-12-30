//! The programs that the graphics card runs for each corner and each pixel.

/// Reading the lists of the frame (see `Numbers`).
pub const LISTS: &str = r#"
uniform sampler2D u_numbers;
uniform usampler2D u_lists;
vec4 number(int i) { return texelFetch(u_numbers, ivec2(i & 1023, i >> 10), 0); }
int listed(int i) { return int(texelFetch(u_lists, ivec2(i & 1023, i >> 10), 0).r); }
"#;

/// What the programs that draw meshes share: finding the numbers of each copy in the lists of the
/// frame (see `batch::describe`), and moving corners with them.
pub const COPIES: &str = r#"
in vec3 a_pos;
in vec3 a_normal;
in vec2 a_uv;
in vec4 a_joints;
in vec4 a_weights;
// where the list of the copies of this call begins
uniform int u_first;
// where the joints of this part begin among those of the copy; -1 = no skeleton moves it
uniform int u_skin;
// the rows of a matrix that say something: the last one is always 0 0 0 1
struct Move { vec4 x; vec4 y; vec4 z; };
Move move_at(int i) { return Move(number(i), number(i + 1), number(i + 2)); }
vec3 moved(Move m, vec3 p) { vec4 q = vec4(p, 1.0); return vec3(dot(m.x, q), dot(m.y, q), dot(m.z, q)); }
vec3 turned(Move m, vec3 v) { return vec3(dot(m.x.xyz, v), dot(m.y.xyz, v), dot(m.z.xyz, v)); }
// the mix of the joints that hold this corner
Move held(int joints) {
    Move a = move_at(joints + int(a_joints.x) * 3), b = move_at(joints + int(a_joints.y) * 3);
    Move c = move_at(joints + int(a_joints.z) * 3), d = move_at(joints + int(a_joints.w) * 3);
    vec4 w = a_weights;
    return Move(a.x * w.x + b.x * w.y + c.x * w.z + d.x * w.w,
                a.y * w.x + b.y * w.y + c.y * w.z + d.y * w.w,
                a.z * w.x + b.z * w.y + c.z * w.z + d.z * w.w);
}
// how far the morphs take the corners of this part, and how they turn their normals (see `Moves`)
uniform sampler2D u_moves;
// which part of its model this is; -1 = no morph bends it
uniform int u_part;
// Bends this corner. `table`: where what is said about the parts of this copy begins; -1 = nothing
// bends it. `old`: as it was in the last picture.
void bend(float table, bool old, inout vec3 p, inout vec3 n) {
    if (u_part < 0 || table < 0.0) return;
    vec4 some = number(int(table) + u_part);
    int first = int(old ? some.z : some.x), end = first + int(old ? some.w : some.y);
    for (int i = first; i < end; i++) {
        vec4 b = number(i);
        int at = gl_VertexID - int(b.y);
        if (at >= 0 && at < int(b.z)) {
            at = int(b.x) + at * 2;
            p += b.w * texelFetch(u_moves, ivec2(at & 4095, at >> 12), 0).xyz;
            n += b.w * texelFetch(u_moves, ivec2((at + 1) & 4095, (at + 1) >> 12), 0).xyz;
        }
    }
}
"#;

pub fn mesh_vs() -> String {
    format!(
        "{LISTS}{COPIES}{}",
        r#"
uniform mat4 u_view_proj;
uniform float u_outline;
// what moves is drawn once more, by another program, on the same pixels (see smooth.rs)
invariant gl_Position;
out vec3 v_world;
out vec3 v_normal;
out vec2 v_uv;
flat out vec4 v_look;
flat out int v_which;
void main() {
    int copy = listed(u_first + gl_InstanceID) * 8;
    Move m = move_at(copy);
    vec4 more = number(copy + 3);
    vec3 p = a_pos, n = a_normal;
    bend(more.w, false, p, n);
    if (u_skin >= 0 && more.x >= 0.0) {
        Move s = held(int(more.x) + u_skin);
        p = moved(s, p);
        n = turned(s, n);
    }
    v_world = moved(m, p);
    // normals turn like the faces: by the cofactors of the matrix, which exist even for an object
    // flattened to nothing (a mirrored object needs the opposite sign)
    vec3 side = cross(m.y.xyz, m.z.xyz);
    n = vec3(dot(side, n), dot(cross(m.z.xyz, m.x.xyz), n), dot(cross(m.x.xyz, m.y.xyz), n));
    if (dot(side, m.x.xyz) < 0.0) n = -n;
    float len2 = dot(n, n);
    v_normal = len2 > 0.0 ? n * inversesqrt(len2) : vec3(0.0);
    v_uv = a_uv;
    v_look = number(copy + 4);
    v_which = int(more.z);
    gl_Position = u_view_proj * vec4(v_world, 1.0);
    if (u_outline > 0.0) {
        v_world += v_normal * u_outline * max(gl_Position.w, 0.1);
        gl_Position = u_view_proj * vec4(v_world, 1.0);
    }
}
"#
    )
}

pub fn depth_vs() -> String {
    format!(
        "{LISTS}{COPIES}{}",
        r#"
uniform mat4 u_view_proj;
out vec2 v_uv;
void main() {
    v_uv = a_uv;
    int copy = listed(u_first + gl_InstanceID) * 8;
    vec3 p = a_pos, n = a_normal;
    if (u_skin >= 0 || u_part >= 0) {
        vec4 more = number(copy + 3);
        bend(more.w, false, p, n);
        if (u_skin >= 0 && more.x >= 0.0) p = moved(held(int(more.x) + u_skin), p);
    }
    gl_Position = u_view_proj * vec4(moved(move_at(copy), p), 1.0);
}
"#
    )
}

pub const DEPTH_FS: &str = r#"
void main() {}
"#;

/// Where solid things have holes: where their picture is clearer than what `hole_under` says. The
/// smaller versions of a picture say how much of each of their pixels is not a hole (see
/// `texcomp::mip_chain`): there, more than half of it must be. From farther, where many holes fit in
/// a pixel, that part of the pixels is drawn, or of the pictures, when they are added up.
pub const HOLES: &str = r#"
// less than 0: pictures are added up, and textures can be finer than the pixels
uniform float u_finer;
// which one of them this is; less than 0: they are not added up
uniform float u_turn;
// all of them once, so that the ones close to each other are very different
float in_order(vec2 p) { return fract(52.9829189 * fract(dot(p, vec2(0.06711056, 0.00583715)))); }
// `at`: the place in the picture, in pixels; `far`: from 0, where the holes are seen one by one, to 1
float hole_under(vec2 at, out float far) {
    vec2 a = dFdx(at), b = dFdy(at);
    float smaller = max(0.5 * log2(max(max(dot(a, a), dot(b, b)), 1e-12)) + u_finer, 0.0);
    far = min(smaller * 0.5, 1.0);
    if (far <= 0.0) return 0.3;
    // each face in its own order: with several leaves in a pixel, not all have their hole there
    float order = u_turn < 0.0
        ? in_order(mod(floor(at / exp2(floor(smaller + 0.5))), 64.0))
        : fract(in_order(floor(gl_FragCoord.xy) + 5.588238 * u_turn) + float(gl_PrimitiveID % 64) * 0.618034);
    return mix(mix(0.3, 0.5, min(smaller, 1.0)), max(order, 0.004), far);
}
"#;

/// The shadow of what lets some light through: leaves with holes, glass.
pub fn cut_fs() -> String {
    format!("{HOLES}{CUT_FS}")
}

const CUT_FS: &str = r#"
in vec2 v_uv;
uniform sampler2D u_tex;
uniform float u_opacity;
// the order in which the pixels of each block of 4 x 4 go dark as something gets more solid
const float order[16] = float[](0., 8., 2., 10., 12., 4., 14., 6., 3., 11., 1., 9., 15., 7., 13., 5.);
void main() {
    float a = texture(u_tex, v_uv).a, far;
    float under = hole_under(v_uv * vec2(textureSize(u_tex, 0)), far);
    ivec2 at = ivec2(gl_FragCoord.xy) & 3;
    if (u_opacity > 0.998 ? a < under : a * u_opacity < (order[at.y * 4 + at.x] + 0.5) / 16.0) discard;
}
"#;

/// `solid`: for what has no holes, does not fade away and lets nothing be seen through. A program
/// where the word `discard` is written, even if it never gets there, makes the cards that find out
/// first what is in front (the ones of Apple, and of phones) paint also all that is behind.
pub fn mesh_fs(solid: bool) -> String {
    format!("{}{LISTS}{HOLES}{MESH_FS}", if solid { "#define SOLID\n" } else { "" })
}

const MESH_FS: &str = r#"
in vec3 v_world;
in vec3 v_normal;
in vec2 v_uv;
// what changes from one copy to the next: its colour and shininess
flat in vec4 v_look;
// which copy it is, from 1; 0: it takes no decals
flat in int v_which;
out vec4 frag;
// of see-through things, how little of the last pictures is left where they are (see smooth.rs)
out vec4 motion;
uniform vec3 u_color;
uniform vec3 u_cam;
uniform vec3 u_ambient;
uniform float u_fog;
uniform vec3 u_fog_color;
uniform float u_relief;
uniform vec3 u_sky_top;
uniform int u_ndir;
uniform vec3 u_ldir[4];
uniform vec3 u_ldir_color[4];
// the lamps: where they begin among the numbers, and the cells that the view is cut into, each with
// the list of the ones that may reach what is in it (see cells.rs)
uniform int u_lamps;
uniform int u_cells;
// the decals: the same, and their pictures. -1: there are none
uniform int u_marks;
uniform int u_mark_cells;
uniform sampler2DArray u_mark_map;
uniform vec4 u_picture; // its corner and its size, in pixels
uniform vec4 u_ahead;
uniform vec3 u_cuts;
uniform int u_mode; // 0 = lit, 1 = unlit, 2 = flat colour (outline)
uniform sampler2D u_tex;
uniform int u_has_tex;
// shadows of the sun: a few maps, near to far, each of a cube lined up with the light
uniform sampler2DArrayShadow u_sun_map;
uniform int u_sun_maps;
uniform mat3 u_sun_axes;
uniform vec4 u_sun_area[4]; // the middle, and half the side
uniform float u_sun_reach;
// the shadows of the lamps (see lamps.rs)
uniform sampler2DShadow u_lamp_map;
uniform int u_post;
uniform sampler2D u_normal_tex;
uniform int u_has_normal;
// terrains: a second texture mixed in where the ground is steep
uniform int u_blend;
uniform sampler2D u_tex2;
uniform sampler2D u_normal_tex2;
uniform int u_has_normal2;
uniform float u_blend_steep;
uniform float u_blend_scale;
// terrains too: what is painted over that, at most 8 pictures. How much of each there is at each
// place is in the colours of a map, four in each of its layers
uniform int u_layers;
uniform sampler2DArray u_layer_map;
uniform sampler2DArray u_layer_pile;
uniform vec2 u_layer_across; // how much of the map goes by in one of `v_uv`
uniform vec4 u_layer_look[8]; // the colour, and the roughness
uniform vec4 u_layer_spot[8]; // where in the pile are the picture and the relief (-1: there is none), and its scale
// both sides of the faces take the light the same way
uniform int u_thin;
// from how far it is not seen any more; 0: from anywhere
uniform float u_fade;
// how much of the relief of each of the two maps counts, sideways and downwards in the picture
uniform vec2 u_slopes;
uniform vec2 u_slopes2;
uniform float u_rough;
uniform float u_metal;
// red: how much of the light of the surroundings gets there; green and blue: roughness and metal
uniform sampler2D u_finish;
uniform int u_has_finish;
uniform vec3 u_emissive;
uniform sampler2D u_glow;
uniform int u_has_glow;
uniform float u_opacity;
uniform float u_indirect;
// the picture has holes; 2: the last number of the colour says how much of the pixel is not a hole,
// and not how much it reflects
uniform int u_holes;

// a direction with length 1, or `other` when `v` has no length: normalizing zero gives "not a
// number", which spreads through every later step and shows as black specks
vec3 safe_normal(vec3 v, vec3 other) {
    float len2 = dot(v, v);
    return len2 > 1e-20 ? v * inversesqrt(len2) : other;
}

// what may reach a point, of the kind whose cells begin at `cells`: where it is listed, and how much
// there is. `pixel`: where the point is seen
ivec2 reach(int cells, vec3 point, vec2 pixel) {
    float d = dot(u_ahead, vec4(point, 1.0));
    float away = u_cuts.x < 0.5 ? (d - u_cuts.y) * u_cuts.z : (d > u_cuts.y ? log2(d / u_cuts.y) * u_cuts.z + 1.0 : 0.0);
    if (away < 0.0 || away >= 24.0) return ivec2(0);
    ivec2 at = clamp(ivec2((pixel - u_picture.xy) / u_picture.zw * vec2(16.0, 9.0)), ivec2(0), ivec2(15, 8));
    int cell = listed(cells + (int(away) * 9 + at.y) * 16 + at.x);
    return ivec2(cell & 0xFFFFFF, (cell >> 24) & 0xFF);
}

// what the decals of this point do to it (set by `paint_marks`)
vec4 g_paint; // their colour, already multiplied by how much of the surface they cover, and that
float g_paint_rough; // (also multiplied)
vec3 g_paint_glow;
vec3 g_paint_tilt; // where their relief turns the surface to
float g_wet; // how much of the surface has something flat and shiny over it

// each decal is a box: what is inside of it gets the picture (see decals.rs). `face`: where the
// surface looks; `dx` and `dy`: from this pixel to the next ones, in the world
void paint_marks(vec3 face, vec3 dx, vec3 dy) {
    g_paint = vec4(0.0);
    g_paint_rough = g_wet = 0.0;
    g_paint_glow = g_paint_tilt = vec3(0.0);
    if (u_marks < 0 || v_which == 0) return;
    float finer = exp2(u_finer);
    // the four pixels that are drawn together look at the list of the first one of them: some cards
    // choose the size of a picture for all four by that one, which has to be at the same decal
    vec2 odd = mod(floor(gl_FragCoord.xy), 2.0);
    vec2 aside = abs(odd - vec2(dFdx(odd.x) > 0.0 ? 0.0 : 1.0, dFdy(odd.y) > 0.0 ? 0.0 : 1.0));
    ivec2 here = reach(u_mark_cells, v_world - dx * aside.x - dy * aside.y, gl_FragCoord.xy - aside);
    // from the oldest to the newest, which covers the others
    for (int i = here.y - 1; i >= 0; i--) {
        int mark = u_marks + listed(here.x + i) * 6;
        vec4 ball = number(mark);
        vec3 d = v_world - ball.xyz;
        if (dot(d, d) > ball.w * ball.w) continue;
        // from the world to the box: -0.5 to 0.5, with z going out of the surface
        vec4 x = number(mark + 1), y = number(mark + 2), z = number(mark + 3), look = number(mark + 4);
        vec3 p = vec3(dot(x.xyz, d), dot(y.xyz, d), dot(z.xyz, d));
        if (abs(p.z) >= 0.5 || (z.w > 0.5 && int(z.w) != v_which)) continue;
        vec2 px = vec2(dot(x.xyz, dx), dot(y.xyz, dx)), py = vec2(dot(x.xyz, dy), dot(y.xyz, dy));
        // smooth edges, and nothing on what is seen from its side or is about to leave the box
        vec2 inside = clamp((0.5 - abs(p.xy)) / max(abs(px) + abs(py), vec2(1e-6)) + 0.5, 0.0, 1.0);
        float cover = look.a * inside.x * inside.y;
        cover *= smoothstep(0.15, 0.45, dot(face, safe_normal(z.xyz, face)));
        cover *= 1.0 - smoothstep(0.4, 0.5, abs(p.z));
        if (cover < 0.002) continue;
        // (a picture goes from the top to the bottom)
        const vec2 down = vec2(1.0, -1.0);
        vec2 uv = p.xy * down + 0.5, ux = px * down * finer, uy = py * down * finer;
        vec3 color = look.rgb;
        if (x.w >= 0.0) {
            vec4 t = textureGrad(u_mark_map, vec3(uv, x.w), ux, uy);
            color *= t.rgb;
            cover *= t.a;
        }
        vec2 lean = vec2(0.0);
        if (y.w >= 0.0) lean = textureGrad(u_mark_map, vec3(uv, y.w), ux, uy).ag * 2.0 - 1.0;
        vec2 finish = number(mark + 5).xy;
        float rest = 1.0 - cover;
        g_paint = g_paint * rest + vec4(color, 1.0) * cover;
        g_paint_rough = g_paint_rough * rest + finish.x * cover;
        g_paint_glow = g_paint_glow * rest + pow(max(color, vec3(0.0)), vec3(2.2)) * finish.y * cover;
        g_paint_tilt = g_paint_tilt * rest + (normalize(x.xyz) * lean.x + normalize(y.xyz) * lean.y) * cover;
        g_wet = g_wet * rest + (1.0 - smoothstep(0.1, 0.4, finish.x)) * cover;
    }
}

// the mean of 3 x 3 places of a map, one pixel apart, takes from 4 x 4 pixels, of which the first and
// the last ones count only in part. As the card mixes the pixels that are side by side, 2 x 2 places
// say the same: from `a` to `b`, in pixels, and how much each one counts
void four_places(vec2 at, out vec4 places, out vec4 much) {
    vec2 first = floor(at - 0.5) + 0.5, part = at - first;
    much = vec4(2.0 - part, 1.0 + part) / 3.0;
    places = vec4(first - 1.0 + 1.0 / (2.0 - part), first + 1.0 + part / (1.0 + part));
}

// how much of the light of a lamp gets here. `lamp`: where it is among the numbers, `aim`: its
// direction and its first tile, `d`: from it to here, `n`: where the surface looks, without its relief
float lamp_shadow(int lamp, bool point, vec4 aim, vec3 d, vec3 n) {
    int tile = int(aim.w);
    vec3 ahead = aim.xyz, up = abs(aim.y) > 0.95 ? vec3(1.0, 0.0, 0.0) : vec3(0.0, 1.0, 0.0);
    if (point) {
        // the face, of a cube around the lamp, through which it sees this point
        vec3 a = abs(d);
        if (a.x >= a.y && a.x >= a.z) {
            ahead = vec3(sign(d.x), 0.0, 0.0);
            tile += d.x > 0.0 ? 0 : 1;
        } else if (a.y >= a.z) {
            ahead = vec3(0.0, sign(d.y), 0.0);
            up = vec3(0.0, 0.0, 1.0);
            tile += d.y > 0.0 ? 2 : 3;
        } else {
            ahead = vec3(0.0, 0.0, sign(d.z));
            tile += d.z > 0.0 ? 4 : 5;
        }
    }
    vec3 right = normalize(cross(ahead, up));
    up = cross(right, ahead);
    vec4 place = number(tile), sight = number(lamp + 3);
    // the pixels of the map are flat squares, larger the farther they fall: like for the sun, the
    // more slanted the surface is, the farther from it the map is read
    float pixel = 2.0 * dot(d, ahead) * sight.x / place.w;
    float slant = length(cross(n, d)) / max(length(d), 1e-4);
    d += n * pixel * (1.0 + 2.6 * slant);
    float away = dot(d, ahead);
    if (away <= sight.y) return 1.0;
    vec2 p = vec2(dot(d, right), dot(d, up)) / (away * sight.x);
    if (!point && max(abs(p.x), abs(p.y)) >= 1.0) return 1.0;
    // (never past the edges of the tile: another lamp is there)
    p = place.xy + clamp(p * 0.5 + 0.5, vec2(2.0 / place.w), vec2(1.0 - 2.0 / place.w)) * place.z;
    float near = sight.y, far = sight.z;
    float depth = far / (far - near) * (1.0 - near / max(away - pixel, near));
    vec4 at, much;
    float texel = place.z / place.w;
    four_places(p / texel, at, much);
    at *= texel;
    return (texture(u_lamp_map, vec3(at.xy, depth)) * much.x + texture(u_lamp_map, vec3(at.zy, depth)) * much.z) * much.y
         + (texture(u_lamp_map, vec3(at.xw, depth)) * much.x + texture(u_lamp_map, vec3(at.zw, depth)) * much.z) * much.w;
}

// surface finish of the pixel being shaded (set in main)
float g_rough;
float g_metal;
vec3 g_f0;

// physically based light: GGX microfacets, Smith shadowing, Schlick Fresnel
vec3 shade(vec3 n, vec3 v, vec3 l, vec3 lc, vec3 base) {
    float ndl = max(dot(n, l), 0.0);
    if (ndl <= 0.0) return vec3(0.0);
    // rounding takes these products a hair over 1, and `pow` of a negative number is undefined
    vec3 h = safe_normal(l + v, n);
    float ndh = clamp(dot(n, h), 0.0, 1.0);
    float ndv = clamp(dot(n, v), 0.001, 1.0);
    float vdh = clamp(dot(v, h), 0.0, 1.0);
    float a = g_rough * g_rough;
    float a2 = a * a;
    float d = ndh * ndh * (a2 - 1.0) + 1.0;
    float D = a2 / (3.14159 * d * d);
    float k = (g_rough + 1.0) * (g_rough + 1.0) / 8.0;
    float G = ndl / (ndl * (1.0 - k) + k) * ndv / (ndv * (1.0 - k) + k);
    vec3 F = g_f0 + (1.0 - g_f0) * pow(1.0 - vdh, 5.0);
    vec3 spec = D * G * F / (4.0 * ndl * ndv);
    vec3 kd = (1.0 - F) * (1.0 - g_metal);
    return lc * (kd * base + spec * 3.14159) * ndl;
}

// a direction in the space of a picture on a surface, without stored tangents: the frame comes from
// screen-space derivatives
vec3 leaned(vec3 m, vec3 N, vec3 p, vec2 uv) {
    vec3 dp1 = dFdx(p);
    vec3 dp2 = dFdy(p);
    vec2 duv1 = dFdx(uv);
    vec2 duv2 = dFdy(uv);
    vec3 dp2perp = cross(dp2, N);
    vec3 dp1perp = cross(N, dp1);
    vec3 T = dp2perp * duv1.x + dp1perp * duv2.x;
    vec3 B = dp2perp * duv1.y + dp1perp * duv2.y;
    float invmax = inversesqrt(max(max(dot(T, T), dot(B, B)), 1e-20));
    return safe_normal(mat3(T * invmax, B * invmax, N) * m, N);
}

// normal mapping
vec3 perturb(sampler2D map, vec2 slopes, vec3 N, vec3 p, vec2 uv) {
    // only red and green are read (blue is rebuilt), so two-channel BC5 normal maps work too
    vec2 xy = texture(map, uv, u_finer).xy * 2.0 - 1.0;
    return leaned(vec3(xy * slopes, sqrt(max(0.0, 1.0 - dot(xy, xy)))), N, p, uv);
}

// how much of the light of the sun gets here; `n`: where the surface looks, without its relief
float sun_shadow(vec3 n) {
    if (u_sun_maps == 0) return 1.0;
    float side = float(textureSize(u_sun_map, 0).x);
    // the place and the normal as the sun sees them (z away from it)
    vec3 at = u_sun_axes * v_world;
    vec3 out_ = u_sun_axes * n;
    // the pixels of a map are flat: they stick out of a surface that is at a slant to the light, so
    // the more slanted it is, the farther from it the map is read
    float slant = 1.0 + 2.6 * length(out_.xy);
    float lit = 0.0, left = 1.0;
    for (int i = 0; i < 4; i++) {
        if (i >= u_sun_maps) break;
        vec4 area = u_sun_area[i];
        vec3 p = (at - area.xyz) / area.w + out_ * slant * 2.0 / side;
        // near the edge of a map, the next one takes over
        float share = 1.0 - smoothstep(0.88, 0.98, max(max(abs(p.x), abs(p.y)), abs(p.z)));
        if (share <= 0.0) continue;
        p = p * 0.5 + 0.5;
        vec4 places, much;
        four_places(p.xy * side, places, much);
        places /= side;
        vec2 which = vec2(float(i), p.z - 1.0 / side);
        float seen = (texture(u_sun_map, vec4(places.xy, which)) * much.x + texture(u_sun_map, vec4(places.zy, which)) * much.z) * much.y
                   + (texture(u_sun_map, vec4(places.xw, which)) * much.x + texture(u_sun_map, vec4(places.zw, which)) * much.z) * much.w;
        lit += left * share * seen;
        left *= 1.0 - share;
        if (left < 0.01) break;
    }
    // the shadows fade away where they end
    return mix(lit + left, 1.0, smoothstep(u_sun_reach * 0.9, u_sun_reach, length(u_cam - v_world)));
}

float light_of(vec3 c) { return dot(c, vec3(0.333)); }

// where two grounds meet, the light spots of each stick out of the other: the edge follows them
float sticks_out(float light, float usual) {
    float k = light / max(usual, 0.02);
    return clamp(k * k * k, 0.1, 8.0);
}

void paint_layers(inout vec3 albedo, out float ground, out float rough, out vec2 tilt) {
    vec2 places = vec2(textureSize(u_layer_map, 0).xy);
    vec2 at = ((v_uv * u_layer_across + 0.5) * (places - 1.0) + 0.5) / places;
    vec4 some = texture(u_layer_map, vec3(at, 0.0));
    vec4 more = u_layers > 4 ? texture(u_layer_map, vec3(at, 1.0)) : vec4(0.0);
    vec2 dx = dFdx(v_uv) * exp2(u_finer), dy = dFdy(v_uv) * exp2(u_finer);
    float usual = u_has_tex == 1 ? light_of(textureLod(u_tex, v_uv, 20.0).rgb) : 0.0;
    float here = u_has_tex == 1 ? light_of(textureGrad(u_tex, v_uv, dx, dy).rgb) : 0.0;
    ground = clamp(1.0 - dot(some, vec4(1.0)) - dot(more, vec4(1.0)), 0.0, 1.0);
    rough = 0.0;
    tilt = vec2(0.0);
    if (ground > 0.998) { ground = 1.0; return; }
    ground *= u_has_tex == 1 ? sticks_out(here, usual) : 1.0;
    float sum = ground;
    vec3 all = albedo * ground;
    for (int i = 0; i < 8; i++) {
        if (i >= u_layers) break;
        float k = i < 4 ? some[i] : more[i - 4];
        if (k < 0.003) continue;
        vec4 look = u_layer_look[i], spot = u_layer_spot[i];
        vec2 uv = v_uv * spot.z;
        vec3 color = look.rgb * v_look.rgb;
        if (spot.x >= 0.0) {
            vec3 t = textureGrad(u_layer_pile, vec3(uv, spot.x), dx * spot.z, dy * spot.z).rgb;
            k *= sticks_out(light_of(t), light_of(textureLod(u_layer_pile, vec3(uv, spot.x), 20.0).rgb));
            color *= t;
        }
        if (spot.y >= 0.0) {
            // (how much it leans to the right is where the transparency would be: see decals.rs)
            vec4 r = textureGrad(u_layer_pile, vec3(uv, spot.y), dx * spot.z, dy * spot.z);
            tilt += (vec2(r.a, -r.g) * 2.0 + vec2(-1.0, 1.0)) * k;
        }
        sum += k;
        all += color * k;
        rough += look.a * k;
    }
    sum = max(sum, 1e-4);
    albedo = all / sum;
    ground /= sum;
    rough /= sum;
    tilt /= sum;
}

void main() {
    motion = vec4(0.0);
    if (u_mode == 2) { frag = vec4(u_post == 1 ? pow(u_color, vec3(2.2)) : u_color, 0.0); return; }
#ifdef SOLID
    const bool see_through = false;
    const int holes = 0;
#else
    bool see_through = u_opacity < 0.999;
    int holes = u_holes;
    if (u_fade > 0.0) {
        float gone = smoothstep(u_fade * 0.75, u_fade, length(u_cam - v_world));
        if (fract(in_order(floor(gl_FragCoord.xy)) + 5.588238 * max(u_turn, 0.0)) < gone) discard;
    }
#endif
    vec3 tint = u_color * v_look.rgb;
    vec3 albedo = tint;
    float tex_alpha = 1.0, covered = 1.0;
    if (u_has_tex == 1) {
        vec4 t = texture(u_tex, v_uv, u_finer);
#ifndef SOLID
        if (holes > 0) {
            float far, under = hole_under(v_uv * vec2(textureSize(u_tex, 0)), far);
            float edge = max(max(fwidth(t.a), far * 2.0 * min(t.a, 1.0 - t.a)), 0.001);
            covered = holes == 2 ? clamp((t.a - under) / edge + 0.5, 0.0, 1.0) : step(under, t.a);
            if (covered < 0.03) discard;
        }
        if (see_through) {
            tex_alpha = t.a;
            if (t.a < 0.004) discard;
        }
#endif
        albedo *= t.rgb;
    }
    float steepness = 0.0;
    if (u_blend == 1) {
        // the mix follows the slope, with the textures' own detail breaking up the edge
        float flat_y = safe_normal(v_normal, vec3(0.0, 1.0, 0.0)).y;
        vec3 rock = texture(u_tex2, v_uv * u_blend_scale, u_finer).rgb;
        float detail = (dot(rock, vec3(0.333)) - 0.35) * 0.12;
        steepness = 1.0 - smoothstep(u_blend_steep - 0.07, u_blend_steep + 0.07, flat_y + detail);
        albedo = mix(albedo, tint * rock, steepness);
    }
    // what is painted over it: how much of the ground is still seen, and how the rest is
    float ground = 1.0, over_rough = 0.0;
    vec2 over_tilt = vec2(0.0);
    if (u_layers > 0) paint_layers(albedo, ground, over_rough, over_tilt);
    // models can carry vertices without a normal: the face itself tells where it looks
    vec3 dx = dFdx(v_world), dy = dFdy(v_world);
    vec3 n = dot(v_normal, v_normal) > 1e-12 ? normalize(v_normal) : safe_normal(cross(dx, dy), vec3(0.0, 1.0, 0.0));
    if (!gl_FrontFacing && u_thin == 0) n = -n;
    vec3 face = n;
    paint_marks(face, dx, dy);
    vec3 bare = albedo;
    albedo = albedo * (1.0 - g_paint.a) + g_paint.rgb;
    // unlit things (flames, lamps, screens) glow when there is bloom
    if (u_mode == 1) {
        vec3 c = u_post == 1 ? pow(albedo, vec3(2.2)) * 3.0 : albedo;
        float a = mix(u_opacity * tex_alpha, 1.0, g_paint.a);
        motion.z = a * 0.5;
        frag = see_through ? vec4(c * a, a) : vec4(c, holes == 2 ? covered : 1.0 - float(u_post));
        return;
    }
    vec3 base = pow(max(albedo, vec3(0.0)), vec3(2.2));
    if (u_blend == 1 && (u_has_normal == 1 || u_has_normal2 == 1)) {
        vec3 n_flat = u_has_normal == 1 ? perturb(u_normal_tex, u_slopes, n, v_world, v_uv) : n;
        vec3 n_steep = u_has_normal2 == 1 ? perturb(u_normal_tex2, u_slopes2, n, v_world, v_uv * u_blend_scale) : n_flat;
        n = safe_normal(mix(n_flat, n_steep, steepness), n);
    } else if (u_has_normal == 1) {
        n = perturb(u_normal_tex, u_slopes, n, v_world, v_uv);
    } else if (u_relief > 0.0 && u_has_tex == 1 && u_thin == 0) {
        // bump mapping without a normal map: the brightness of the texture is the height,
        // and screen-space derivatives give the slope (Mikkelsen's method)
        float h = dot(texture(u_tex, v_uv, u_finer).rgb, vec3(0.333));
        float dhx = dFdx(h);
        float dhy = dFdy(h);
        vec3 r1 = cross(dy, n);
        vec3 r2 = cross(n, dx);
        float det = dot(dx, r1);
        vec3 grad = sign(det) * (dhx * r1 + dhy * r2);
        n = safe_normal(abs(det) * n - u_relief * 0.06 * grad, n);
    }
    if (ground < 1.0) {
        // (the tilt counts as much as there is of what is painted: it is flat for the rest)
        vec3 over = leaned(vec3(over_tilt, sqrt(max(0.0, 1.0 - dot(over_tilt, over_tilt)))), face, v_world, v_uv);
        n = safe_normal(n * ground + over * (1.0 - ground), n);
    }
    // water fills the relief that is under it
    n = safe_normal(mix(n, face, g_wet), face);
    n = safe_normal(n * sqrt(max(1.0 - dot(g_paint_tilt, g_paint_tilt), 0.05)) + g_paint_tilt, n);
    vec3 v = safe_normal(u_cam - v_world, n);
    // surface finish: from the material, or from the entity's Shininess for older content
    g_rough = u_rough >= 0.0 ? u_rough : clamp(1.0 - v_look.a * 0.9, 0.08, 1.0);
    if (u_relief > 0.0 && u_has_tex == 1 && u_has_normal == 0) {
        // darker spots of a texture (grime, joints) are rougher than the polished ones
        float bright = dot(bare, vec3(0.333)) / max(dot(tint, vec3(0.333)), 0.05);
        g_rough = clamp(g_rough + (0.6 - bright) * 0.35, 0.05, 1.0);
    }
    g_rough = g_rough * ground + over_rough;
    g_metal = clamp(u_metal, 0.0, 1.0);
    float open = 1.0;
    if (u_has_finish == 1) {
        vec3 finish = texture(u_finish, v_uv, u_finer).rgb;
        open = finish.r;
        g_rough *= finish.g;
        g_metal *= finish.b;
    }
    g_metal *= 1.0 - g_paint.a;
    // a perfect mirror would divide zero by zero in the highlight
    g_rough = max(g_rough * (1.0 - g_paint.a) + g_paint_rough, 0.03);
    g_f0 = mix(vec3(0.04), base, g_metal);
    vec3 amb = mix(u_ambient * 0.45, u_ambient, n.y * 0.5 + 0.5) * open;
    vec3 col = base * (1.0 - g_metal) * amb;
    for (int i = 0; i < 4; i++) {
        if (i >= u_ndir) break;
        vec3 l = normalize(-u_ldir[i]);
        // (what looks away from the light needs no shadow to be dark)
        float s = i == 0 && dot(n, l) > 0.0 ? sun_shadow(face) : 1.0;
        col += shade(n, v, l, u_ldir_color[i], base) * s;
    }
    ivec2 here = reach(u_cells, v_world, gl_FragCoord.xy);
    for (int i = 0; i < here.y; i++) {
        int lamp = u_lamps + listed(here.x + i) * 4;
        vec4 place = number(lamp), look = number(lamp + 1);
        float range = place.w;
        vec3 d = place.xyz - v_world;
        float dist = length(d);
        if (dist >= range * 1.4) continue;
        vec3 l = d / max(dist, 0.0001);
        float att = clamp(1.0 - dist / range, 0.0, 1.0);
        att *= att;
        vec4 aim = number(lamp + 2);
        bool point = look.w < -1.5;
        // the cone of a spotlight, softer towards its edge
        if (!point) att *= smoothstep(look.w, mix(look.w, 1.0, 0.25), dot(-l, aim.xyz));
        if (att > 0.0 && dot(n, l) > 0.0) {
            if (aim.w >= 0.0) att *= lamp_shadow(lamp, point, aim, -d, face);
            col += shade(n, v, l, look.rgb * att, base);
        }
        if (u_indirect > 0.0) {
            // light bounced off the surroundings: a soft fill around each lamp, from all sides
            float soft = clamp(1.0 - dist / (range * 1.4), 0.0, 1.0);
            col += base * (1.0 - g_metal) * look.rgb * soft * soft * u_indirect * 0.18 * open;
        }
    }
    // the surroundings mirrored in the surface: sharp on smooth materials, a soft
    // average of the sky on rough ones, strongest at grazing angles (Fresnel)
    vec3 r = reflect(-v, n);
    vec3 env = r.y >= 0.0 ? mix(u_fog_color, u_sky_top, clamp(r.y * 1.5, 0.0, 1.0))
                          : u_fog_color * mix(1.0, 0.2, clamp(-r.y * 3.0, 0.0, 1.0));
    vec3 env_lin = mix(pow(env, vec3(2.2)), pow(mix(u_fog_color, u_sky_top, 0.5), vec3(2.2)) * 0.6, g_rough);
    float ndv = clamp(dot(n, v), 0.0, 1.0);
    vec3 fr = g_f0 + (max(vec3(1.0 - g_rough), g_f0) - g_f0) * pow(1.0 - ndv, 5.0);
    col += env_lin * fr * mix(1.6, 0.5, g_rough) * open;
    float reflectivity = max(fr.r, max(fr.g, fr.b)) * (1.0 - g_rough) * (1.0 - g_rough) * open;
    vec3 own = u_emissive;
    if (u_has_glow == 1) own *= pow(texture(u_glow, v_uv, u_finer).rgb, vec3(2.2));
    col += own * (1.0 - g_paint.a) + g_paint_glow;
    // see-through materials turn more opaque at grazing angles, like real glass; their colour is
    // sent already multiplied by how much of it is seen
    float alpha = see_through ? mix(mix(u_opacity, 1.0, pow(1.0 - ndv, 4.0)) * tex_alpha, 1.0, g_paint.a) : 1.0;
    motion.z = alpha * 0.15;
    if (u_post == 1) {
        // post-processing does the tone curve; this pass stays in linear light
        float fd = length(u_cam - v_world) * u_fog;
        col = mix(col, pow(u_fog_color, vec3(2.2)), 1.0 - exp(-fd * fd));
        frag = vec4(col * alpha, see_through ? alpha : holes == 2 ? covered : reflectivity);
        return;
    }
    if (u_relief > 0.0) {
        // filmic tone curve: deep shadows, highlights that roll off instead of clipping
        col *= 1.5;
        col = clamp((col * (2.51 * col + 0.03)) / (col * (2.43 * col + 0.59) + 0.14), 0.0, 1.0);
    } else {
        col = col / (col + vec3(0.6)) * 1.6; // soft tone mapping
    }
    col = pow(clamp(col, 0.0, 1.0), vec3(1.0 / 2.2));
    float fog_d = length(u_cam - v_world) * u_fog;
    col = mix(col, u_fog_color, 1.0 - exp(-fog_d * fog_d));
    frag = vec4(col * alpha, holes == 2 ? covered : alpha);
}
"#;

pub const FX_VS: &str = r#"
in vec3 a_pos;
in vec4 a_color;
in vec2 a_uv;
in vec2 a_kind;
uniform mat4 u_view_proj;
out vec4 v_color;
out vec2 v_uv;
flat out int v_shape;
flat out int v_glow;
flat out float v_seed;
flat out float v_soft;
void main() {
    v_color = a_color;
    v_uv = a_uv;
    int kind = int(a_kind.x + 0.5);
    v_shape = kind & 7;
    v_glow = (kind >> 3) & 1;
    v_seed = float(kind >> 4);
    v_soft = a_kind.y;
    gl_Position = u_view_proj * vec4(a_pos, 1.0);
}
"#;

pub const FX_FS: &str = r#"
in vec4 v_color;
in vec2 v_uv;
flat in int v_shape;
flat in int v_glow;
flat in float v_seed;
flat in float v_soft; // how far it is from something solid when that starts to hide it
out vec4 frag;
out vec4 motion; // how little of the last pictures is left where they are (see smooth.rs)
uniform int u_post;
uniform vec3 u_light;
// how deep in the picture what is solid is, and the numbers that turn that into metres
uniform int u_soft;
uniform sampler2D u_depth;
uniform vec4 u_metres;
uniform float u_near;
float hash(vec2 p) { return fract(sin(dot(p, vec2(127.1, 311.7))) * 43758.5453); }
// 1 up to `near`, falling smoothly to 0 at `far` (smoothstep with its limits swapped is undefined)
float fall(float far, float near, float x) { return 1.0 - smoothstep(near, far, x); }
float noise(vec2 p) {
    vec2 i = floor(p), f = fract(p);
    vec2 u = f * f * (3.0 - 2.0 * f);
    return mix(mix(hash(i), hash(i + vec2(1, 0)), u.x), mix(hash(i + vec2(0, 1)), hash(i + vec2(1, 1)), u.x), u.y);
}
// how far ahead of the camera something is
float ahead(float depth) {
    vec2 p = (depth * 2.0 - 1.0) * u_metres.xz + u_metres.yw;
    return -p.x / p.y;
}
void main() {
    vec2 q = v_uv * 2.0 - 1.0;
    float d = length(q);
    float a;
    if (v_shape == 1) {
        // spark: a thin bright streak with a hot core (the quad is stretched along the motion)
        a = fall(1.0, 0.0, abs(q.y)) * fall(1.0, 0.6, abs(q.x));
        a = a * a;
    } else if (v_shape == 2) {
        // smoke: a billowing puff, different for each particle
        float n = noise(q * 2.2 + v_seed * 13.7) * 0.6 + noise(q * 4.7 - v_seed * 7.1) * 0.4;
        a = fall(1.0, 0.2, d + (0.5 - n) * 0.7);
    } else if (v_shape == 3) {
        // star: a glowing point with four rays
        float rays = max(fall(0.16, 0.0, abs(q.x)) * (1.0 - abs(q.y)), fall(0.16, 0.0, abs(q.y)) * (1.0 - abs(q.x)));
        a = max(exp(-d * d * 9.0), rays * 0.85);
    } else if (v_shape == 4) {
        // ring
        a = fall(0.2, 0.0, abs(d - 0.7));
    } else if (v_shape == 5) {
        // flame: a tongue, narrow at the top, licking with noise
        vec2 p = vec2(q.x * (1.3 + q.y * 0.5), q.y);
        float n = noise(vec2(q.x * 3.0, q.y * 2.0 - v_seed * 3.1) + v_seed);
        a = fall(1.0, 0.3, length(p * vec2(1.0, 0.85)) + (n - 0.5) * 0.55);
    } else {
        a = fall(1.0, 0.25, d);
    }
    // the noise of smoke and flames must not reach the edges of the square that they are drawn in
    if (v_shape == 2 || v_shape == 5) a *= fall(1.0, 0.7, max(abs(q.x), abs(q.y)));
    a *= v_color.a;
    if (u_soft == 1) {
        // it goes away little by little into what is solid, and before it touches the camera
        float own = ahead(gl_FragCoord.z), solid = ahead(texelFetch(u_depth, ivec2(gl_FragCoord.xy), 0).r);
        a *= clamp(min(solid - own, own - u_near) / v_soft, 0.0, 1.0);
    }
    if (a < 0.003) discard;
    vec3 c = v_color.rgb;
    // smoke and dust take the light of the scene; glowing particles make their own
    if (v_glow == 0) c *= u_light;
    if (u_post == 1) c = pow(max(c, vec3(0.0)), vec3(2.2)) * (v_glow == 1 ? 4.0 : 1.0);
    // what glows is added to what is behind it; the rest covers it
    frag = vec4(c * a, v_glow == 1 ? 0.0 : a);
    // (sparks are small and fast: half of the last picture would be half of their light)
    motion = vec4(0.0, 0.0, a * (v_glow == 1 ? 6.0 : 0.5), 0.0);
}
"#;

pub const LINE_VS: &str = r#"
in vec3 a_pos;
in vec4 a_color;
uniform mat4 u_view_proj;
uniform vec4 u_eye; // where it is, or (without perspective) the way there
uniform float u_pull;
out vec4 v_color;
void main() {
    v_color = a_color;
    // a little nearer: a line along a surface or an edge is seen whole
    gl_Position = u_view_proj * vec4(a_pos + (u_eye.xyz - a_pos * u_eye.w) * u_pull, 1.0);
}
"#;

pub const LINE_FS: &str = r#"
in vec4 v_color;
out vec4 frag;
void main() { frag = v_color; }
"#;

pub const SKY_VS: &str = r#"
uniform mat4 u_inv_view_proj;
out vec3 v_dir;
void main() {
    vec2 p = vec2(float((gl_VertexID << 1) & 2), float(gl_VertexID & 2)) * 2.0 - 1.0;
    vec4 near = u_inv_view_proj * vec4(p, -1.0, 1.0);
    vec4 far = u_inv_view_proj * vec4(p, 1.0, 1.0);
    v_dir = far.xyz / far.w - near.xyz / near.w;
    gl_Position = vec4(p, 0.9999, 1.0);
}
"#;

pub const SKY_FS: &str = r#"
in vec3 v_dir;
out vec4 frag;
uniform vec3 u_top;
uniform vec3 u_horizon;
uniform int u_post;
void main() {
    float y = normalize(v_dir).y;
    vec3 ground = u_horizon * 0.35;
    vec3 c = y >= 0.0 ? mix(u_horizon, u_top, pow(y, 0.55))
                      : mix(u_horizon, ground, pow(min(-y * 4.0, 1.0), 0.6));
    frag = u_post == 1 ? vec4(pow(c, vec3(2.2)), 0.0) : vec4(c, 1.0);
}
"#;

#[cfg(test)]
mod tests {
    use super::*;

    /// What is left of a program, line by line, after the parts of it that are left out.
    fn compiled(source: &str) -> String {
        let (mut defined, mut open, mut out) = (vec![], vec![true], String::new());
        for line in source.lines() {
            let words: Vec<&str> = line.split_whitespace().collect();
            match words[..] {
                ["#define", name, ..] => defined.push(name),
                ["#ifdef", name] => open.push(defined.contains(&name)),
                ["#ifndef", name] => open.push(!defined.contains(&name)),
                ["#else"] => *open.last_mut().unwrap() ^= true,
                ["#endif"] => drop(open.pop()),
                _ if open.iter().all(|o| *o) => out += &format!("{}\n", line.split("//").next().unwrap()),
                _ => {}
            }
        }
        assert_eq!(open.len(), 1);
        out
    }

    #[test]
    fn solid_things_are_drawn_without_leaving_pixels_out() {
        assert!(compiled(&mesh_fs(false)).contains("discard"));
        let solid = compiled(&mesh_fs(true));
        assert!(!solid.contains("discard") && !solid.contains("gl_FragDepth") && solid.contains("sun_shadow"));
    }
}
