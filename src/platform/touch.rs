//! Minimal evdev touchscreen reader (type B multi-touch) with no extra dependencies.

use std::fs::File;
use std::io::{self, Read};
use std::os::fd::{AsRawFd, RawFd};

const EV_SYN: u16 = 0;
const EV_KEY: u16 = 1;
const EV_ABS: u16 = 3;
const SYN_REPORT: u16 = 0;
const BTN_TOUCH: u16 = 0x14a;
const ABS_X: u16 = 0x00;
const ABS_Y: u16 = 0x01;
const ABS_MT_SLOT: u16 = 0x2f;
const ABS_MT_POSITION_X: u16 = 0x35;
const ABS_MT_POSITION_Y: u16 = 0x36;
const ABS_MT_TRACKING_ID: u16 = 0x39;

#[derive(Debug, Clone, Copy)]
pub enum Touch {
    Down(f32, f32),
    Move(f32, f32),
    Up(f32, f32),
    Pinch(f32, f32, f32),
    PinchEnd,
}

pub struct TouchScreen {
    file: File,
    /// (min, max) of the X/Y axes reported by the driver.
    range_x: (i32, i32),
    range_y: (i32, i32),
    /// Output size in physical pixels.
    width: f32,
    height: f32,
    contacts: Contacts,
}

type PinchHandler = Box<dyn Fn(f32, f32, f32)>;
thread_local! {
    static PINCH: std::cell::RefCell<Option<PinchHandler>> = const { std::cell::RefCell::new(None) };
}

pub fn on_pinch(handler: impl Fn(f32, f32, f32) + 'static) {
    PINCH.with(|slot| *slot.borrow_mut() = Some(Box::new(handler)));
}

pub fn pinch(x: f32, y: f32, span: f32) {
    PINCH.with(|slot| {
        if let Some(handler) = &*slot.borrow() {
            handler(x, y, span);
        }
    });
}

#[derive(Default, Copy, Clone)]
struct Contact {
    x: i32,
    y: i32,
    down: bool,
}

#[derive(Default)]
struct Contacts {
    slots: [Contact; 16],
    slot: usize,
    tracking: bool,
    last: Option<(f32, f32)>,
    pinching: bool,
}

impl Contacts {
    fn update(&mut self, ty: u16, code: u16, value: i32) {
        if (ty, code) == (EV_ABS, ABS_MT_SLOT) {
            self.slot = value as usize;
        } else if (ty, code) == (EV_KEY, BTN_TOUCH) && !self.tracking {
            self.slots[0].down = value != 0;
        } else if let Some(contact) = self.slots.get_mut(self.slot) {
            match (ty, code) {
                (EV_ABS, ABS_MT_TRACKING_ID) => {
                    self.tracking = true;
                    contact.down = value >= 0;
                }
                (EV_ABS, ABS_MT_POSITION_X) => contact.x = value,
                (EV_ABS, ABS_MT_POSITION_Y) => contact.y = value,
                (EV_ABS, ABS_X) if !self.tracking => contact.x = value,
                (EV_ABS, ABS_Y) if !self.tracking => contact.y = value,
                _ => {}
            }
        }
    }

    fn report(&mut self, scale: impl Fn(Contact) -> (f32, f32), out: &mut Vec<Touch>) {
        let mut contacts = self.slots.iter().filter(|c| c.down).copied().map(scale);
        let Some((x, y)) = contacts.next() else {
            if let Some((x, y)) = self.last.take() {
                out.push(Touch::Up(x, y));
            }
            if self.pinching {
                out.push(Touch::PinchEnd);
                self.pinching = false;
            }
            return;
        };
        if self.last.is_none() {
            out.push(Touch::Down(x, y));
            self.last = Some((x, y));
        }
        if let Some((u, v)) = contacts.next() {
            self.pinching = true;
            out.push(Touch::Pinch(
                (x + u) / 2.,
                (y + v) / 2.,
                (x - u).hypot(y - v).max(1.),
            ));
        } else if !self.pinching && self.last != Some((x, y)) {
            out.push(Touch::Move(x, y));
            self.last = Some((x, y));
        }
        // Keep the pointer captured until both fingers lift. A remaining
        // contact must not turn into a new stroke or tap.
    }
}

fn eviocgabs(axis: u16) -> libc::c_ulong {
    // _IOR('E', 0x40 + axis, struct input_absinfo /* 6 x i32 */)
    (2 << 30) | (24 << 16) | ((b'E' as libc::c_ulong) << 8) | (0x40 + axis as libc::c_ulong)
}

fn abs_range(fd: RawFd, axis: u16) -> Option<(i32, i32)> {
    let mut info = [0i32; 6];
    let ok = unsafe { libc::ioctl(fd, eviocgabs(axis), info.as_mut_ptr()) } == 0;
    (ok && info[2] > info[1]).then_some((info[1], info[2]))
}

/// Finds the first input device whose name looks like a touchscreen.
pub fn find_device() -> Option<String> {
    let devices = std::fs::read_to_string("/proc/bus/input/devices").ok()?;
    for block in devices.split("\n\n") {
        let name = block.lines().find_map(|l| l.strip_prefix("N: Name="))?;
        if !name.to_lowercase().contains("touch") {
            continue;
        }
        let handlers = block.lines().find_map(|l| l.strip_prefix("H: Handlers="))?;
        if let Some(ev) = handlers.split_whitespace().find(|h| h.starts_with("event")) {
            return Some(format!("/dev/input/{ev}"));
        }
    }
    None
}

impl TouchScreen {
    pub fn open(path: &str, width: usize, height: usize) -> io::Result<Self> {
        let file = File::options()
            .read(true)
            .custom_flags(libc::O_NONBLOCK)
            .open(path)?;
        let fd = file.as_raw_fd();
        let range_x = abs_range(fd, ABS_MT_POSITION_X)
            .or_else(|| abs_range(fd, ABS_X))
            .unwrap_or((0, width as i32 - 1));
        let range_y = abs_range(fd, ABS_MT_POSITION_Y)
            .or_else(|| abs_range(fd, ABS_Y))
            .unwrap_or((0, height as i32 - 1));
        eprintln!("touch {path}: x {range_x:?}, y {range_y:?}");
        Ok(Self {
            file,
            range_x,
            range_y,
            width: width as f32,
            height: height as f32,
            contacts: Contacts::default(),
        })
    }

    pub fn fd(&self) -> RawFd {
        self.file.as_raw_fd()
    }

    /// Reads everything available and returns touch transitions in physical pixels.
    pub fn read_events(&mut self) -> Vec<Touch> {
        let mut out = Vec::new();
        let mut buf = [0u8; 24 * 64];
        loop {
            let n = match self.file.read(&mut buf) {
                Ok(0) => break,
                Ok(n) => n,
                Err(e) if e.kind() == io::ErrorKind::WouldBlock => break,
                Err(e) => {
                    eprintln!("touch read error: {e}");
                    break;
                }
            };
            for ev in buf[..n].chunks_exact(24) {
                // struct input_event { struct timeval (16 B); u16 type; u16 code; i32 value; }
                let ty = u16::from_ne_bytes([ev[16], ev[17]]);
                let code = u16::from_ne_bytes([ev[18], ev[19]]);
                let value = i32::from_ne_bytes([ev[20], ev[21], ev[22], ev[23]]);
                if (ty, code) == (EV_SYN, SYN_REPORT) {
                    let axis = |v, (lo, hi): (i32, i32), size: f32| {
                        ((v - lo) as f32 / (hi - lo) as f32).clamp(0., 1.) * (size - 1.)
                    };
                    self.contacts.report(
                        |c| {
                            (
                                axis(c.x, self.range_x, self.width),
                                axis(c.y, self.range_y, self.height),
                            )
                        },
                        &mut out,
                    );
                } else {
                    self.contacts.update(ty, code, value);
                }
            }
        }
        out
    }
}

use std::os::unix::fs::OpenOptionsExt;

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn pinch_survives_nonconsecutive_slots_and_first_lift() {
        let mut c = Contacts::default();
        let mut out = Vec::new();
        let scale = |p: Contact| (p.x as f32, p.y as f32);
        for (slot, x) in [(0, 100), (3, 300)] {
            c.update(EV_ABS, ABS_MT_SLOT, slot);
            c.update(EV_ABS, ABS_MT_TRACKING_ID, slot + 10);
            c.update(EV_ABS, ABS_MT_POSITION_X, x);
            c.report(scale, &mut out);
        }
        c.update(EV_ABS, ABS_MT_POSITION_X, 500);
        c.report(scale, &mut out);
        for slot in [0, 3] {
            c.update(EV_ABS, ABS_MT_SLOT, slot);
            c.update(EV_ABS, ABS_MT_TRACKING_ID, -1);
            c.report(scale, &mut out);
        }
        assert!(matches!(
            out.as_slice(),
            [
                Touch::Down(100., 0.),
                Touch::Pinch(200., 0., 200.),
                Touch::Pinch(300., 0., 400.),
                Touch::Up(..),
                Touch::PinchEnd
            ]
        ));
    }
}
