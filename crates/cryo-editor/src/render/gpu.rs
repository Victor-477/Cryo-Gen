//! What is kept on the graphics card: programs, meshes, pictures, and the numbers of each frame.

use super::decals::Pile;
use super::{MeshRef, RenderFrame, MAX_JOINTS};
use crate::assets::{Layers, Material, ModelData, PastEdge, SubMesh, TextureData};
use crate::morph::Bend;
use crate::scene::Shape;
use crate::texcomp::{GpuTexture, Kind};
use eframe::glow::{self, HasContext};
use glam::{Mat3, Mat4, Vec3};
use std::cell::{Cell, RefCell};
use std::collections::HashMap;
use std::sync::Arc;

/// How many numbers fit in a row of the pictures that hold lists (see `Numbers`); the shaders
/// know it too.
const ROW: usize = 1024;

pub fn bytes<T>(v: &[T]) -> &[u8] {
    // Safe for f32/u32: plain types, no padding.
    unsafe { std::slice::from_raw_parts(v.as_ptr() as *const u8, std::mem::size_of_val(v)) }
}

/// A program of the graphics card, and where its variables are: they never move, so the driver is
/// asked only once.
pub struct Program {
    pub id: glow::Program,
    places: RefCell<HashMap<&'static str, Place>>,
}

/// A variable of a program: where it is, if the program has it, and what it holds, if that is known.
#[derive(Clone, Copy)]
struct Place {
    at: Option<glow::UniformLocation>,
    holds: Option<[u32; 4]>,
}

impl Program {
    /// `attribs`: names of what each corner of a mesh carries, in the order of the buffers.
    pub unsafe fn new(gl: &glow::Context, vs: &str, fs: &str, attribs: &[&str]) -> Result<Program, String> {
        let program = gl.create_program()?;
        let mut shaders = vec![];
        for (kind, src) in [(glow::VERTEX_SHADER, vs), (glow::FRAGMENT_SHADER, fs)] {
            let sh = gl.create_shader(kind)?;
            gl.shader_source(sh, &format!("#version 150\n{src}"));
            gl.compile_shader(sh);
            if !gl.get_shader_compile_status(sh) {
                return Err(tr!("shader error: {}", "erro de shader: {}", gl.get_shader_info_log(sh)));
            }
            gl.attach_shader(program, sh);
            shaders.push(sh);
        }
        for (i, name) in attribs.iter().enumerate() {
            gl.bind_attrib_location(program, i as u32, name);
        }
        // the colour of the pixel, and for some what goes to a second image
        for (i, name) in ["frag", "motion"].iter().enumerate() {
            gl.bind_frag_data_location(program, i as u32, name);
        }
        gl.link_program(program);
        if !gl.get_program_link_status(program) {
            return Err(tr!("shader link error: {}", "erro ao ligar os shaders: {}", gl.get_program_info_log(program)));
        }
        for sh in shaders {
            gl.detach_shader(program, sh);
            gl.delete_shader(sh);
        }
        Ok(Program { id: program, places: RefCell::default() })
    }

    pub unsafe fn choose(&self, gl: &glow::Context) {
        gl.use_program(Some(self.id));
    }

    unsafe fn place(&self, gl: &glow::Context, name: &'static str) -> Option<glow::UniformLocation> {
        self.places.borrow_mut().entry(name).or_insert_with(|| Place { at: gl.get_uniform_location(self.id, name), holds: None }).at
    }

    /// Where to write a small variable. `None`: nowhere, or it holds that already (from one thing to
    /// the next most of them stay the same, and each time the driver is told takes time).
    unsafe fn news<const N: usize>(&self, gl: &glow::Context, name: &'static str, v: [u32; N]) -> Option<glow::UniformLocation> {
        let at = self.place(gl, name)?;
        let mut now = [0; 4];
        now[..N].copy_from_slice(&v);
        let had = self.places.borrow_mut().get_mut(name)?.holds.replace(now);
        (had != Some(now)).then_some(at)
    }

    pub unsafe fn int(&self, gl: &glow::Context, name: &'static str, v: i32) {
        if let Some(at) = self.news(gl, name, [v as u32]) {
            gl.uniform_1_i32(Some(&at), v);
        }
    }
    pub unsafe fn float(&self, gl: &glow::Context, name: &'static str, v: f32) {
        if let Some(at) = self.news(gl, name, [v.to_bits()]) {
            gl.uniform_1_f32(Some(&at), v);
        }
    }
    pub unsafe fn vec2(&self, gl: &glow::Context, name: &'static str, v: [f32; 2]) {
        if let Some(at) = self.news(gl, name, v.map(f32::to_bits)) {
            gl.uniform_2_f32_slice(Some(&at), &v);
        }
    }
    pub unsafe fn vec3(&self, gl: &glow::Context, name: &'static str, v: [f32; 3]) {
        if let Some(at) = self.news(gl, name, v.map(f32::to_bits)) {
            gl.uniform_3_f32_slice(Some(&at), &v);
        }
    }
    pub unsafe fn vec4(&self, gl: &glow::Context, name: &'static str, v: [f32; 4]) {
        if let Some(at) = self.news(gl, name, v.map(f32::to_bits)) {
            gl.uniform_4_f32_slice(Some(&at), &v);
        }
    }
    /// Several in a row, for an array of the shader (`name` ends in `[0]`).
    pub unsafe fn vec3s(&self, gl: &glow::Context, name: &'static str, v: &[[f32; 3]]) {
        gl.uniform_3_f32_slice(self.place(gl, name).as_ref(), v.as_flattened());
    }
    pub unsafe fn vec4s(&self, gl: &glow::Context, name: &'static str, v: &[[f32; 4]]) {
        gl.uniform_4_f32_slice(self.place(gl, name).as_ref(), v.as_flattened());
    }
    pub unsafe fn mat3(&self, gl: &glow::Context, name: &'static str, m: &Mat3) {
        gl.uniform_matrix_3_f32_slice(self.place(gl, name).as_ref(), false, &m.to_cols_array());
    }
    pub unsafe fn mat4(&self, gl: &glow::Context, name: &'static str, m: &Mat4) {
        gl.uniform_matrix_4_f32_slice(self.place(gl, name).as_ref(), false, &m.to_cols_array());
    }

    /// Puts a picture in a place where the program looks for it.
    pub unsafe fn picture(&self, gl: &glow::Context, name: &'static str, unit: u32, picture: Option<glow::Texture>) {
        self.int(gl, name, unit as i32);
        put(gl, unit, glow::TEXTURE_2D, picture);
    }

    /// The same, for a pile of pictures of one size.
    pub unsafe fn pile(&self, gl: &glow::Context, name: &'static str, unit: u32, pile: Option<glow::Texture>) {
        self.int(gl, name, unit as i32);
        put(gl, unit, glow::TEXTURE_2D_ARRAY, pile);
    }
}

thread_local! {
    /// While many things are drawn one after the other: the kind and the picture that each place has,
    /// if that is known.
    static PUT: Cell<Option<[Option<(u32, Option<glow::Texture>)>; 16]>> = const { Cell::new(None) };
}

unsafe fn put(gl: &glow::Context, unit: u32, kind: u32, picture: Option<glow::Texture>) {
    if let Some(mut all) = PUT.get() {
        if all[unit as usize].replace((kind, picture)) == Some((kind, picture)) {
            return;
        }
        PUT.set(Some(all));
    }
    gl.active_texture(glow::TEXTURE0 + unit);
    gl.bind_texture(kind, picture);
}

/// From now on pictures that are in their places already are not put there again (most things share
/// most of theirs), until it is told otherwise: nothing else may put pictures anywhere meanwhile.
pub fn remember_pictures(yes: bool) {
    PUT.set(yes.then_some([None; 16]));
}

/// Makes the picture in use (of this kind) answer whether something is nearer than what it holds,
/// instead of how near that is: what shadows are read with.
pub unsafe fn compares(gl: &glow::Context, kind: u32) {
    for (what, how) in [
        (glow::TEXTURE_MIN_FILTER, glow::LINEAR),
        (glow::TEXTURE_MAG_FILTER, glow::LINEAR),
        (glow::TEXTURE_WRAP_S, glow::CLAMP_TO_EDGE),
        (glow::TEXTURE_WRAP_T, glow::CLAMP_TO_EDGE),
        (glow::TEXTURE_COMPARE_MODE, glow::COMPARE_REF_TO_TEXTURE),
        (glow::TEXTURE_COMPARE_FUNC, glow::LEQUAL),
    ] {
        gl.tex_parameter_i32(kind, what, how as i32);
    }
}

/// How long the graphics card takes: the answer arrives a frame or more later.
#[derive(Default)]
pub struct Timer {
    query: Option<glow::Query>,
    waiting: bool,
    failed: bool,
    pub ms: f32,
}

/// What the card answers about a query. The plainer functions of glow for it (0.17) choose what to
/// call by looking for a function of OpenGL 4.5, and end the program where there is none, as on
/// every Mac; this one looks for the one that it calls. As no buffer is there for the answers, the
/// "offset" is the place in memory where the answer goes.
unsafe fn answer(gl: &glow::Context, query: glow::Query, what: u32) -> u64 {
    let mut out = 0u64;
    gl.get_query_parameter_u64_with_offset(query, what, &mut out as *mut u64 as usize);
    out
}

impl Timer {
    /// Times what `draw` asks of the card, unless the last answer is still on its way.
    pub unsafe fn time(&mut self, gl: &glow::Context, draw: impl FnOnce()) {
        if let (Some(q), true) = (self.query, self.waiting) {
            if answer(gl, q, glow::QUERY_RESULT_AVAILABLE) != 0 {
                self.ms = answer(gl, q, glow::QUERY_RESULT) as f32 / 1.0e6;
                self.waiting = false;
            }
        }
        if self.query.is_none() && !self.failed {
            // (they came with OpenGL 3.3)
            let version = gl.version();
            let able = (version.major, version.minor) >= (3, 3) || gl.supported_extensions().contains("GL_ARB_timer_query");
            self.query = gl.create_query().ok().filter(|_| able);
            self.failed = self.query.is_none();
        }
        let query = self.query.filter(|_| !self.waiting);
        if let Some(q) = query {
            gl.begin_query(glow::TIME_ELAPSED, q);
        }
        draw();
        if query.is_some() {
            gl.end_query(glow::TIME_ELAPSED);
            self.waiting = true;
        }
    }
}

/// A list of numbers that the shaders read by position, kept in a picture because old versions of
/// OpenGL have nothing better that is large enough. It is sent again every frame; a few pictures
/// take turns, so that nothing waits for one that the card is still reading.
pub struct Numbers {
    /// (format on the card, layout, type)
    format: (u32, u32, u32),
    turns: [Option<(glow::Texture, usize)>; 4],
    turn: usize,
}

impl Numbers {
    /// Groups of four decimal numbers.
    pub fn decimal() -> Numbers {
        Numbers { format: (glow::RGBA32F, glow::RGBA, glow::FLOAT), turns: [None; 4], turn: 0 }
    }
    /// Whole numbers.
    pub fn whole() -> Numbers {
        Numbers { format: (glow::R32UI, glow::RED_INTEGER, glow::UNSIGNED_INT), turns: [None; 4], turn: 0 }
    }

    /// Sends the list (completing its last row) and returns the picture that holds it.
    pub unsafe fn send<T: Copy + Default>(&mut self, gl: &glow::Context, list: &mut Vec<T>) -> Option<glow::Texture> {
        let rows = list.len().div_ceil(ROW).max(1);
        list.resize(rows * ROW, T::default());
        self.turn = (self.turn + 1) % self.turns.len();
        let (format, layout, ty) = self.format;
        let turn = &mut self.turns[self.turn];
        match turn {
            Some((picture, room)) if *room >= rows => {
                gl.bind_texture(glow::TEXTURE_2D, Some(*picture));
                let data = glow::PixelUnpackData::Slice(Some(bytes(list)));
                gl.tex_sub_image_2d(glow::TEXTURE_2D, 0, 0, 0, ROW as i32, rows as i32, layout, ty, data);
            }
            _ => {
                let picture = match turn {
                    Some((picture, _)) => *picture,
                    None => gl.create_texture().ok()?,
                };
                gl.bind_texture(glow::TEXTURE_2D, Some(picture));
                for (what, how) in [
                    (glow::TEXTURE_MIN_FILTER, glow::NEAREST),
                    (glow::TEXTURE_MAG_FILTER, glow::NEAREST),
                    (glow::TEXTURE_WRAP_S, glow::CLAMP_TO_EDGE),
                    (glow::TEXTURE_WRAP_T, glow::CLAMP_TO_EDGE),
                ] {
                    gl.tex_parameter_i32(glow::TEXTURE_2D, what, how as i32);
                }
                // room to grow, so that a list that gets longer little by little is not remade every time
                let room = rows + rows / 2;
                list.resize(room * ROW, T::default());
                let data = glow::PixelUnpackData::Slice(Some(bytes(list)));
                gl.tex_image_2d(glow::TEXTURE_2D, 0, format as i32, ROW as i32, room as i32, 0, layout, ty, data);
                *turn = Some((picture, room));
            }
        }
        turn.map(|(picture, _)| picture)
    }
}

/// Part of a model with one material.
pub struct GpuMesh {
    pub vao: glow::VertexArray,
    buffers: [glow::Buffer; 2],
    pub count: i32,
    /// Which part of its model it is.
    pub place: usize,
    pub moves: Option<Moves>,
    pub material: Material,
    /// Index of the skin whose joints move this mesh.
    pub skin: Option<usize>,
    /// The lowest and the highest corners of a box around the part, in the space of the model.
    pub bounds: [Vec3; 2],
}

impl GpuMesh {
    /// `sizes`: how many numbers each thing that a corner carries takes, in the order of the shaders.
    unsafe fn new(gl: &glow::Context, corners: &[f32], indices: &[u32], sizes: &[i32], material: Material) -> Result<GpuMesh, String> {
        let vao = gl.create_vertex_array()?;
        gl.bind_vertex_array(Some(vao));
        let buffers = [gl.create_buffer()?, gl.create_buffer()?];
        gl.bind_buffer(glow::ARRAY_BUFFER, Some(buffers[0]));
        gl.buffer_data_u8_slice(glow::ARRAY_BUFFER, bytes(corners), glow::STATIC_DRAW);
        gl.bind_buffer(glow::ELEMENT_ARRAY_BUFFER, Some(buffers[1]));
        gl.buffer_data_u8_slice(glow::ELEMENT_ARRAY_BUFFER, bytes(indices), glow::STATIC_DRAW);
        attributes(gl, sizes);
        gl.bind_vertex_array(None);
        let bounds = bounds(corners, sizes.iter().sum::<i32>() as usize);
        Ok(GpuMesh { vao, buffers, count: indices.len() as i32, place: 0, moves: None, material, skin: None, bounds })
    }

    unsafe fn delete(&self, gl: &glow::Context) {
        gl.delete_vertex_array(self.vao);
        self.buffers.iter().for_each(|b| gl.delete_buffer(*b));
        self.moves.iter().for_each(|m| gl.delete_texture(m.0));
    }
}

/// How far the morphs take the corners of a part, in a picture where the shaders read it: two groups
/// of numbers for each corner that a morph moves, how far it goes and how its normal changes.
pub struct Moves(pub glow::Texture);

/// How many groups of numbers there are in each row of it (the shaders know it too),
const MOVES_ROW: usize = 4096;
/// and how many rows any card can hold.
const MOVES_ROWS: usize = 8192;
/// How many corners the morphs of a part can move, all of them together: what is more stays as it is.
pub const MOST_MOVES: usize = MOVES_ROW * MOVES_ROWS / 2;

impl Moves {
    unsafe fn new(gl: &glow::Context, bends: &[Bend]) -> Result<Moves, String> {
        let all = bends.iter().flat_map(|b| &b.moves).take(MOST_MOVES);
        let mut numbers: Vec<[f32; 4]> = all.flat_map(|m| m.map(|v| v.extend(0.0).to_array())).collect();
        let rows = numbers.len().div_ceil(MOVES_ROW);
        numbers.resize(rows * MOVES_ROW, [0.0; 4]);
        let picture = gl.create_texture()?;
        gl.bind_texture(glow::TEXTURE_2D, Some(picture));
        gl.tex_parameter_i32(glow::TEXTURE_2D, glow::TEXTURE_MIN_FILTER, glow::NEAREST as i32);
        gl.tex_parameter_i32(glow::TEXTURE_2D, glow::TEXTURE_MAG_FILTER, glow::NEAREST as i32);
        let data = glow::PixelUnpackData::Slice(Some(bytes(&numbers)));
        gl.tex_image_2d(glow::TEXTURE_2D, 0, glow::RGBA16F as i32, MOVES_ROW as i32, rows as i32, 0, glow::RGBA, glow::FLOAT, data);
        Ok(Moves(picture))
    }
}

/// Describes the buffer in use: decimal numbers packed one after the other, `sizes` at a time.
pub unsafe fn attributes(gl: &glow::Context, sizes: &[i32]) {
    let stride = sizes.iter().sum::<i32>() * 4;
    let mut offset = 0;
    for (i, size) in sizes.iter().enumerate() {
        gl.enable_vertex_attrib_array(i as u32);
        gl.vertex_attrib_pointer_f32(i as u32, *size, glow::FLOAT, false, stride, offset);
        offset += size * 4;
    }
}

/// A buffer whose contents change every frame.
pub unsafe fn stream(gl: &glow::Context, sizes: &[i32]) -> Result<(glow::VertexArray, glow::Buffer), String> {
    let vao = gl.create_vertex_array()?;
    gl.bind_vertex_array(Some(vao));
    let buffer = gl.create_buffer()?;
    gl.bind_buffer(glow::ARRAY_BUFFER, Some(buffer));
    attributes(gl, sizes);
    gl.bind_vertex_array(None);
    Ok((vao, buffer))
}

struct Model {
    version: u64,
    /// Frame in which it was last drawn.
    used: u64,
    parts: Vec<GpuMesh>,
}

struct Picture {
    id: glow::Texture,
    /// Solid things have holes where it is clear.
    holes: bool,
    used: u64,
    /// Memory it takes: as plain pixels, and compressed.
    plain: usize,
    packed: usize,
}

struct LayerMap {
    texture: glow::Texture,
    version: u64,
    used: u64,
}

/// Sends how much there is of each layer at each place, four of them in each picture.
unsafe fn send_map(gl: &glow::Context, texture: glow::Texture, map: &crate::terrain::Map) {
    let pictures = map.levels.len().div_ceil(4).max(1);
    let mut all = vec![0u8; map.cols * map.rows * 4 * pictures];
    for (i, level) in map.levels.iter().enumerate() {
        let start = map.cols * map.rows * 4 * (i / 4) + i % 4;
        level.iter().enumerate().for_each(|(p, v)| all[start + p * 4] = *v);
    }
    gl.bind_texture(glow::TEXTURE_2D_ARRAY, Some(texture));
    let data = glow::PixelUnpackData::Slice(Some(&all));
    let size = [map.cols, map.rows, pictures].map(|n| n as i32);
    gl.tex_image_3d(glow::TEXTURE_2D_ARRAY, 0, glow::RGBA8 as i32, size[0], size[1], size[2], 0, glow::RGBA, glow::UNSIGNED_BYTE, data);
    gl.generate_mipmap(glow::TEXTURE_2D_ARRAY);
    for (what, how) in [
        (glow::TEXTURE_MIN_FILTER, glow::LINEAR_MIPMAP_LINEAR),
        (glow::TEXTURE_MAG_FILTER, glow::LINEAR),
        (glow::TEXTURE_WRAP_S, glow::CLAMP_TO_EDGE),
        (glow::TEXTURE_WRAP_T, glow::CLAMP_TO_EDGE),
    ] {
        gl.tex_parameter_i32(glow::TEXTURE_2D_ARRAY, what, how as i32);
    }
    gl.bind_texture(glow::TEXTURE_2D_ARRAY, None);
}

/// The meshes and the pictures on the card. What is not drawn for a while is thrown away: editing
/// meshes and reloading files makes new ones on every change.
pub struct Store {
    shapes: HashMap<Shape, GpuMesh>,
    models: HashMap<u64, Model>,
    pictures: HashMap<u64, Picture>,
    frame: u64,
    /// Strongest anisotropic filtering the card offers (sharper textures seen at an angle).
    anisotropy: f32,
    /// Block formats the card draws directly (compressed textures).
    support: crate::texcomp::Support,
    /// The pictures of the decals.
    pub pile: Pile,
    /// The pictures painted over the terrains, and where each one goes.
    pub grounds: Pile,
    maps: HashMap<u64, LayerMap>,
    /// Bytes that the pictures take: (plain, compressed), and how many there are.
    tex_bytes: (usize, usize, usize),
    /// One white pixel, put where a mesh has no texture: some drivers (notably on macOS) complain
    /// about a sampler with nothing bound even if it is never read.
    pub white: glow::Texture,
    /// The same for the piles of pictures, and for the maps of the shadows of lamps and of the sun
    /// (that shade nothing).
    pub white_pile: glow::Texture,
    pub no_shadows: glow::Texture,
    pub no_shadows_pile: glow::Texture,
}

/// A picture of one pixel, all in ones: white, or as far as can be if it is a map of shadows.
unsafe fn pixel(gl: &glow::Context, kind: u32, shadows: bool) -> Result<glow::Texture, String> {
    let picture = gl.create_texture()?;
    gl.bind_texture(kind, Some(picture));
    let (format, layout) = if shadows { (glow::DEPTH_COMPONENT16, glow::DEPTH_COMPONENT) } else { (glow::RGBA8, glow::RGBA) };
    let ty = if shadows { glow::UNSIGNED_SHORT } else { glow::UNSIGNED_BYTE };
    let ones = glow::PixelUnpackData::Slice(Some(&[255; 4]));
    if kind == glow::TEXTURE_2D_ARRAY {
        gl.tex_image_3d(kind, 0, format as i32, 1, 1, 1, 0, layout, ty, ones);
    } else {
        gl.tex_image_2d(kind, 0, format as i32, 1, 1, 0, layout, ty, ones);
    }
    if shadows {
        compares(gl, kind);
    } else {
        gl.tex_parameter_i32(kind, glow::TEXTURE_MIN_FILTER, glow::NEAREST as i32);
        gl.tex_parameter_i32(kind, glow::TEXTURE_MAG_FILTER, glow::NEAREST as i32);
    }
    gl.bind_texture(kind, None);
    Ok(picture)
}

/// Something to send to the card before a frame needs it, so that no frame waits for all of it.
pub enum Early {
    Model(Arc<ModelData>),
    Picture(Arc<TextureData>, Kind),
    /// A picture of a decal, or its relief.
    Decal(Arc<TextureData>, bool),
    /// The same, of what is painted on a terrain.
    Ground(Arc<TextureData>, bool),
}

/// The pictures of a model and what each one is for.
pub fn pictures_of(m: &ModelData) -> impl Iterator<Item = (&Arc<TextureData>, Kind)> {
    m.subs.iter().flat_map(|s| {
        let (m, b) = (&s.material, s.material.blend.as_deref());
        let base = m.texture.iter().map(|t| (t, if m.see_through() { Kind::Clear } else { Kind::Holes }));
        let colors = [&m.finish, &m.glow].into_iter().chain(b.map(|b| &b.texture)).flatten().map(|t| (t, Kind::Color));
        let reliefs = [&m.normal].into_iter().chain(b.map(|b| &b.normal)).flatten().map(|t| (t, Kind::Normal));
        base.chain(colors).chain(reliefs)
    })
}

impl Store {
    pub unsafe fn new(gl: &glow::Context) -> Result<Store, String> {
        let mut shapes = HashMap::new();
        for shape in Shape::ALL {
            let (corners, indices) = super::shapes::build_mesh(shape);
            shapes.insert(shape, GpuMesh::new(gl, &corners, &indices, &[3, 3, 2], Material::default())?);
        }
        let exts = gl.supported_extensions();
        let has = |names: &[&str]| names.iter().any(|n| exts.contains(*n));
        let anisotropy = if has(&["GL_EXT_texture_filter_anisotropic", "GL_ARB_texture_filter_anisotropic"]) {
            gl.get_parameter_f32(0x84FF).min(16.0)
        } else {
            0.0
        };
        let version = gl.version();
        let support = crate::texcomp::Support {
            s3tc: has(&["GL_EXT_texture_compression_s3tc", "GL_S3_s3tc", "GL_EXT_texture_compression_dxt1"]),
            // core since OpenGL 3.0
            rgtc: !version.is_embedded || has(&["GL_EXT_texture_compression_rgtc"]),
            bptc: (!version.is_embedded && (version.major, version.minor) >= (4, 2))
                || has(&["GL_ARB_texture_compression_bptc", "GL_EXT_texture_compression_bptc"]),
        };
        Ok(Store {
            shapes,
            models: HashMap::new(),
            pictures: HashMap::new(),
            frame: 0,
            anisotropy,
            support,
            pile: Pile::default(),
            grounds: Pile::repeating(),
            maps: HashMap::new(),
            tex_bytes: (0, 0, 0),
            white: pixel(gl, glow::TEXTURE_2D, false)?,
            white_pile: pixel(gl, glow::TEXTURE_2D_ARRAY, false)?,
            no_shadows: pixel(gl, glow::TEXTURE_2D, true)?,
            no_shadows_pile: pixel(gl, glow::TEXTURE_2D_ARRAY, true)?,
        })
    }

    /// Sends to the card what the frame needs and is not there yet.
    pub unsafe fn prepare(&mut self, gl: &glow::Context, f: &RenderFrame) {
        self.frame += 1;
        let marks = f.decals.iter().flat_map(|d| [(&d.picture, false), (&d.relief, true)]);
        self.pile.keep(gl, marks, self.support, self.anisotropy);
        self.keep_layers(gl, f);
        for item in &f.items {
            if let MeshRef::Model(m) = &item.mesh {
                self.keep_model(gl, m);
                for (t, kind) in pictures_of(m) {
                    self.keep_picture(gl, t, kind);
                }
            }
            if let Some(t) = &item.texture {
                self.keep_picture(gl, t, Kind::Holes);
            }
        }
        if self.frame % 240 == 0 {
            self.clean(gl);
        }
    }

    /// Sends something that no frame shows yet.
    pub unsafe fn send_early(&mut self, gl: &glow::Context, what: &Early) {
        match what {
            Early::Model(m) => self.keep_model(gl, m),
            Early::Picture(t, kind) => self.keep_picture(gl, t, *kind),
            Early::Decal(t, relief) => self.pile.keep(gl, std::iter::once((&Some(t.clone()), *relief)), self.support, self.anisotropy),
            Early::Ground(t, relief) => self.grounds.keep(gl, std::iter::once((&Some(t.clone()), *relief)), self.support, self.anisotropy),
        }
    }

    unsafe fn clean(&mut self, gl: &glow::Context) {
        let old = |used: u64| self.frame - used > 600;
        self.models.retain(|_, m| {
            if old(m.used) {
                m.parts.iter().for_each(|p| p.delete(gl));
            }
            !old(m.used)
        });
        self.maps.retain(|_, m| {
            if old(m.used) {
                gl.delete_texture(m.texture);
            }
            !old(m.used)
        });
        let bytes = &mut self.tex_bytes;
        self.pictures.retain(|_, p| {
            if old(p.used) {
                gl.delete_texture(p.id);
                *bytes = (bytes.0 - p.plain, bytes.1 - p.packed, bytes.2 - 1);
            }
            !old(p.used)
        });
    }

    /// Sends what is painted over the terrains of a frame.
    unsafe fn keep_layers(&mut self, gl: &glow::Context, f: &RenderFrame) {
        let models = f.items.iter().filter_map(|item| match &item.mesh {
            MeshRef::Model(m) => Some(m),
            MeshRef::Shape(_) => None,
        });
        let all: Vec<&Arc<Layers>> = models.flat_map(|m| &m.subs).filter_map(|s| s.material.layers.as_ref()).collect();
        if all.is_empty() && self.maps.is_empty() {
            return;
        }
        let pictures = all.iter().flat_map(|l| &l.looks).flat_map(|l| [(&l.texture, false), (&l.relief, true)]);
        self.grounds.keep(gl, pictures, self.support, self.anisotropy);
        for l in all {
            let known = self.maps.get_mut(&l.id);
            if let Some(known) = known {
                known.used = self.frame;
                if known.version == l.version {
                    continue;
                }
            }
            let had = self.maps.get(&l.id).map(|m| m.texture);
            let Some(texture) = had.or_else(|| gl.create_texture().ok()) else { continue };
            send_map(gl, texture, &l.map);
            self.maps.insert(l.id, LayerMap { texture, version: l.version, used: self.frame });
        }
    }

    /// Where each of the layers of a terrain goes.
    pub fn map(&self, l: &Layers) -> Option<glow::Texture> {
        self.maps.get(&l.id).map(|m| m.texture)
    }

    /// Bytes of texture memory in use: (plain, compressed) and the number of textures.
    pub fn tex_bytes(&self) -> (usize, usize, usize) {
        let mut sum = self.tex_bytes;
        for pile in [&self.pile, &self.grounds] {
            sum = (sum.0 + pile.bytes.0, sum.1 + pile.bytes.1, sum.2 + pile.texture().is_some() as usize);
        }
        sum
    }

    pub fn parts(&self, mesh: &MeshRef) -> &[GpuMesh] {
        match mesh {
            MeshRef::Shape(s) => self.shapes.get(s).map(std::slice::from_ref).unwrap_or_default(),
            MeshRef::Model(m) => self.models.get(&m.id).map(|m| m.parts.as_slice()).unwrap_or_default(),
        }
    }

    pub fn picture(&self, t: Option<&Arc<TextureData>>) -> Option<glow::Texture> {
        self.pictures.get(&t?.id).map(|p| p.id)
    }

    /// Whether a picture opens holes in what is covered with it.
    pub fn holes(&self, t: Option<&Arc<TextureData>>) -> bool {
        t.and_then(|t| self.pictures.get(&t.id)).is_some_and(|p| p.holes)
    }

    unsafe fn keep_model(&mut self, gl: &glow::Context, m: &Arc<ModelData>) {
        if let Some(known) = self.models.get_mut(&m.id) {
            known.used = self.frame;
            if known.version == m.version {
                // painting on a terrain changes how it looks and nothing else
                for part in &mut known.parts {
                    let look = &m.subs[part.place].material;
                    if look.layers.as_ref().map(Arc::as_ptr) != part.material.layers.as_ref().map(Arc::as_ptr) {
                        part.material = look.clone();
                    }
                }
                return;
            }
            // an animated model moved: new corners take the place of the old ones
            known.parts.iter().for_each(|p| p.delete(gl));
        }
        let parts = m.subs.iter().enumerate().filter_map(|(i, s)| upload(gl, i, s, m.skeleton.is_some()).ok()).collect();
        self.models.insert(m.id, Model { version: m.version, used: self.frame, parts });
    }

    unsafe fn keep_picture(&mut self, gl: &glow::Context, t: &Arc<TextureData>, kind: Kind) {
        if let Some(known) = self.pictures.get_mut(&t.id) {
            known.used = self.frame;
            return;
        }
        if t.rgba.len() != (t.width as usize) * (t.height as usize) * 4 || t.width == 0 {
            return;
        }
        let Ok(id) = gl.create_texture() else { return };
        gl.bind_texture(glow::TEXTURE_2D, Some(id));
        gl.pixel_store_i32(glow::UNPACK_ALIGNMENT, 1);
        let ready = t.ready.lock().ok().and_then(|mut r| r.take()).filter(|r| r.asked == kind);
        let kind = ready.as_ref().map_or_else(|| kind.of(&t.rgba), |r| r.kind);
        let packed = self.send_packed(gl, t, kind, ready.map(|r| r.packed));
        let plain = if packed > 0 { 0 } else { t.rgba.len() * 4 / 3 };
        if packed == 0 {
            let send = |level: usize, w: u32, h: u32, rgba: &[u8]| {
                let pixels = glow::PixelUnpackData::Slice(Some(rgba));
                gl.tex_image_2d(glow::TEXTURE_2D, level as i32, glow::RGBA8 as i32, w as i32, h as i32, 0, glow::RGBA, glow::UNSIGNED_BYTE, pixels);
            };
            if matches!(kind, Kind::Holes | Kind::Clear) {
                let levels = crate::texcomp::mip_chain(&t.rgba, t.width, t.height, kind);
                levels.iter().enumerate().for_each(|(i, (w, h, rgba))| send(i, *w, *h, rgba));
            } else {
                send(0, t.width, t.height, &t.rgba);
                gl.generate_mipmap(glow::TEXTURE_2D);
            }
        }
        gl.tex_parameter_i32(glow::TEXTURE_2D, glow::TEXTURE_MIN_FILTER, glow::LINEAR_MIPMAP_LINEAR as i32);
        gl.tex_parameter_i32(glow::TEXTURE_2D, glow::TEXTURE_MAG_FILTER, glow::LINEAR as i32);
        if self.anisotropy > 1.0 {
            gl.tex_parameter_f32(glow::TEXTURE_2D, 0x84FE, self.anisotropy);
        }
        for (axis, past) in [glow::TEXTURE_WRAP_S, glow::TEXTURE_WRAP_T].into_iter().zip(t.past_edge) {
            let mode = match past {
                PastEdge::Repeat => glow::REPEAT,
                PastEdge::Mirror => glow::MIRRORED_REPEAT,
                PastEdge::Stretch => glow::CLAMP_TO_EDGE,
            };
            gl.tex_parameter_i32(glow::TEXTURE_2D, axis, mode as i32);
        }
        gl.pixel_store_i32(glow::UNPACK_ALIGNMENT, 4);
        let bytes = self.tex_bytes;
        self.tex_bytes = (bytes.0 + plain, bytes.1 + packed, bytes.2 + 1);
        self.pictures.insert(t.id, Picture { id, holes: kind == Kind::Holes, used: self.frame, plain, packed });
    }

    /// Sends a picture in a block format when the card draws it: files already compressed as they
    /// are, plain pictures compressed once (and cached) unless turned off or too small to matter.
    /// Returns the bytes it took, 0 = not sent.
    unsafe fn send_packed(&self, gl: &glow::Context, t: &TextureData, kind: Kind, ready: Option<Arc<GpuTexture>>) -> usize {
        let ready = t.gpu.clone().or(ready).filter(|g| self.support.has(g.format));
        let made = || {
            let worth = t.gpu.is_none() && crate::texcomp::enabled() && crate::texcomp::is_worth(t.width, t.height);
            let fits = worth && self.support.has(crate::texcomp::format_for(&t.rgba, kind));
            fits.then(|| Arc::new(crate::texcomp::compressed_for(&t.rgba, t.width, t.height, kind)))
        };
        let Some(g) = ready.or_else(made) else { return 0 };
        while gl.get_error() != glow::NO_ERROR {}
        for (level, (w, h, data)) in g.levels.iter().enumerate() {
            let format = g.format.gl_format() as i32;
            gl.compressed_tex_image_2d(glow::TEXTURE_2D, level as i32, format, *w as i32, *h as i32, 0, data.len() as i32, data);
        }
        gl.tex_parameter_i32(glow::TEXTURE_2D, glow::TEXTURE_MAX_LEVEL, g.levels.len() as i32 - 1);
        if gl.get_error() == glow::NO_ERROR {
            return g.bytes();
        }
        gl.tex_parameter_i32(glow::TEXTURE_2D, glow::TEXTURE_MAX_LEVEL, 1000);
        0
    }
}

/// Sends part number `place` of a model. The ones moved by a skeleton go in their rest pose, with
/// joints and weights, and the ones with morphs also with what these move: the shaders pose them.
unsafe fn upload(gl: &glow::Context, place: usize, s: &SubMesh, has_skeleton: bool) -> Result<GpuMesh, String> {
    let mut mesh = corners(gl, s, has_skeleton)?;
    mesh.place = place;
    mesh.moves = if s.bends.is_empty() { None } else { Some(Moves::new(gl, &s.bends)?) };
    Ok(mesh)
}

unsafe fn corners(gl: &glow::Context, s: &SubMesh, has_skeleton: bool) -> Result<GpuMesh, String> {
    let Some(skin) = s.skin.as_ref().filter(|_| has_skeleton) else {
        return GpuMesh::new(gl, &s.vertices, &s.indices, &[3, 3, 2], s.material.clone());
    };
    let mut v = Vec::with_capacity(skin.positions.len() * 16);
    for i in 0..skin.positions.len() {
        v.extend_from_slice(&skin.positions[i].to_array());
        v.extend_from_slice(&skin.normals[i].to_array());
        v.extend_from_slice(&s.vertices[i * 8 + 6..i * 8 + 8]);
        v.extend(skin.joints[i].map(|j| (j as usize).min(MAX_JOINTS - 1) as f32));
        let w = skin.weights[i];
        let total: f32 = w.iter().sum();
        v.extend(if total > 1e-6 { w.map(|x| x / total) } else { [1.0, 0.0, 0.0, 0.0] });
    }
    let mut mesh = GpuMesh::new(gl, &v, &s.indices, &[3, 3, 2, 4, 4], s.material.clone())?;
    mesh.skin = Some(skin.skin);
    Ok(mesh)
}

/// The box around the corners of a mesh, each made of `size` numbers.
fn bounds(corners: &[f32], size: usize) -> [Vec3; 2] {
    let (mut min, mut max) = (Vec3::INFINITY, Vec3::NEG_INFINITY);
    for c in corners.chunks_exact(size) {
        let p = Vec3::new(c[0], c[1], c[2]);
        (min, max) = (min.min(p), max.max(p));
    }
    if min.is_finite() && max.is_finite() {
        [min, max]
    } else {
        [Vec3::ZERO; 2]
    }
}
