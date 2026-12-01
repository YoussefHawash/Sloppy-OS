//! Minimal evdev touchscreen reader (single finger) with no extra dependencies.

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
}

pub struct TouchScreen {
    file: File,
    /// (min, max) of the X/Y axes reported by the driver.
    range_x: (i32, i32),
    range_y: (i32, i32),
    /// Output size in physical pixels.
    width: f32,
    height: f32,
    slot: i32,
    raw_x: i32,
    raw_y: i32,
    down: bool,
    was_down: bool,
    moved: bool,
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
        let file = File::options().read(true).custom_flags(libc::O_NONBLOCK).open(path)?;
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
            slot: 0,
            raw_x: 0,
            raw_y: 0,
            down: false,
            was_down: false,
            moved: false,
        })
    }

    pub fn fd(&self) -> RawFd {
        self.file.as_raw_fd()
    }

    fn scaled(&self) -> (f32, f32) {
        let sx = (self.raw_x - self.range_x.0) as f32 / (self.range_x.1 - self.range_x.0) as f32;
        let sy = (self.raw_y - self.range_y.0) as f32 / (self.range_y.1 - self.range_y.0) as f32;
        (sx.clamp(0.0, 1.0) * (self.width - 1.0), sy.clamp(0.0, 1.0) * (self.height - 1.0))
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
                match (ty, code) {
                    (EV_ABS, ABS_MT_SLOT) => self.slot = value,
                    // Only the first finger (slot 0) drives the pointer.
                    (EV_ABS, ABS_MT_TRACKING_ID) if self.slot == 0 => self.down = value >= 0,
                    (EV_ABS, ABS_MT_POSITION_X) if self.slot == 0 => {
                        self.raw_x = value;
                        self.moved = true;
                    }
                    (EV_ABS, ABS_MT_POSITION_Y) if self.slot == 0 => {
                        self.raw_y = value;
                        self.moved = true;
                    }
                    (EV_KEY, BTN_TOUCH) => self.down = value != 0,
                    (EV_SYN, SYN_REPORT) => {
                        let (x, y) = self.scaled();
                        match (self.was_down, self.down) {
                            (false, true) => out.push(Touch::Down(x, y)),
                            (true, true) if self.moved => out.push(Touch::Move(x, y)),
                            (true, false) => out.push(Touch::Up(x, y)),
                            _ => {}
                        }
                        self.was_down = self.down;
                        self.moved = false;
                    }
                    _ => {}
                }
            }
        }
        out
    }
}

use std::os::unix::fs::OpenOptionsExt;
