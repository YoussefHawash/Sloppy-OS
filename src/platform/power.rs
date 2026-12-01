//! Screen power: backlight, idle timeout, hardware buttons (touch never wakes).
//!
//! The backlight is ~430 mA at the default level, by far the biggest drain, so the
//! screen turns off after an idle timeout. While it is off, modules are told to stop
//! polling and the event loop stops rendering.

use std::cell::{Cell, RefCell};
use std::fs::File;
use std::io::{self, Read};
use std::os::fd::{AsRawFd, RawFd};
use std::os::unix::fs::OpenOptionsExt;
use std::path::PathBuf;
use std::time::{Duration, Instant};

pub struct ScreenPower {
    /// Backlight writes go through the panel's DSI link and can take a while, so
    /// they happen on a background thread that always applies the latest value.
    writer: Option<std::sync::mpsc::Sender<u32>>,
    max: u32,
    /// Level used while the screen is on (0..=max).
    level: Cell<u32>,
    on: Cell<bool>,
    last_activity: Cell<Instant>,
    timeout: Cell<Option<Duration>>,
    on_change: RefCell<Vec<Box<dyn Fn(bool)>>>,
    on_power_menu: RefCell<Option<Box<dyn Fn()>>>,
    on_button: RefCell<Vec<Box<dyn Fn(Button)>>>,
}

fn spawn_writer(path: PathBuf) -> std::sync::mpsc::Sender<u32> {
    let (tx, rx) = std::sync::mpsc::channel::<u32>();
    std::thread::spawn(move || {
        let mut warned = false;
        let mut last = None;
        while let Ok(mut v) = rx.recv() {
            // Skip intermediate values that piled up while the last write ran.
            while let Ok(newer) = rx.try_recv() {
                v = newer;
            }
            if last == Some(v) {
                continue;
            }
            match std::fs::write(&path, v.to_string()) {
                Ok(()) => last = Some(v),
                Err(e) if !warned => {
                    warned = true;
                    eprintln!("backlight: cannot write {}: {e} (udev rule installed?)", path.display());
                }
                Err(_) => {}
            }
        }
    });
    tx
}

fn read_u32(p: &std::path::Path) -> Option<u32> {
    std::fs::read_to_string(p).ok()?.trim().parse().ok()
}

impl ScreenPower {
    pub fn new(timeout: Option<Duration>) -> Self {
        let dir = std::fs::read_dir("/sys/class/backlight").ok().and_then(|mut d| d.next()).and_then(|e| e.ok());
        let (path, max, cur) = match dir {
            Some(e) => {
                let p = e.path();
                let max = read_u32(&p.join("max_brightness")).unwrap_or(255);
                let cur = read_u32(&p.join("brightness")).unwrap_or(max / 2);
                (Some(p.join("brightness")), max, cur)
            }
            None => (None, 255, 160),
        };
        let me = Self {
            writer: path.map(spawn_writer),
            max,
            level: Cell::new(if cur == 0 { max * 5 / 8 } else { cur }),
            on: Cell::new(true),
            last_activity: Cell::new(Instant::now()),
            timeout: Cell::new(timeout),
            on_change: RefCell::new(Vec::new()),
            on_power_menu: RefCell::new(None),
            on_button: RefCell::new(Vec::new()),
        };
        // The previous run (or the power button) may have left the backlight at 0.
        me.write(me.level.get());
        me
    }

    fn write(&self, value: u32) {
        if let Some(w) = &self.writer {
            let _ = w.send(value);
        }
    }

    pub fn is_on(&self) -> bool {
        self.on.get()
    }

    pub fn set_on(&self, on: bool) {
        self.last_activity.set(Instant::now());
        if on == self.on.get() {
            return;
        }
        self.on.set(on);
        // Turning off, the event loop fades the picture out first and then calls
        // `backlight_off`.
        if on {
            self.write(self.level.get().max(1));
        }
        eprintln!("screen {}", if on { "on" } else { "off" });
        for f in self.on_change.borrow().iter() {
            f(on);
        }
    }

    /// Called by the event loop once the picture has faded to black.
    pub fn backlight_off(&self) {
        if !self.on.get() {
            self.write(0);
        }
    }

    /// Brightness as 0..1.
    pub fn brightness(&self) -> f32 {
        self.level.get() as f32 / self.max as f32
    }

    pub fn set_brightness(&self, v: f32) {
        // Never fully dark while "on": that looks like a dead screen.
        let level = ((v.clamp(0.0, 1.0) * self.max as f32).round() as u32).max(self.max / 25).max(1);
        self.level.set(level);
        if self.on.get() {
            self.write(level);
        }
    }

    pub fn set_timeout(&self, t: Option<Duration>) {
        self.timeout.set(t);
        self.last_activity.set(Instant::now());
    }

    pub fn on_change(&self, f: impl Fn(bool) + 'static) {
        self.on_change.borrow_mut().push(Box::new(f));
    }
    /// Home / volume buttons. Home also wakes the screen; volume doesn't.
    pub fn on_button(&self, f: impl Fn(Button) + 'static) {
        self.on_button.borrow_mut().push(Box::new(f));
    }

    pub fn button(&self, b: Button) {
        match b {
            Button::Home => self.set_on(true),
            _ if self.on.get() => self.poke(),
            _ => {}
        }
        for f in self.on_button.borrow().iter() {
            f(b);
        }
    }

    pub fn on_power_menu(&self, f: impl Fn() + 'static) {
        *self.on_power_menu.borrow_mut() = Some(Box::new(f));
    }

    /// A touch happened. Returns true if the screen is off: touches never wake it
    /// (only Home or Power do) and must not reach the UI.
    pub fn touch(&self) -> bool {
        if !self.on.get() {
            return true;
        }
        self.last_activity.set(Instant::now());
        false
    }

    /// Keeps the screen on, e.g. while the user is reading terminal output.
    pub fn poke(&self) {
        self.last_activity.set(Instant::now());
    }

    pub fn short_press(&self) {
        self.set_on(!self.on.get());
    }

    pub fn long_press(&self) {
        self.set_on(true);
        if let Some(f) = self.on_power_menu.borrow().as_ref() {
            f();
        }
    }

    /// Time until the idle timeout fires, for the event loop's poll timeout.
    pub fn until_timeout(&self) -> Option<Duration> {
        let t = self.timeout.get()?;
        self.on.get().then(|| t.saturating_sub(self.last_activity.get().elapsed()))
    }

    pub fn tick(&self) {
        if let Some(t) = self.timeout.get() {
            if self.on.get() && self.last_activity.get().elapsed() >= t {
                self.set_on(false);
            }
        }
    }
}

/// Hardware buttons other than power, delivered to modules.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Button {
    Home,
    VolumeUp,
    VolumeDown,
}

/// Reads the tablet's buttons from the gpio-keys input device: Power, Home,
/// Volume Up and Volume Down.
pub struct PowerKey {
    file: File,
    pressed_at: Option<Instant>,
    long_fired: bool,
    /// Volume key being held and when it repeats next.
    vol_held: Option<(Button, Instant)>,
}

pub const LONG_PRESS: Duration = Duration::from_millis(1200);
const REPEAT_DELAY: Duration = Duration::from_millis(450);
const REPEAT_EVERY: Duration = Duration::from_millis(160);

pub enum PowerEvent {
    Short,
    Long,
    Button(Button),
}

impl PowerKey {
    pub fn find() -> Option<Self> {
        let devices = std::fs::read_to_string("/proc/bus/input/devices").ok()?;
        for block in devices.split("\n\n") {
            let name = block.lines().find_map(|l| l.strip_prefix("N: Name="))?;
            let handlers = block.lines().find_map(|l| l.strip_prefix("H: Handlers="))?;
            if !(name.contains("gpio-keys") || name.to_lowercase().contains("power")) {
                continue;
            }
            let ev = handlers.split_whitespace().find(|h| h.starts_with("event"))?;
            let path = format!("/dev/input/{ev}");
            match File::options().read(true).custom_flags(libc::O_NONBLOCK).open(&path) {
                Ok(file) => {
                    eprintln!("buttons: {path} ({name})");
                    return Some(Self { file, pressed_at: None, long_fired: false, vol_held: None });
                }
                Err(e) => eprintln!("buttons: cannot open {path}: {e}"),
            }
        }
        None
    }

    pub fn fd(&self) -> RawFd {
        self.file.as_raw_fd()
    }

    /// Time until the next timed event (long power press, volume repeat).
    pub fn until_long(&self) -> Option<Duration> {
        let long = self
            .pressed_at
            .filter(|_| !self.long_fired)
            .map(|at| LONG_PRESS.saturating_sub(at.elapsed()));
        let repeat = self.vol_held.map(|(_, next)| next.saturating_duration_since(Instant::now()));
        match (long, repeat) {
            (Some(a), Some(b)) => Some(a.min(b)),
            (a, b) => a.or(b),
        }
    }

    pub fn check_long(&mut self) -> Option<PowerEvent> {
        if let Some((b, next)) = self.vol_held {
            if Instant::now() >= next {
                self.vol_held = Some((b, Instant::now() + REPEAT_EVERY));
                return Some(PowerEvent::Button(b));
            }
        }
        let at = self.pressed_at?;
        if !self.long_fired && at.elapsed() >= LONG_PRESS {
            self.long_fired = true;
            return Some(PowerEvent::Long);
        }
        None
    }

    pub fn read_events(&mut self) -> Vec<PowerEvent> {
        const EV_KEY: u16 = 1;
        const KEY_VOLUMEDOWN: u16 = 114;
        const KEY_VOLUMEUP: u16 = 115;
        const KEY_POWER: u16 = 116;
        const KEY_HOMEPAGE: u16 = 172;
        let mut out = Vec::new();
        let mut buf = [0u8; 24 * 16];
        loop {
            let n = match self.file.read(&mut buf) {
                Ok(0) => break,
                Ok(n) => n,
                Err(e) if e.kind() == io::ErrorKind::WouldBlock => break,
                Err(_) => break,
            };
            for ev in buf[..n].chunks_exact(24) {
                let ty = u16::from_ne_bytes([ev[16], ev[17]]);
                let code = u16::from_ne_bytes([ev[18], ev[19]]);
                let value = i32::from_ne_bytes([ev[20], ev[21], ev[22], ev[23]]);
                if ty != EV_KEY {
                    continue;
                }
                match (code, value) {
                    (KEY_POWER, 1) => {
                        self.pressed_at = Some(Instant::now());
                        self.long_fired = false;
                    }
                    (KEY_POWER, 0) => {
                        if let Some(at) = self.pressed_at.take() {
                            if !self.long_fired && at.elapsed() < LONG_PRESS {
                                out.push(PowerEvent::Short);
                            }
                        }
                    }
                    (KEY_HOMEPAGE, 1) => out.push(PowerEvent::Button(Button::Home)),
                    (KEY_VOLUMEUP | KEY_VOLUMEDOWN, 1) => {
                        let b = if code == KEY_VOLUMEUP { Button::VolumeUp } else { Button::VolumeDown };
                        self.vol_held = Some((b, Instant::now() + REPEAT_DELAY));
                        out.push(PowerEvent::Button(b));
                    }
                    (KEY_VOLUMEUP | KEY_VOLUMEDOWN, 0) => self.vol_held = None,
                    _ => {} // kernel autorepeat (2) and other keys
                }
            }
        }
        out
    }
}
