//! Drawing without a window, for the tests: an OpenGL context of its own, made with EGL, where
//! the pictures of the renderer can be drawn and looked at pixel by pixel.
//!
//! It needs the EGL library and a driver; Mesa draws by software when there is no card. Where
//! they are missing the tests that draw do nothing, unless `CRYO_TEST_GL=1` says that they are
//! expected (as in the automatic checks).
//!
//! What they draw with has only the functions of OpenGL 4.1, as on a Mac, where there will never be
//! a newer one; and at every draw the pictures that the program may look at must be there, which
//! is where the Mac complains and others say nothing.

use crate::render::{RenderFrame, Renderer};
use eframe::glow::{self, HasContext};
use glam::{Mat4, Vec3};
use std::cell::RefCell;
use std::ffi::{c_char, c_void, CString};
use std::sync::OnceLock;

type Ptr = *mut c_void;

/// The functions of EGL used here.
struct Egl {
    lib: libloading::Library,
    display: Ptr,
    context: Ptr,
}

impl Egl {
    unsafe fn function<T: Copy>(lib: &libloading::Library, name: &str) -> Option<T> {
        lib.get::<T>(name.as_bytes()).ok().map(|f| *f)
    }

    /// Makes a context that draws to no window, current in this thread.
    unsafe fn new() -> Option<Egl> {
        const SURFACELESS: u32 = 0x31DD;
        const OPENGL_API: u32 = 0x30A2;
        let lib = libloading::Library::new("libEGL.so.1").ok()?;
        let address: unsafe extern "C" fn(*const c_char) -> Ptr = Self::function(&lib, "eglGetProcAddress")?;
        let platform = address(c"eglGetPlatformDisplayEXT".as_ptr());
        if platform.is_null() {
            return None;
        }
        let platform: unsafe extern "C" fn(u32, Ptr, *const i32) -> Ptr = std::mem::transmute(platform);
        let initialize: unsafe extern "C" fn(Ptr, *mut i32, *mut i32) -> u32 = Self::function(&lib, "eglInitialize")?;
        let bind_api: unsafe extern "C" fn(u32) -> u32 = Self::function(&lib, "eglBindAPI")?;
        let choose: unsafe extern "C" fn(Ptr, *const i32, *mut Ptr, i32, *mut i32) -> u32 = Self::function(&lib, "eglChooseConfig")?;
        let create: unsafe extern "C" fn(Ptr, Ptr, Ptr, *const i32) -> Ptr = Self::function(&lib, "eglCreateContext")?;
        let current: unsafe extern "C" fn(Ptr, Ptr, Ptr, Ptr) -> u32 = Self::function(&lib, "eglMakeCurrent")?;
        let none = std::ptr::null_mut();
        let display = platform(SURFACELESS, none, std::ptr::null());
        if display.is_null() || initialize(display, &mut 0, &mut 0) == 0 || bind_api(OPENGL_API) == 0 {
            return None;
        }
        // any configuration that draws with OpenGL
        let (mut config, mut found) = (none, 0);
        choose(display, [0x3033, 0, 0x3040, 8, 0x3038].as_ptr(), &mut config, 1, &mut found);
        // OpenGL 3.3, without what later versions removed
        let context = create(display, config, none, [0x3098, 3, 0x30FB, 3, 0x30FD, 1, 0x3038].as_ptr());
        if context.is_null() || current(display, none, none, context) == 0 {
            return None;
        }
        Some(Egl { lib, display, context })
    }

    /// A function of OpenGL, if a Mac has it. The ones that draw pass by `watched` first.
    fn address(&self, name: &str) -> *const c_void {
        match name {
            _ if !on_a_mac(name) => std::ptr::null(),
            "glDrawArrays" => watched::arrays as *const c_void,
            "glDrawElementsInstanced" => watched::elements as *const c_void,
            _ => self.real_address(name),
        }
    }

    fn real_address(&self, name: &str) -> *const c_void {
        let name = CString::new(name).unwrap();
        unsafe {
            let f: unsafe extern "C" fn(*const c_char) -> Ptr = Self::function(&self.lib, "eglGetProcAddress").unwrap();
            f(name.as_ptr())
        }
    }
}

impl Drop for Egl {
    fn drop(&mut self) {
        unsafe {
            let none = std::ptr::null_mut();
            if let Some(current) = Self::function::<unsafe extern "C" fn(Ptr, Ptr, Ptr, Ptr) -> u32>(&self.lib, "eglMakeCurrent") {
                current(self.display, none, none, none);
            }
            if let Some(destroy) = Self::function::<unsafe extern "C" fn(Ptr, Ptr) -> u32>(&self.lib, "eglDestroyContext") {
                destroy(self.display, self.context);
            }
        }
    }
}

/// Whether a Mac has a function of OpenGL (the list is of version 4.1, core profile).
fn on_a_mac(name: &str) -> bool {
    static HAS: OnceLock<std::collections::HashSet<&str>> = OnceLock::new();
    HAS.get_or_init(|| include_str!("../testdata/opengl-4.1.txt").lines().collect()).contains(name)
}

/// The functions that draw, with a look at the pictures in use before each one.
mod watched {
    use super::*;

    type Arrays = unsafe extern "system" fn(u32, i32, i32);
    type Elements = unsafe extern "system" fn(u32, i32, u32, *const c_void, i32);
    pub static REAL: OnceLock<(Arrays, Elements)> = OnceLock::new();

    thread_local! {
        /// The context of this thread, to ask it things, and what was found wrong.
        pub static ASK: RefCell<Option<glow::Context>> = const { RefCell::new(None) };
        pub static WRONG: RefCell<Vec<String>> = const { RefCell::new(vec![]) };
    }

    pub unsafe extern "system" fn arrays(mode: u32, first: i32, count: i32) {
        look();
        REAL.get().unwrap().0(mode, first, count);
    }

    pub unsafe extern "system" fn elements(mode: u32, count: i32, ty: u32, from: *const c_void, copies: i32) {
        look();
        REAL.get().unwrap().1(mode, count, ty, from, copies);
    }

    /// Every sampler of the program in use must have a whole picture, of its kind, to look at.
    unsafe fn look() {
        ASK.with_borrow(|gl| {
            let gl = gl.as_ref().unwrap();
            let Some(program) = gl.get_parameter_program(glow::CURRENT_PROGRAM) else { return };
            let active = gl.get_parameter_i32(glow::ACTIVE_TEXTURE);
            for i in 0..gl.get_active_uniforms(program) {
                let Some(u) = gl.get_active_uniform(program, i) else { continue };
                let (kind, bound) = match u.utype {
                    glow::SAMPLER_2D | glow::SAMPLER_2D_SHADOW | glow::UNSIGNED_INT_SAMPLER_2D => (glow::TEXTURE_2D, glow::TEXTURE_BINDING_2D),
                    glow::SAMPLER_2D_ARRAY | glow::SAMPLER_2D_ARRAY_SHADOW => (glow::TEXTURE_2D_ARRAY, glow::TEXTURE_BINDING_2D_ARRAY),
                    _ => continue,
                };
                let mut unit = [0];
                gl.get_uniform_i32(program, &gl.get_uniform_location(program, &u.name).unwrap(), &mut unit);
                gl.active_texture(glow::TEXTURE0 + unit[0] as u32);
                let whole = gl.get_parameter_texture(bound).is_some() && {
                    let of = |what| gl.get_tex_parameter_i32(kind, what);
                    let side = |level| gl.get_tex_level_parameter_i32(kind, level, glow::TEXTURE_WIDTH).max(gl.get_tex_level_parameter_i32(kind, level, glow::TEXTURE_HEIGHT));
                    let first = side(0);
                    let smaller = ![glow::NEAREST, glow::LINEAR].contains(&(of(glow::TEXTURE_MIN_FILTER) as u32));
                    first > 0 && (!smaller || side(of(glow::TEXTURE_MAX_LEVEL).min(first.ilog2() as i32)) > 0)
                };
                if !whole {
                    WRONG.with_borrow_mut(|w| w.push(format!("`{}` has no picture to look at", u.name)));
                }
            }
            gl.active_texture(active as u32);
        });
    }
}

/// A picture that the renderer draws to, with a renderer of its own.
pub struct Canvas {
    pub renderer: Renderer,
    pub gl: glow::Context,
    pub size: (i32, i32),
    /// The last picture would be better if it was drawn once more.
    pub better: bool,
    // after the two above: they need the context to clean up
    _egl: Egl,
}

/// The pixels of a picture, top row first.
#[derive(Clone)]
pub struct Picture {
    pub w: usize,
    pub h: usize,
    pub rgb: Vec<[u8; 3]>,
}

impl Picture {
    pub fn at(&self, x: usize, y: usize) -> [f32; 3] {
        self.rgb[y.min(self.h - 1) * self.w + x.min(self.w - 1)].map(|c| c as f32)
    }

    /// The average colour of a square around a point given from 0 to 1.
    pub fn mean(&self, u: f32, v: f32, reach: usize) -> [f32; 3] {
        let (cx, cy) = ((u * self.w as f32) as usize, (v * self.h as f32) as usize);
        let mut sum = [0.0; 3];
        let mut n = 0.0;
        for y in cy.saturating_sub(reach)..=(cy + reach).min(self.h - 1) {
            for x in cx.saturating_sub(reach)..=(cx + reach).min(self.w - 1) {
                let p = self.at(x, y);
                (0..3).for_each(|i| sum[i] += p[i]);
                n += 1.0;
            }
        }
        sum.map(|s| s / n)
    }

    pub fn light(&self, u: f32, v: f32, reach: usize) -> f32 {
        self.mean(u, v, reach).iter().sum::<f32>() / 3.0
    }

    /// Keeps the picture in the folder of `CRYO_TEST_PICTURES`, when there is one, to be looked at.
    pub fn keep(&self, name: &str) {
        let Some(dir) = std::env::var_os("CRYO_TEST_PICTURES") else { return };
        std::fs::create_dir_all(&dir).ok();
        let bytes: Vec<u8> = self.rgb.iter().flatten().copied().collect();
        if let Some(img) = image::RgbImage::from_raw(self.w as u32, self.h as u32, bytes) {
            img.save(std::path::Path::new(&dir).join(format!("{name}.png"))).ok();
        }
    }
}

impl Canvas {
    /// `None` where nothing can be drawn (no EGL or no driver).
    pub fn new(w: i32, h: i32) -> Option<Canvas> {
        let made = Self::make(w, h);
        if made.is_none() {
            assert!(std::env::var("CRYO_TEST_GL").as_deref() != Ok("1"), "no OpenGL here, and CRYO_TEST_GL=1 asks for it");
            eprintln!("no OpenGL here: nothing is drawn by this test");
        }
        made
    }

    fn make(w: i32, h: i32) -> Option<Canvas> {
        unsafe {
            let egl = Egl::new()?;
            let real = |name: &str| egl.real_address(name);
            watched::REAL.get_or_init(|| (std::mem::transmute(real("glDrawArrays")), std::mem::transmute(real("glDrawElementsInstanced"))));
            watched::ASK.set(Some(glow::Context::from_loader_function(real)));
            let gl = glow::Context::from_loader_function(|name| egl.address(name));
            let renderer = Renderer::new(&gl).unwrap_or_else(|e| panic!("{e}"));
            // what the window would be: a colour and a depth buffer
            let screen = gl.create_framebuffer().ok()?;
            gl.bind_framebuffer(glow::FRAMEBUFFER, Some(screen));
            for (format, place) in [(glow::RGBA8, glow::COLOR_ATTACHMENT0), (glow::DEPTH_COMPONENT24, glow::DEPTH_ATTACHMENT)] {
                let b = gl.create_renderbuffer().ok()?;
                gl.bind_renderbuffer(glow::RENDERBUFFER, Some(b));
                gl.renderbuffer_storage(glow::RENDERBUFFER, format, w, h);
                gl.framebuffer_renderbuffer(glow::FRAMEBUFFER, place, glow::RENDERBUFFER, Some(b));
            }
            assert_eq!(gl.check_framebuffer_status(glow::FRAMEBUFFER), glow::FRAMEBUFFER_COMPLETE);
            Some(Canvas { renderer, gl, size: (w, h), better: false, _egl: egl })
        }
    }

    pub fn draw(&mut self, frame: &RenderFrame) -> Picture {
        let (w, h) = self.size;
        unsafe {
            self.gl.viewport(0, 0, w, h);
            self.gl.scissor(0, 0, w, h);
            self.gl.enable(glow::SCISSOR_TEST);
            self.better = self.renderer.paint(&self.gl, frame, [0, 0, w, h]);
            assert_eq!(self.gl.get_error(), glow::NO_ERROR, "OpenGL complained");
            let mut wrong = watched::WRONG.take();
            wrong.sort();
            wrong.dedup();
            assert!(wrong.is_empty(), "{wrong:?}");
            let mut bytes = vec![0u8; (w * h * 4) as usize];
            self.gl.read_pixels(0, 0, w, h, glow::RGBA, glow::UNSIGNED_BYTE, glow::PixelPackData::Slice(Some(&mut bytes)));
            let (w, h) = (w as usize, h as usize);
            let rgb = (0..w * h).map(|i| ((h - 1 - i / w) * w + i % w) * 4).map(|i| [bytes[i], bytes[i + 1], bytes[i + 2]]).collect();
            Picture { w, h, rgb }
        }
    }
}

/// The view and the projection of a camera at `eye` that looks at `target`.
pub fn camera(eye: Vec3, target: Vec3, fov: f32, aspect: f32) -> (Mat4, Mat4) {
    (crate::render::look_to(eye, target - eye, Vec3::Y), crate::viewport::perspective(fov.to_radians(), aspect, 0.1, 500.0))
}
