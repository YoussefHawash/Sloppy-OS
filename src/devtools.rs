//! Developer tools for testing on the device without touching it:
//!   assistant tap X Y [hold_ms]        tap at logical UI coordinates (960x600 landscape)
//!   assistant swipe X1 Y1 X2 Y2 [ms]   drag between two points
//!   assistant pinch X Y FROM TO [ms]   two fingers around X,Y spreading from FROM to TO apart
//!   assistant screenshot FILE.png      save the screen as the user sees it (half size)
//!   assistant key home|volup|voldown|power [hold_ms]   press a hardware button
//! Taps are written into the touchscreen's evdev node, so they go through the same
//! path as real fingers.

use std::fs::OpenOptions;
use std::io::Write;
use std::time::Duration;

const EV_SYN: u16 = 0;
const EV_KEY: u16 = 1;
const EV_ABS: u16 = 3;
const BTN_TOUCH: u16 = 0x14a;
const ABS_MT_SLOT: u16 = 0x2f;
const ABS_MT_TRACKING_ID: u16 = 0x39;
const ABS_MT_POSITION_X: u16 = 0x35;
const ABS_MT_POSITION_Y: u16 = 0x36;

/// The app's current rotation (it auto-rotates), else DECK_ROTATION, else 1.
fn rotation() -> u8 {
    std::fs::read_to_string(crate::platform::accel::STATE_FILE)
        .ok()
        .or_else(|| std::env::var("DECK_ROTATION").ok())
        .and_then(|r| crate::platform::Rotation::parse(&r))
        .map(|r| r.0)
        .unwrap_or(1)
}

/// Logical UI point -> panel pixel (inverse of the touch mapping in the platform).
fn to_panel(x: f32, y: f32) -> (i32, i32) {
    let (pw, ph) = (1199.0, 1919.0);
    let (ux, uy) = (x * crate::SCALE, y * crate::SCALE);
    let (px, py) = match rotation() {
        1 => (pw - uy, ux),
        2 => (pw - ux, ph - uy),
        3 => (uy, ph - ux),
        _ => (ux, uy),
    };
    (px.round() as i32, py.round() as i32)
}

struct Injector(std::fs::File);

impl Injector {
    fn open() -> std::io::Result<Self> {
        let path = crate::platform::touch::find_device().ok_or_else(|| std::io::Error::other("no touchscreen"))?;
        Ok(Self(OpenOptions::new().write(true).open(path)?))
    }
    fn ev(&mut self, ty: u16, code: u16, value: i32) {
        let mut b = [0u8; 24];
        b[16..18].copy_from_slice(&ty.to_ne_bytes());
        b[18..20].copy_from_slice(&code.to_ne_bytes());
        b[20..24].copy_from_slice(&value.to_ne_bytes());
        let _ = self.0.write_all(&b);
    }
    fn syn(&mut self) {
        self.ev(EV_SYN, 0, 0);
    }
    fn down(&mut self, x: f32, y: f32) {
        let (px, py) = to_panel(x, y);
        self.ev(EV_ABS, ABS_MT_SLOT, 0);
        self.ev(EV_ABS, ABS_MT_TRACKING_ID, 4242);
        self.ev(EV_ABS, ABS_MT_POSITION_X, px);
        self.ev(EV_ABS, ABS_MT_POSITION_Y, py);
        self.ev(EV_KEY, BTN_TOUCH, 1);
        self.syn();
    }
    fn moved(&mut self, x: f32, y: f32) {
        let (px, py) = to_panel(x, y);
        self.ev(EV_ABS, ABS_MT_POSITION_X, px);
        self.ev(EV_ABS, ABS_MT_POSITION_Y, py);
        self.syn();
    }
    /// Places finger `slot` (starting a contact when `id` is given); no SYN.
    fn finger(&mut self, slot: i32, id: Option<i32>, x: f32, y: f32) {
        let (px, py) = to_panel(x, y);
        self.ev(EV_ABS, ABS_MT_SLOT, slot);
        if let Some(id) = id {
            self.ev(EV_ABS, ABS_MT_TRACKING_ID, id);
        }
        self.ev(EV_ABS, ABS_MT_POSITION_X, px);
        self.ev(EV_ABS, ABS_MT_POSITION_Y, py);
    }
    fn up(&mut self) {
        self.ev(EV_ABS, ABS_MT_TRACKING_ID, -1);
        self.ev(EV_KEY, BTN_TOUCH, 0);
        self.syn();
    }
}

fn num(args: &[String], i: usize, default: Option<f32>) -> f32 {
    args.get(i).and_then(|a| a.parse().ok()).or(default).unwrap_or_else(|| {
        eprintln!("missing/invalid argument {i}");
        std::process::exit(2)
    })
}

pub fn run(args: &[String]) -> bool {
    match args.get(1).map(String::as_str) {
        Some("tap") => {
            let (x, y, hold) = (num(args, 2, None), num(args, 3, None), num(args, 4, Some(60.0)));
            let mut inj = Injector::open().expect("open touchscreen for writing");
            inj.down(x, y);
            std::thread::sleep(Duration::from_millis(hold as u64));
            inj.up();
        }
        Some("swipe") => {
            let (x1, y1, x2, y2) = (num(args, 2, None), num(args, 3, None), num(args, 4, None), num(args, 5, None));
            let ms = num(args, 6, Some(300.0));
            let mut inj = Injector::open().expect("open touchscreen for writing");
            inj.down(x1, y1);
            let steps = 15;
            for i in 1..=steps {
                let t = i as f32 / steps as f32;
                std::thread::sleep(Duration::from_millis((ms / steps as f32) as u64));
                inj.moved(x1 + (x2 - x1) * t, y1 + (y2 - y1) * t);
            }
            inj.up();
        }
        Some("pinch") => {
            let (x, y) = (num(args, 2, None), num(args, 3, None));
            let (from, to) = (num(args, 4, None), num(args, 5, None));
            let ms = num(args, 6, Some(500.0));
            let mut inj = Injector::open().expect("open touchscreen for writing");
            inj.finger(0, Some(4242), x - from / 2., y);
            inj.ev(EV_KEY, BTN_TOUCH, 1);
            inj.syn();
            std::thread::sleep(Duration::from_millis(40));
            inj.finger(1, Some(4243), x + from / 2., y);
            inj.syn();
            let steps = 20;
            for i in 1..=steps {
                std::thread::sleep(Duration::from_millis((ms / steps as f32) as u64));
                let d = from + (to - from) * i as f32 / steps as f32;
                inj.finger(0, None, x - d / 2., y);
                inj.finger(1, None, x + d / 2., y);
                inj.syn();
            }
            // Lift the second finger first, as people usually do.
            inj.ev(EV_ABS, ABS_MT_SLOT, 1);
            inj.ev(EV_ABS, ABS_MT_TRACKING_ID, -1);
            inj.syn();
            std::thread::sleep(Duration::from_millis(40));
            inj.ev(EV_ABS, ABS_MT_SLOT, 0);
            inj.up();
        }
        Some("screenshot") => {
            let out = args.get(2).cloned().unwrap_or_else(|| "/tmp/screen.png".into());
            let raw = std::fs::read("/dev/fb0").expect("read /dev/fb0");
            let (w, h) = (1200usize, 1920usize);
            let px = |x: usize, y: usize| {
                let i = (y * w + x) * 4;
                image::Rgb([raw[i + 2], raw[i + 1], raw[i]])
            };
            // Half size, rotated to the UI orientation.
            let rot = rotation();
            let (ow, oh) = if rot % 2 == 1 { (h / 2, w / 2) } else { (w / 2, h / 2) };
            let img = image::RgbImage::from_fn(ow as u32, oh as u32, |ox, oy| {
                let (ux, uy) = (ox as usize * 2, oy as usize * 2);
                let (x, y) = match rot {
                    1 => (w - 1 - uy, ux),
                    2 => (w - 1 - ux, h - 1 - uy),
                    3 => (uy, h - 1 - ux),
                    _ => (ux, uy),
                };
                px(x, y)
            });
            img.save(&out).expect("write png");
            println!("{out}");
        }
        Some("key") => {
            // assistant key home|volup|voldown|power [hold_ms]
            let code: u16 = match args.get(2).map(String::as_str) {
                Some("home") => 172,
                Some("volup") => 115,
                Some("voldown") => 114,
                Some("power") => 116,
                _ => {
                    eprintln!("usage: assistant key home|volup|voldown|power [hold_ms]");
                    std::process::exit(2)
                }
            };
            let hold = num(args, 3, Some(80.0));
            let path = std::fs::read_to_string("/proc/bus/input/devices")
                .ok()
                .and_then(|d| {
                    d.split("\n\n").find(|b| b.contains("gpio-keys")).and_then(|b| {
                        b.lines()
                            .find_map(|l| l.strip_prefix("H: Handlers="))
                            .and_then(|h| h.split_whitespace().find(|x| x.starts_with("event")).map(|e| format!("/dev/input/{e}")))
                    })
                })
                .expect("gpio-keys device");
            let mut inj = Injector(OpenOptions::new().write(true).open(path).expect("open gpio-keys"));
            inj.ev(EV_KEY, code, 1);
            inj.syn();
            std::thread::sleep(Duration::from_millis(hold as u64));
            inj.ev(EV_KEY, code, 0);
            inj.syn();
        }
        Some("term-test") => crate::modules::terminal::render_test(args.get(2).map(String::as_str).unwrap_or("/tmp/term.png")),
        _ => return false,
    }
    true
}
