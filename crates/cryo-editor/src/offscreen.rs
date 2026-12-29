//! Drawing without a window, for the tests: an OpenGL context of its own, made with EGL, where
//! the pictures of the renderer can be drawn and looked at pixel by pixel.
//!
//! It needs the EGL library and a driver; Mesa draws by software when there is no card. Where
//! they are missing the tests that draw do nothing, unless `CRYO_TEST_GL=1` says that they are
//! expected (as in the automatic checks).

use crate::render::{RenderFrame, Renderer};
use eframe::glow::{self, HasContext};
use glam::{Mat4, Vec3};
use std::ffi::{c_char, c_void, CString};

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

    fn address(&self, name: &str) -> *const c_void {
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
