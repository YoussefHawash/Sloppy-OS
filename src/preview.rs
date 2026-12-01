//! Headless preview on the PC: runs the whole app with Slint's software renderer in
//! memory (no framebuffer, touchscreen or tablet) and saves PNGs, driven by a script:
//!
//!   assistant preview OUT_DIR open:t3 wait:2500 shot:t3 tap:120,200 wait:1500 shot:thread
//!
//! Steps: `open:<page>` · `wait:<ms>` · `tap:<x>,<y>` · `drag:<x1>,<y1>,<x2>,<y2>` ·
//! `shot:<name>` (OUT_DIR/<name>.png, 1920×1200 = what the panel shows at 2×) ·
//! `set:<global>.<prop>=<text>` is not supported; drive the UI with taps instead.
//! Coordinates are logical UI pixels (960×600), the same as `assistant tap`.

use crate::platform::power::ScreenPower;
use crate::{AppState, AppWindow};
use slint::platform::software_renderer::{MinimalSoftwareWindow, RepaintBufferType};
use slint::platform::{EventLoopProxy, Platform, PointerEventButton, WindowAdapter, WindowEvent};
use slint::{ComponentHandle, EventLoopError, LogicalPosition, PhysicalSize, PlatformError, Rgb8Pixel};
use std::collections::VecDeque;
use std::rc::Rc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

type Job = Box<dyn FnOnce() + Send>;

#[derive(Default)]
struct Shared {
    jobs: Mutex<VecDeque<Job>>,
    quit: AtomicBool,
}

struct Proxy(Arc<Shared>);

impl EventLoopProxy for Proxy {
    fn quit_event_loop(&self) -> Result<(), EventLoopError> {
        self.0.quit.store(true, Ordering::SeqCst);
        Ok(())
    }
    fn invoke_from_event_loop(&self, job: Job) -> Result<(), EventLoopError> {
        self.0.jobs.lock().unwrap().push_back(job);
        Ok(())
    }
}

enum Step {
    Open(String),
    Wait(u64),
    Tap(f32, f32),
    Drag(f32, f32, f32, f32),
    Shot(String),
}

fn parse(s: &str) -> Option<Step> {
    let (k, v) = s.split_once(':')?;
    let nums = || v.split(',').map(|n| n.trim().parse::<f32>().ok()).collect::<Option<Vec<_>>>();
    Some(match k {
        "open" => Step::Open(v.into()),
        "wait" => Step::Wait(v.parse().ok()?),
        "tap" => match nums()?.as_slice() {
            [x, y] => Step::Tap(*x, *y),
            _ => return None,
        },
        "drag" => match nums()?.as_slice() {
            [a, b, c, d] => Step::Drag(*a, *b, *c, *d),
            _ => return None,
        },
        "shot" => Step::Shot(v.into()),
        _ => return None,
    })
}

struct Headless {
    window: Rc<MinimalSoftwareWindow>,
    shared: Arc<Shared>,
    size: PhysicalSize,
    out: std::path::PathBuf,
    steps: std::cell::RefCell<VecDeque<Step>>,
    ui: std::cell::RefCell<Option<slint::Weak<AppWindow>>>,
}

impl Headless {
    fn pointer(&self, ev: WindowEvent) {
        self.window.dispatch_event(ev);
    }
    fn tap(&self, x: f32, y: f32) {
        let p = LogicalPosition::new(x, y);
        self.pointer(WindowEvent::PointerMoved { position: p });
        self.pointer(WindowEvent::PointerPressed { position: p, button: PointerEventButton::Left });
        self.pointer(WindowEvent::PointerReleased { position: p, button: PointerEventButton::Left });
        self.pointer(WindowEvent::PointerExited);
    }
}

impl Platform for Headless {
    fn create_window_adapter(&self) -> Result<Rc<dyn WindowAdapter>, PlatformError> {
        Ok(self.window.clone())
    }
    fn new_event_loop_proxy(&self) -> Option<Box<dyn EventLoopProxy>> {
        Some(Box::new(Proxy(self.shared.clone())))
    }
    fn run_event_loop(&self) -> Result<(), PlatformError> {
        let (w, h) = (self.size.width as usize, self.size.height as usize);
        let mut buf = vec![Rgb8Pixel::default(); w * h];
        self.window.set_size(self.size);
        // PREVIEW_ROTATE=1: render turned 90° like the tablet panel (portrait
        // framebuffer), to measure the real cost. Screenshots come out garbled.
        let rotate = std::env::var_os("PREVIEW_ROTATE").is_some();
        let stride = if rotate { h } else { w };
        let mut rotation_set = false;
        let mut wait_until = Instant::now();
        loop {
            slint::platform::update_timers_and_animations();
            let jobs: Vec<Job> = self.shared.jobs.lock().unwrap().drain(..).collect();
            for job in jobs {
                job();
            }
            if self.shared.quit.load(Ordering::SeqCst) {
                return Ok(());
            }
            crate::platform::overlay::run_hook();
            if crate::platform::overlay::take_full() {
                self.window.request_redraw();
            }
            if crate::platform::overlay::dirty() {
                self.window.request_redraw();
            }
            let rot = if rotate { 1 } else { 0 };
            self.window.draw_if_needed(|r| {
                if rotate && !rotation_set {
                    r.set_rendering_rotation(slint::platform::software_renderer::RenderingRotation::Rotate90);
                    rotation_set = true;
                }
                let t = Instant::now();
                let region = r.render(&mut buf, stride);
                let o = crate::platform::overlay::compose(&mut buf, stride, w * h / stride, rot, crate::platform::overlay::touches(&region.iter().map(|(o, s)| (o.x as usize, o.y as usize, s.width as usize, s.height as usize)).collect::<Vec<_>>(), stride, w * h / stride, rot));
                if std::env::var_os("PREVIEW_REGIONS").is_some() {
                    if let Some(o) = o {
                        eprintln!("overlay {}x{}", o.2, o.3);
                    }
                    let px: u64 = region.iter().map(|(_, s)| s.width as u64 * s.height as u64).sum();
                    let rects: Vec<String> = region.iter().map(|(o, s)| format!("{}x{}@{},{}", s.width, s.height, o.x, o.y)).collect();
                    eprintln!("frame {:.1} ms {} kpx {}", t.elapsed().as_secs_f64() * 1000.0, px / 1000, rects.join(" "));
                }
            });
            if Instant::now() >= wait_until {
                let step = self.steps.borrow_mut().pop_front();
                match step {
                    None => return Ok(()),
                    Some(Step::Wait(ms)) => wait_until = Instant::now() + Duration::from_millis(ms),
                    Some(Step::Open(page)) => {
                        if let Some(ui) = self.ui.borrow().as_ref().and_then(|u| u.upgrade()) {
                            ui.global::<AppState>().invoke_open(page.into());
                        }
                        wait_until = Instant::now() + Duration::from_millis(300);
                    }
                    Some(Step::Tap(x, y)) => {
                        self.tap(x, y);
                        wait_until = Instant::now() + Duration::from_millis(250);
                    }
                    Some(Step::Drag(x1, y1, x2, y2)) => {
                        let (a, b) = (LogicalPosition::new(x1, y1), LogicalPosition::new(x2, y2));
                        self.pointer(WindowEvent::PointerMoved { position: a });
                        self.pointer(WindowEvent::PointerPressed { position: a, button: PointerEventButton::Left });
                        for i in 1..=12 {
                            let t = i as f32 / 12.0;
                            let p = LogicalPosition::new(x1 + (x2 - x1) * t, y1 + (y2 - y1) * t);
                            self.pointer(WindowEvent::PointerMoved { position: p });
                            slint::platform::update_timers_and_animations();
                            crate::platform::overlay::run_hook();
                            if crate::platform::overlay::dirty() {
                                self.window.request_redraw();
                            }
                            self.window.draw_if_needed(|r| {
                                let t = Instant::now();
                                let region = r.render(&mut buf, stride);
                                let o = crate::platform::overlay::compose(&mut buf, stride, w * h / stride, rot, crate::platform::overlay::touches(&region.iter().map(|(o, s)| (o.x as usize, o.y as usize, s.width as usize, s.height as usize)).collect::<Vec<_>>(), stride, w * h / stride, rot));
                                if std::env::var_os("PREVIEW_REGIONS").is_some() {
                                    if let Some(o) = o {
                                        eprintln!("overlay {}x{}", o.2, o.3);
                                    }
                                    let px: u64 = region.iter().map(|(_, s)| s.width as u64 * s.height as u64).sum();
                                    let rects: Vec<String> = region.iter().map(|(o, s)| format!("{}x{}@{},{}", s.width, s.height, o.x, o.y)).collect();
                                    eprintln!("drag frame {:.1} ms {} kpx {}", t.elapsed().as_secs_f64() * 1000.0, px / 1000, rects.join(" "));
                                }
                            });
                        }
                        self.pointer(WindowEvent::PointerReleased { position: b, button: PointerEventButton::Left });
                        self.pointer(WindowEvent::PointerExited);
                        wait_until = Instant::now() + Duration::from_millis(250);
                    }
                    Some(Step::Shot(name)) => {
                        self.window.request_redraw();
                        self.window.draw_if_needed(|r| {
                            r.render(&mut buf, stride);
                            crate::platform::overlay::compose(&mut buf, stride, w * h / stride, rot, true);
                        });
                        let raw: Vec<u8> = buf.iter().flat_map(|p| [p.r, p.g, p.b]).collect();
                        let path = self.out.join(format!("{name}.png"));
                        match image::RgbImage::from_raw(w as u32, h as u32, raw).map(|i| i.save(&path)) {
                            Some(Ok(())) => println!("{}", path.display()),
                            _ => eprintln!("could not save {}", path.display()),
                        }
                    }
                }
            }
            std::thread::sleep(Duration::from_millis(8));
        }
    }
}

pub fn run(args: &[String]) {
    let Some(out) = args.first() else {
        eprintln!("usage: assistant preview OUT_DIR open:<page> wait:<ms> tap:<x>,<y> drag:<x1>,<y1>,<x2>,<y2> shot:<name> …");
        std::process::exit(2);
    };
    let steps: VecDeque<Step> = args[1..]
        .iter()
        .map(|s| {
            parse(s).unwrap_or_else(|| {
                eprintln!("bad step: {s}");
                std::process::exit(2)
            })
        })
        .collect();
    let out = std::path::PathBuf::from(out);
    let _ = std::fs::create_dir_all(&out);

    let window = MinimalSoftwareWindow::new(RepaintBufferType::ReusedBuffer);
    window.dispatch_event(WindowEvent::ScaleFactorChanged { scale_factor: crate::SCALE });
    let size = PhysicalSize::new((960.0 * crate::SCALE) as u32, (600.0 * crate::SCALE) as u32);
    window.set_size(size);
    let platform = Rc::new(Headless {
        window,
        shared: Arc::new(Shared::default()),
        size,
        out,
        steps: std::cell::RefCell::new(steps),
        ui: std::cell::RefCell::new(None),
    });

    struct Wrap(Rc<Headless>);
    impl Platform for Wrap {
        fn create_window_adapter(&self) -> Result<Rc<dyn WindowAdapter>, PlatformError> {
            self.0.create_window_adapter()
        }
        fn new_event_loop_proxy(&self) -> Option<Box<dyn EventLoopProxy>> {
            self.0.new_event_loop_proxy()
        }
        fn run_event_loop(&self) -> Result<(), PlatformError> {
            self.0.run_event_loop()
        }
    }
    slint::platform::set_platform(Box::new(Wrap(platform.clone()))).expect("platform already set");

    // Never touch real settings or the backlight from a preview.
    let screen = Rc::new(ScreenPower::new(None));
    let ui = AppWindow::new().expect("create UI");
    *platform.ui.borrow_mut() = Some(ui.as_weak());
    ui.global::<AppState>().set_wallpaper(crate::decode_jpeg(include_bytes!("../assets/wallpapers/home.jpg")));
    crate::modules::init(&ui, &screen, crate::settings::Settings::default());
    ui.run().expect("event loop");
}
