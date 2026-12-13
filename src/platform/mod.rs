//! A Slint platform that renders to /dev/fb0 and takes input from an evdev
//! touchscreen and the power key. No X11, Wayland, DRM or GPU needed.
//!
//! Slint always draws the UI upright; `rotate` turns the changed rectangles into
//! the portrait panel's orientation (Slint's own rotation reads images down columns,
//! which made image-heavy frames 7–12× slower).

pub mod accel;
pub mod cpu_speed;
pub mod fb;
pub mod overlay;
pub mod power;
pub mod rotate;
pub mod touch;

use fb::{FbPixel, Framebuffer};
use power::{PowerEvent, PowerKey, ScreenPower};
use slint::platform::software_renderer::{MinimalSoftwareWindow, RepaintBufferType};
use slint::platform::{EventLoopProxy, Platform, PointerEventButton, WindowAdapter, WindowEvent};
use slint::{EventLoopError, LogicalPosition, PhysicalSize, PlatformError};
use std::cell::RefCell;
use std::collections::VecDeque;
use std::rc::Rc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};
use touch::{Touch, TouchScreen};

/// Clockwise quarter turns of the UI relative to the panel's native portrait
/// orientation. Same numbering as fbcon (`/etc/default/gtaxllte-console`):
/// 0 portrait, 1 landscape (Home right), 2 upside down, 3 landscape (Home left).
#[derive(Clone, Copy, PartialEq, Debug)]
pub struct Rotation(pub u8);

impl Rotation {
    pub fn parse(s: &str) -> Option<Self> {
        match s.trim() {
            "0" => Some(Self(0)),
            "1" | "90" => Some(Self(1)),
            "2" | "180" => Some(Self(2)),
            "3" | "270" => Some(Self(3)),
            _ => None,
        }
    }
    pub fn landscape(self) -> bool {
        self.0 % 2 == 1
    }
}

type Job = Box<dyn FnOnce() + Send>;

/// Set when the next frame is a page switch: it is faded in from the previous frame
/// instead of replacing it at once.
static TRANSITION: AtomicBool = AtomicBool::new(false);

/// Animate the next redraw (call right before changing the page).
pub fn request_transition() {
    TRANSITION.store(true, Ordering::Relaxed);
}

/// Length of the page crossfade. Kept short: it starts once the new page is drawn,
/// and every tap that opens a page waits for it to finish.
const PAGE_FADE: Duration = Duration::from_millis(100);
/// Fading the picture out when the screen turns off, and back in when it turns on.
const SCREEN_FADE: Duration = Duration::from_millis(220);

/// A crossfade in progress: from the frame kept in `previous` to the current frame,
/// or (`out`) from the current frame to `previous`, which is then black.
struct Fade {
    started: Instant,
    frames: u32,
    out: bool,
    len: Duration,
}

struct Shared {
    jobs: Mutex<VecDeque<Job>>,
    quit: AtomicBool,
    /// eventfd that wakes the poll() in the event loop.
    wake_fd: i32,
}

impl Shared {
    fn wake(&self) {
        let one: u64 = 1;
        unsafe { libc::write(self.wake_fd, (&one as *const u64).cast(), 8) };
    }
}

struct Proxy(Arc<Shared>);

impl EventLoopProxy for Proxy {
    fn quit_event_loop(&self) -> Result<(), EventLoopError> {
        self.0.quit.store(true, Ordering::SeqCst);
        self.0.wake();
        Ok(())
    }
    fn invoke_from_event_loop(&self, job: Job) -> Result<(), EventLoopError> {
        self.0.jobs.lock().unwrap().push_back(job);
        self.0.wake();
        Ok(())
    }
}

pub struct FbPlatform {
    window: Rc<MinimalSoftwareWindow>,
    fb: Framebuffer,
    touch: Option<RefCell<TouchScreen>>,
    power_key: Option<RefCell<PowerKey>>,
    screen: Rc<ScreenPower>,
    scale: f32,
    shared: Arc<Shared>,
    rotation: std::cell::Cell<Rotation>,
    /// Follows the accelerometer between the two landscape orientations.
    autorotate: Option<accel::AutoRotate>,
    /// A touch that woke the screen: swallow it until the finger lifts.
    swallowing: std::cell::Cell<bool>,
}

impl FbPlatform {
    pub fn new(
        fb: Framebuffer,
        touch: Option<TouchScreen>,
        power_key: Option<PowerKey>,
        screen: Rc<ScreenPower>,
        scale: f32,
        rotation: Rotation,
    ) -> Self {
        let window = MinimalSoftwareWindow::new(RepaintBufferType::ReusedBuffer);
        // Scale first, then size: set_size keeps the logical size across scale changes.
        window.dispatch_event(WindowEvent::ScaleFactorChanged { scale_factor: scale });
        window.set_size(Self::window_size(&fb, rotation));
        let wake_fd = unsafe { libc::eventfd(0, libc::EFD_NONBLOCK | libc::EFD_CLOEXEC) };
        assert!(wake_fd >= 0, "eventfd failed");
        let shared = Arc::new(Shared { jobs: Mutex::new(VecDeque::new()), quit: AtomicBool::new(false), wake_fd });
        // DECK_AUTOROTATE=0 pins the start-up rotation; portrait never auto-rotates.
        let autorotate = (rotation.landscape() && std::env::var("DECK_AUTOROTATE").map_or(true, |v| v != "0"))
            .then(|| {
                let shared = shared.clone();
                accel::AutoRotate::start(rotation, move || shared.wake())
            })
            .flatten();
        Self {
            window,
            fb,
            touch: touch.map(RefCell::new),
            power_key: power_key.map(RefCell::new),
            screen,
            scale,
            rotation: std::cell::Cell::new(rotation),
            autorotate,
            swallowing: std::cell::Cell::new(false),
            shared,
        }
    }

    /// The window is the rotated panel: landscape swaps width and height.
    fn window_size(fb: &Framebuffer, rotation: Rotation) -> PhysicalSize {
        let (w, h) = (fb.width as u32, fb.height as u32);
        if rotation.landscape() { PhysicalSize::new(h, w) } else { PhysicalSize::new(w, h) }
    }

    fn dispatch_touch(&self, t: Touch) {
        if let Touch::Down(..) = t {
            if self.screen.touch() {
                self.swallowing.set(true);
            }
        } else {
            self.screen.poke();
        }
        if self.swallowing.get() {
            if let Touch::Up(..) = t {
                self.swallowing.set(false);
            }
            return;
        }
        // Panel coordinates -> UI coordinates (inverse of the clockwise rotation).
        let (pw, ph) = ((self.fb.width - 1) as f32, (self.fb.height - 1) as f32);
        let rot = self.rotation.get().0;
        let pos = |px: f32, py: f32| {
            let (x, y) = match rot {
                1 => (py, pw - px),
                2 => (pw - px, ph - py),
                3 => (ph - py, px),
                _ => (px, py),
            };
            LogicalPosition::new(x / self.scale, y / self.scale)
        };
        let w = &self.window;
        match t {
            Touch::Down(x, y) => {
                w.dispatch_event(WindowEvent::PointerMoved { position: pos(x, y) });
                w.dispatch_event(WindowEvent::PointerPressed { position: pos(x, y), button: PointerEventButton::Left });
            }
            Touch::Pinch(x, y, span) => {
                let center = pos(x, y);
                touch::pinch(center.x, center.y, span / self.scale);
            }
            Touch::PinchEnd => touch::pinch(0., 0., 0.),
            Touch::Move(x, y) => w.dispatch_event(WindowEvent::PointerMoved { position: pos(x, y) }),
            Touch::Up(x, y) => {
                w.dispatch_event(WindowEvent::PointerReleased { position: pos(x, y), button: PointerEventButton::Left });
                // Fingers don't hover: leave the window so nothing stays highlighted.
                w.dispatch_event(WindowEvent::PointerExited);
            }
        }
    }

    fn handle_power(&self, ev: PowerEvent) {
        match ev {
            PowerEvent::Short => self.screen.short_press(),
            PowerEvent::Long => self.screen.long_press(),
            PowerEvent::Button(b) => self.screen.button(b),
        }
    }
}

impl Platform for FbPlatform {
    fn create_window_adapter(&self) -> Result<Rc<dyn WindowAdapter>, PlatformError> {
        Ok(self.window.clone())
    }

    fn new_event_loop_proxy(&self) -> Option<Box<dyn EventLoopProxy>> {
        Some(Box::new(Proxy(self.shared.clone())))
    }

    fn run_event_loop(&self) -> Result<(), PlatformError> {
        // What the panel shows (portrait), in RAM.
        let (w, h) = (self.fb.width, self.fb.height);
        let mut shadow = vec![FbPixel::default(); w * h];
        // Slint draws into `upright` (the window's own orientation); the changed
        // rectangles are then turned into `shadow`.
        let size = Self::window_size(&self.fb, self.rotation.get());
        let (uw, uh) = (size.width as usize, size.height as usize);
        let mut upright = vec![FbPixel::default(); uw * uh];
        // The frame shown before a page switch (allocated on the first switch).
        let mut previous: Vec<FbPixel> = Vec::new();
        let mut fade: Option<Fade> = None;
        // Components may have resized the window to their preferred size; force the panel size.
        let rotation = self.rotation.get();
        self.window.set_size(Self::window_size(&self.fb, rotation));
        eprintln!(
            "display: rotation {} ({}), autorotate {}",
            rotation.0,
            if rotation.landscape() { "landscape" } else { "portrait" },
            if self.autorotate.is_some() { "on" } else { "off" }
        );
        accel::publish(rotation);
        cpu_speed::screen(true);
        // The whole upright frame must be turned into `shadow` again: the rotation
        // changed, or the overlay (which only lives in `shadow`) went away or moved.
        let mut copy_all = true;
        // Other programs (the console keyboard while it shuts down, kernel messages)
        // may scribble on the framebuffer; partial redraws would never fix that, so
        // periodically copy the whole frame. Often at first, then once a minute.
        let started = Instant::now();
        let mut next_full_flush = started + Duration::from_secs(2);
        let mut drawn = false;
        let mut was_on = true;
        // DECK_PERF=1: log frame statistics every 2 s (frames, avg/max render+copy ms, pixels).
        let perf = std::env::var_os("DECK_PERF").is_some();
        let (mut n_frames, mut total_ms, mut max_ms, mut px_total, mut render_total) = (0u32, 0f64, 0f64, 0u64, 0f64);
        let mut perf_since = Instant::now();
        // DECK_PERF input/loop accounting: finger moves read and handed to Slint, time
        // spent on them and on queued jobs, and time not waiting in poll().
        let (mut moves_in, mut moves_sent) = (0u32, 0u32);
        let (mut input_time, mut jobs_time, mut busy) = (Duration::ZERO, Duration::ZERO, Duration::ZERO);
        let mut iter_start = Instant::now();

        let touch_fd = self.touch.as_ref().map(|t| t.borrow().fd());
        let key_fd = self.power_key.as_ref().map(|k| k.borrow().fd());

        loop {
            slint::platform::update_timers_and_animations();

            let jobs: Vec<Job> = self.shared.jobs.lock().unwrap().drain(..).collect();
            let tj = Instant::now();
            for job in jobs {
                job();
            }
            jobs_time += tj.elapsed();
            if self.shared.quit.load(Ordering::SeqCst) {
                return Ok(());
            }

            if let Some(k) = &self.power_key {
                let ev = k.borrow_mut().check_long();
                if let Some(ev) = ev {
                    self.handle_power(ev);
                }
            }
            self.screen.tick();
            let on = self.screen.is_on();
            if on != was_on {
                if drawn {
                    // Off: fade the picture to black, then the backlight goes off.
                    // On: the panel still shows that black; fade the picture in from it.
                    previous.resize(shadow.len(), FbPixel::default());
                    previous.fill(FbPixel::default());
                    fade = Some(Fade { started: Instant::now(), frames: 0, out: !on, len: SCREEN_FADE });
                } else if !on {
                    self.screen.backlight_off();
                }
                if on {
                    // Copy everything once the fade is done, in case anything drew meanwhile.
                    next_full_flush = Instant::now();
                }
                cpu_speed::screen(on);
            }
            was_on = on;
            if !on {
                TRANSITION.store(false, Ordering::Relaxed);
            }
            let fading_out = fade.as_ref().is_some_and(|f| f.out);

            // Turned over (Home left <-> Home right): same window size and the same
            // upright frame, so nothing is re-rendered, it is only turned the other way.
            if let Some(a) = &self.autorotate {
                a.set_active(on);
            }
            if on && fade.is_none() {
                let turned = self.autorotate.as_ref().and_then(|a| a.take());
                if let Some(r) = turned.filter(|r| r.landscape() == self.rotation.get().landscape()) {
                    eprintln!("display: rotated to {}", r.0);
                    self.rotation.set(r);
                    accel::publish(r);
                    copy_all = true;
                    request_transition();
                    self.window.request_redraw();
                }
            }

            // While the screen is off nothing is rendered (only the fade out runs);
            // dirty regions accumulate and are drawn when it comes back on.
            if on || fading_out {
                // A page switch: keep the current frame to fade from, render the new
                // page off screen, then blend the two over the next few frames.
                if TRANSITION.swap(false, Ordering::Relaxed) && drawn {
                    if fade.is_none() {
                        previous.resize(shadow.len(), FbPixel::default());
                        previous.copy_from_slice(&shadow);
                    }
                    fade = Some(Fade { started: Instant::now(), frames: 0, out: false, len: PAGE_FADE });
                }
                let fading = fade.is_some();
                let t0 = Instant::now();
                let mut pixels = 0u64;
                let mut render_ms = 0f64;
                // A module's overlay (see overlay.rs): let it update, redraw if it changed.
                overlay::run_hook();
                if overlay::take_full() {
                    // Slint's upright frame is intact under the overlay: turning it
                    // again restores what the overlay covered.
                    copy_all = true;
                    self.window.request_redraw();
                }
                if overlay::dirty() || copy_all {
                    self.window.request_redraw();
                }
                let did_draw = on && self.window.draw_if_needed(|renderer| {
                    let first = !drawn;
                    if first {
                        renderer.set_repaint_buffer_type(RepaintBufferType::NewBuffer);
                    }
                    let tr = Instant::now();
                    let region = renderer.render(&mut upright, uw);
                    render_ms = tr.elapsed().as_secs_f64() * 1000.0;
                    if first {
                        renderer.set_repaint_buffer_type(RepaintBufferType::ReusedBuffer);
                    }
                    drawn = true;
                    let full = std::mem::take(&mut copy_all) || first;
                    let changed: Vec<rotate::Rect> = if full {
                        vec![(0, 0, uw, uh)]
                    } else {
                        region.iter().map(|(o, s)| (o.x as usize, o.y as usize, s.width as usize, s.height as usize)).collect()
                    };
                    let rot = self.rotation.get().0;
                    for &r in &changed {
                        rotate::copy(FbPixel::words(&upright), uw, uh, FbPixel::words_mut(&mut shadow), rot, r);
                    }
                    let mut rects: Vec<rotate::Rect> = changed.iter().map(|&r| rotate::rect(r, rot, uw, uh)).collect();
                    let force = full || overlay::touches(&rects, w, h, rot);
                    if let Some(r) = overlay::compose(&mut shadow, w, h, rot, force) {
                        rects.push(r);
                    }
                    pixels = rects.iter().map(|r| (r.2 * r.3) as u64).sum();
                    if perf && pixels > 600_000 {
                        let rects: Vec<String> = region.iter().map(|(o, s)| format!("{}x{}@{},{}", s.width, s.height, o.x, o.y)).collect();
                        eprintln!("perf: region {}", rects.join(" "));
                    }
                    if !fading {
                        self.fb.flush(&shadow, rects.iter().copied());
                    }
                });
                if let Some(f) = &mut fade {
                    let now = Instant::now();
                    if f.frames == 0 {
                        // Start the clock once the new page is rendered (that can take 100 ms).
                        f.started = now;
                    }
                    let p = (now - f.started).as_secs_f32() / f.len.as_secs_f32();
                    if p >= 1.0 {
                        if f.out {
                            self.fb.flush(&previous, [(0, 0, w, h)]);
                            self.screen.backlight_off();
                        } else {
                            self.fb.flush(&shadow, [(0, 0, w, h)]);
                        }
                        if perf {
                            eprintln!("perf: crossfade {} frames in {:.0} ms", f.frames + 1, (now - f.started).as_secs_f64() * 1000.0);
                        }
                        fade = None;
                    } else {
                        // Ease out: quick start, gentle landing.
                        let e = ((1.0 - (1.0 - p).powi(3)) * 256.0) as u32;
                        if f.out {
                            self.fb.crossfade(&shadow, &previous, e);
                        } else {
                            self.fb.crossfade(&previous, &shadow, e);
                        }
                        f.frames += 1;
                    }
                }
                if did_draw {
                    let ms = t0.elapsed().as_secs_f64() * 1000.0;
                    n_frames += 1;
                    total_ms += ms;
                    render_total += render_ms;
                    max_ms = max_ms.max(ms);
                    px_total += pixels;
                    if ms > 80.0 {
                        eprintln!("perf: slow frame {ms:.0} ms (render {render_ms:.0} ms, {} kpx)", pixels / 1000);
                    }
                }
                if perf && perf_since.elapsed() >= Duration::from_secs(2) && (n_frames > 0 || moves_in > 0) {
                    let ms = |d: Duration| d.as_secs_f64() * 1000.0;
                    eprintln!(
                        "perf: {n_frames} frames, avg {:.1} ms (render {:.1}), max {max_ms:.1} ms, avg {} kpx; \
                         moves {moves_in} (sent {moves_sent}) {:.0} ms, jobs {:.0} ms, busy {:.0} ms of {:.0}",
                        total_ms / n_frames.max(1) as f64,
                        render_total / n_frames.max(1) as f64,
                        px_total / n_frames.max(1) as u64 / 1000,
                        ms(input_time),
                        ms(jobs_time),
                        ms(busy),
                        ms(perf_since.elapsed()),
                    );
                    (n_frames, total_ms, max_ms, px_total, render_total) = (0, 0.0, 0.0, 0, 0.0);
                    (moves_in, moves_sent, input_time, jobs_time, busy) = (0, 0, Duration::ZERO, Duration::ZERO, Duration::ZERO);
                    perf_since = Instant::now();
                }
                if on && drawn && fade.is_none() && Instant::now() >= next_full_flush {
                    self.fb.flush(&shadow, [(0, 0, w, h)]);
                    let every = if started.elapsed() < Duration::from_secs(30) { 3 } else { 60 };
                    next_full_flush = Instant::now() + Duration::from_secs(every);
                }
            }

            let mut timeout = if fade.is_some() {
                Duration::ZERO
            } else if on && self.window.has_active_animations() {
                Duration::from_millis(16)
            } else {
                slint::platform::duration_until_next_timer_update().unwrap_or(Duration::from_secs(60))
            };
            if on {
                timeout = timeout.min(next_full_flush.saturating_duration_since(Instant::now()));
            }
            if let Some(t) = self.screen.until_timeout() {
                timeout = timeout.min(t + Duration::from_millis(5));
            }
            if let Some(t) = self.power_key.as_ref().and_then(|k| k.borrow().until_long()) {
                timeout = timeout.min(t + Duration::from_millis(5));
            }

            let mut fds = vec![libc::pollfd { fd: self.shared.wake_fd, events: libc::POLLIN, revents: 0 }];
            let touch_idx = touch_fd.map(|fd| {
                fds.push(libc::pollfd { fd, events: libc::POLLIN, revents: 0 });
                fds.len() - 1
            });
            let key_idx = key_fd.map(|fd| {
                fds.push(libc::pollfd { fd, events: libc::POLLIN, revents: 0 });
                fds.len() - 1
            });
            let ms = timeout.as_millis().min(i32::MAX as u128) as i32;
            busy += iter_start.elapsed();
            unsafe { libc::poll(fds.as_mut_ptr(), fds.len() as libc::nfds_t, ms) };
            iter_start = Instant::now();

            if fds[0].revents & libc::POLLIN != 0 {
                let mut v = 0u64;
                unsafe { libc::read(self.shared.wake_fd, (&mut v as *mut u64).cast(), 8) };
            }
            if let (Some(i), Some(touch)) = (touch_idx, &self.touch) {
                if fds[i].revents & libc::POLLIN != 0 {
                    let t0 = Instant::now();
                    let events = touch.borrow_mut().read_events();
                    // The panel reports ~90 positions a second. While a frame is drawn
                    // several pile up; only the newest matters for a drag, and handing
                    // Slint every one of them cost more than the frame itself.
                    for (i, &t) in events.iter().enumerate() {
                        let superseded = matches!(t, Touch::Move(..)) && matches!(events.get(i + 1), Some(Touch::Move(..)));
                        moves_in += matches!(t, Touch::Move(..)) as u32;
                        if superseded {
                            continue;
                        }
                        moves_sent += matches!(t, Touch::Move(..)) as u32;
                        self.dispatch_touch(t);
                    }
                    input_time += t0.elapsed();
                }
            }
            if let (Some(i), Some(key)) = (key_idx, &self.power_key) {
                if fds[i].revents & libc::POLLIN != 0 {
                    let events = key.borrow_mut().read_events();
                    for ev in events {
                        self.handle_power(ev);
                    }
                }
            }
        }
    }
}
