use super::{egl::*, gl, Clipboard, NativeDisplayData, Request};
use crate::EventHandler;
use std::{
    convert::TryFrom,
    ffi::{c_void, CString},
    sync::mpsc,
};

const EGL_PLATFORM_SURFACELESS_MESA: u32 = 0x31dd;
const EGL_PBUFFER_BIT: i32 = 1;
const EGL_RENDERABLE_TYPE: i32 = 0x3040;
const EGL_OPENGL_ES2_BIT: i32 = 4;
const EGL_OPENGL_ES_API: u32 = 0x30a0;

type GetPlatformDisplay = unsafe extern "C" fn(u32, *mut c_void, *const isize) -> EGLDisplay;
type BindApi = unsafe extern "C" fn(u32) -> EGLBoolean;

struct HeadlessDisplay {
    egl: LibEgl,
    display: EGLDisplay,
    config: EGLConfig,
    context: EGLContext,
    surface: EGLSurface,
}

impl HeadlessDisplay {
    unsafe fn new(conf: &crate::conf::Conf) -> Result<Self, String> {
        if conf.window_width <= 0 || conf.window_height <= 0 {
            return Err("framebuffer dimensions must be positive".into());
        }
        let egl = LibEgl::try_load().ok_or("cannot load libEGL")?;
        let get_display: GetPlatformDisplay = egl
            .module
            .get_symbol("eglGetPlatformDisplay")
            .map_err(|err| err.to_string())?;
        let bind_api: BindApi = egl
            .module
            .get_symbol("eglBindAPI")
            .map_err(|err| err.to_string())?;
        let mut headless = Self {
            display: get_display(EGL_PLATFORM_SURFACELESS_MESA, null_mut(), null_mut()),
            egl,
            config: null_mut(),
            context: null_mut(),
            surface: null_mut(),
        };
        if headless.display.is_null() {
            return Err(headless.error("eglGetPlatformDisplay"));
        }
        let egl = &headless.egl;
        if (egl.eglInitialize.unwrap())(headless.display, null_mut(), null_mut()) == 0 {
            return Err(headless.error("eglInitialize"));
        }
        if bind_api(EGL_OPENGL_ES_API) == 0 {
            return Err(headless.error("eglBindAPI"));
        }
        let samples = if conf.sample_count > 1 {
            conf.sample_count
        } else {
            0
        };
        let attributes = [
            EGL_SURFACE_TYPE as i32,
            EGL_PBUFFER_BIT,
            EGL_RENDERABLE_TYPE,
            EGL_OPENGL_ES2_BIT,
            EGL_RED_SIZE as i32,
            8,
            EGL_GREEN_SIZE as i32,
            8,
            EGL_BLUE_SIZE as i32,
            8,
            EGL_ALPHA_SIZE as i32,
            // GLES copies into RGBA textures require an alpha-capable framebuffer.
            8,
            EGL_DEPTH_SIZE as i32,
            16,
            EGL_STENCIL_SIZE as i32,
            0,
            EGL_SAMPLES as i32,
            samples,
            EGL_NONE as i32,
        ];
        let mut count = 0;
        if (egl.eglChooseConfig.unwrap())(
            headless.display,
            attributes.as_ptr(),
            &mut headless.config,
            1,
            &mut count,
        ) == 0
            || count == 0
        {
            return Err(headless.error("eglChooseConfig"));
        }
        let attributes = [EGL_CONTEXT_CLIENT_VERSION as i32, 2, EGL_NONE as i32];
        headless.context = (egl.eglCreateContext.unwrap())(
            headless.display,
            headless.config,
            null_mut(),
            attributes.as_ptr(),
        );
        if headless.context.is_null() {
            return Err(headless.error("eglCreateContext"));
        }
        headless.resize(conf.window_width, conf.window_height)?;
        gl::load_gl_funcs(|proc| {
            let name = CString::new(proc).unwrap();
            (headless.egl.eglGetProcAddress.unwrap())(name.as_ptr())
        });
        Ok(headless)
    }

    unsafe fn resize(&mut self, width: i32, height: i32) -> Result<(), String> {
        if width <= 0 || height <= 0 {
            return Err("framebuffer dimensions must be positive".into());
        }
        let attributes = [
            EGL_WIDTH as i32,
            width,
            EGL_HEIGHT as i32,
            height,
            EGL_NONE as i32,
        ];
        let surface = (self.egl.eglCreatePbufferSurface.unwrap())(
            self.display,
            self.config,
            attributes.as_ptr(),
        );
        if surface.is_null() {
            return Err(self.error("eglCreatePbufferSurface"));
        }
        if (self.egl.eglMakeCurrent.unwrap())(self.display, surface, surface, self.context) == 0 {
            let error = self.error("eglMakeCurrent");
            (self.egl.eglDestroySurface.unwrap())(self.display, surface);
            return Err(error);
        }
        if !self.surface.is_null() {
            (self.egl.eglDestroySurface.unwrap())(self.display, self.surface);
        }
        self.surface = surface;
        Ok(())
    }

    fn error(&self, operation: &str) -> String {
        format!("{} failed (EGL error 0x{:04x})", operation, unsafe {
            (self.egl.eglGetError.unwrap())()
        })
    }
}

impl Drop for HeadlessDisplay {
    fn drop(&mut self) {
        if self.display.is_null() {
            return;
        }
        unsafe {
            (self.egl.eglMakeCurrent.unwrap())(self.display, null_mut(), null_mut(), null_mut());
            if !self.surface.is_null() {
                (self.egl.eglDestroySurface.unwrap())(self.display, self.surface);
            }
            if !self.context.is_null() {
                (self.egl.eglDestroyContext.unwrap())(self.display, self.context);
            }
            (self.egl.eglTerminate.unwrap())(self.display);
        }
    }
}

#[derive(Default)]
struct HeadlessClipboard(Option<String>);

impl Clipboard for HeadlessClipboard {
    fn get(&mut self) -> Option<String> {
        self.0.clone()
    }

    fn set(&mut self, string: &str) {
        self.0 = Some(string.into());
    }
}

pub fn run<F>(conf: &crate::conf::Conf, f: &mut Option<F>) -> Result<(), String>
where
    F: 'static + FnOnce() -> Box<dyn EventHandler>,
{
    unsafe {
        let mut headless = HeadlessDisplay::new(conf)?;
        let (tx, rx) = mpsc::channel();
        crate::set_display(NativeDisplayData {
            blocking_event_loop: conf.platform.blocking_event_loop,
            ..NativeDisplayData::new(
                conf.window_width,
                conf.window_height,
                tx,
                Box::new(HeadlessClipboard::default()),
            )
        });
        let mut handler = (f.take().unwrap())();
        let mut update_requested = true;
        while !crate::native_display().lock().unwrap().quit_ordered {
            let request = if conf.platform.blocking_event_loop && !update_requested {
                Some(rx.recv().map_err(|err| err.to_string())?)
            } else {
                None
            };
            for request in request.into_iter().chain(rx.try_iter()) {
                match request {
                    Request::ScheduleUpdate => update_requested = true,
                    Request::SetWindowSize {
                        new_width,
                        new_height,
                    } => {
                        let width = i32::try_from(new_width).map_err(|err| err.to_string())?;
                        let height = i32::try_from(new_height).map_err(|err| err.to_string())?;
                        headless.resize(width, height)?;
                        {
                            let mut display = crate::native_display().lock().unwrap();
                            display.screen_width = width;
                            display.screen_height = height;
                        }
                        handler.resize_event(width as f32, height as f32);
                        update_requested = true;
                    }
                    _ => {}
                }
            }
            let display = crate::native_display().lock().unwrap();
            if display.quit_ordered {
                break;
            }
            if display.quit_requested {
                drop(display);
                handler.quit_requested_event();
                let mut display = crate::native_display().lock().unwrap();
                if display.quit_requested {
                    display.quit_ordered = true;
                    break;
                }
            } else {
                drop(display);
            }
            if update_requested || !conf.platform.blocking_event_loop {
                update_requested = false;
                handler.update();
                handler.draw();
                gl::glFlush();
            }
        }
        Ok(())
    }
}
