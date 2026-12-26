#![cfg(target_os = "linux")]

use miniquad::{
    conf::{Conf, LinuxBackend},
    *,
};
use std::{cell::RefCell, rc::Rc};

#[derive(Default)]
struct Results {
    frames: usize,
    resizes: usize,
    quit_requests: usize,
    workers: Vec<std::thread::JoinHandle<()>>,
}

struct Stage {
    ctx: Box<dyn RenderingBackend>,
    results: Rc<RefCell<Results>>,
}

impl EventHandler for Stage {
    fn update(&mut self) {
        let expected = if self.results.borrow().frames == 0 {
            (16.0, 8.0)
        } else {
            (7.0, 5.0)
        };
        assert_eq!(window::screen_size(), expected);
        assert_eq!(window::dpi_scale(), 1.0);
        window::clipboard_set("headless clipboard");
        assert_eq!(
            window::clipboard_get().as_deref(),
            Some("headless clipboard")
        );
    }

    fn draw(&mut self) {
        let frame = self.results.borrow().frames;
        let color = match frame {
            0 => [1.0, 0.0, 0.0, 1.0],
            1 => [0.0, 1.0, 0.0, 1.0],
            2 => [0.0, 0.0, 1.0, 1.0],
            _ => panic!("headless backend did not quit"),
        };
        self.ctx.begin_default_pass(PassAction::clear_color(
            color[0], color[1], color[2], color[3],
        ));
        self.ctx.end_render_pass();
        self.ctx.commit_frame();
        let (width, height) = window::screen_size();
        let mut pixel = [0_u8; 4];
        unsafe {
            gl::glReadPixels(
                width as i32 - 1,
                height as i32 - 1,
                1,
                1,
                gl::GL_RGBA,
                gl::GL_UNSIGNED_BYTE,
                pixel.as_mut_ptr() as _,
            );
        }
        assert_eq!(pixel, color.map(|channel| (channel * 255.0) as u8));
        let texture = self.ctx.new_render_texture(TextureParams {
            width: width as u32,
            height: height as u32,
            ..Default::default()
        });
        unsafe {
            let RawId::OpenGl(id) = self.ctx.texture_raw_id(texture);
            gl::glBindTexture(gl::GL_TEXTURE_2D, id);
            gl::glCopyTexImage2D(
                gl::GL_TEXTURE_2D,
                0,
                gl::GL_RGBA,
                0,
                0,
                width as i32,
                height as i32,
                0,
            );
            assert_eq!(gl::glGetError(), gl::GL_NO_ERROR);
        }
        let mut copy = vec![0; width as usize * height as usize * 4];
        self.ctx.texture_read_pixels(texture, &mut copy);
        assert!(copy.chunks_exact(4).all(|copy| copy == pixel));
        self.ctx.delete_texture(texture);
        self.results.borrow_mut().frames += 1;
        if frame == 0 {
            window::set_window_size(7, 5);
        } else if frame == 1 {
            self.results
                .borrow_mut()
                .workers
                .push(std::thread::spawn(|| {
                    std::thread::sleep(std::time::Duration::from_millis(10));
                    window::request_quit();
                }));
        } else {
            window::request_quit();
        }
    }

    fn resize_event(&mut self, width: f32, height: f32) {
        assert_eq!((width, height), (7.0, 5.0));
        self.results.borrow_mut().resizes += 1;
    }

    fn quit_requested_event(&mut self) {
        let mut results = self.results.borrow_mut();
        results.quit_requests += 1;
        if results.quit_requests == 1 {
            window::cancel_quit();
            window::schedule_update();
        }
    }
}

#[test]
fn headless_draws_resizes_and_honors_quit_cancellation() {
    let results = Rc::new(RefCell::new(Results::default()));
    let stage_results = results.clone();
    let mut conf = Conf {
        window_width: 16,
        window_height: 8,
        ..Default::default()
    };
    conf.platform.linux_backend = LinuxBackend::Headless;
    conf.platform.blocking_event_loop = true;
    miniquad::start(conf, move || {
        Box::new(Stage {
            ctx: window::new_rendering_backend(),
            results: stage_results,
        })
    });
    let mut results = results.borrow_mut();
    for worker in results.workers.drain(..) {
        worker.join().unwrap();
    }
    assert_eq!(results.frames, 3);
    assert_eq!(results.resizes, 1);
    assert_eq!(results.quit_requests, 2);
}
