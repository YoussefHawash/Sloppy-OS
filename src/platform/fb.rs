//! Linux framebuffer (/dev/fb0) output.
//!
//! The tablet only has `simplefb` (no DRM/GPU), so we render with Slint's software
//! renderer into RAM, turn the changed rectangles into the panel's orientation in a
//! shadow buffer (see rotate.rs), and copy them to the memory-mapped framebuffer.
//! Reading back from the mapping is slow (it is write-combined), so nothing ever
//! blends against it directly.

use slint::platform::software_renderer::{PremultipliedRgbaColor, TargetPixel};
use std::fs::{File, OpenOptions};
use std::io;
use std::os::fd::AsRawFd;
use std::sync::atomic::{AtomicBool, Ordering};

/// True when the panel wants red in the low byte (XBGR) instead of XRGB.
static SWAP_RB: AtomicBool = AtomicBool::new(false);

/// One 32-bit framebuffer pixel, stored in the panel's native byte order.
#[derive(Clone, Copy, Default)]
#[repr(transparent)]
pub struct FbPixel(u32);

impl FbPixel {
    /// The pixels as plain words (for copying and turning without converting).
    pub fn words(px: &[FbPixel]) -> &[u32] {
        // SAFETY: FbPixel is a transparent wrapper around u32.
        unsafe { std::slice::from_raw_parts(px.as_ptr().cast(), px.len()) }
    }
    pub fn words_mut(px: &mut [FbPixel]) -> &mut [u32] {
        // SAFETY: FbPixel is a transparent wrapper around u32.
        unsafe { std::slice::from_raw_parts_mut(px.as_mut_ptr().cast(), px.len()) }
    }
    #[inline]
    fn pack(r: u8, g: u8, b: u8) -> u32 {
        if SWAP_RB.load(Ordering::Relaxed) {
            0xff00_0000 | (b as u32) << 16 | (g as u32) << 8 | r as u32
        } else {
            0xff00_0000 | (r as u32) << 16 | (g as u32) << 8 | b as u32
        }
    }
    #[inline]
    fn unpack(self) -> (u8, u8, u8) {
        let (hi, mid, lo) = ((self.0 >> 16) as u8, (self.0 >> 8) as u8, self.0 as u8);
        if SWAP_RB.load(Ordering::Relaxed) { (lo, mid, hi) } else { (hi, mid, lo) }
    }
}

impl TargetPixel for FbPixel {
    #[inline]
    fn blend(&mut self, c: PremultipliedRgbaColor) {
        let inv = 255 - c.alpha as u16;
        let (r, g, b) = self.unpack();
        let mix = |src: u8, dst: u8| (src as u16 + (dst as u16 * inv + 127) / 255).min(255) as u8;
        self.0 = Self::pack(mix(c.red, r), mix(c.green, g), mix(c.blue, b));
    }
    #[inline]
    fn from_rgb(r: u8, g: u8, b: u8) -> Self {
        FbPixel(Self::pack(r, g, b))
    }
}

pub struct Framebuffer {
    _file: File,
    map: *mut u32,
    map_len: usize,
    pub width: usize,
    pub height: usize,
    /// Row pitch of the mapping, in pixels.
    stride_px: usize,
}

const FBIOGET_VSCREENINFO: libc::c_ulong = 0x4600;

impl Framebuffer {
    pub fn open(path: &str) -> io::Result<Self> {
        let file = OpenOptions::new().read(true).write(true).open(path)?;
        // struct fb_var_screeninfo is 40 u32 fields.
        let mut var = [0u32; 40];
        if unsafe { libc::ioctl(file.as_raw_fd(), FBIOGET_VSCREENINFO, var.as_mut_ptr()) } < 0 {
            return Err(io::Error::last_os_error());
        }
        let (width, height, bpp, red_offset) = (var[0] as usize, var[1] as usize, var[6], var[8]);
        if bpp != 32 {
            return Err(io::Error::other(format!("{path}: {bpp} bpp not supported (need 32)")));
        }
        SWAP_RB.store(red_offset == 0, Ordering::Relaxed);

        let name = path.rsplit('/').next().unwrap_or("fb0");
        let stride_bytes = std::fs::read_to_string(format!("/sys/class/graphics/{name}/stride"))
            .ok()
            .and_then(|s| s.trim().parse::<usize>().ok())
            .unwrap_or(width * 4);
        let map_len = stride_bytes * height;
        let map = unsafe {
            libc::mmap(
                std::ptr::null_mut(),
                map_len,
                libc::PROT_READ | libc::PROT_WRITE,
                libc::MAP_SHARED,
                file.as_raw_fd(),
                0,
            )
        };
        if map == libc::MAP_FAILED {
            return Err(io::Error::last_os_error());
        }
        eprintln!(
            "framebuffer {path}: {width}x{height}, stride {stride_bytes} B, {}",
            if red_offset == 0 { "XBGR" } else { "XRGB" }
        );
        Ok(Self { _file: file, map: map.cast(), map_len, width, height, stride_px: stride_bytes / 4 })
    }

    /// Copy the given rectangles (x, y, w, h in pixels) from `shadow` (width-stride) to the screen.
    pub fn flush<I: IntoIterator<Item = (usize, usize, usize, usize)>>(&self, shadow: &[FbPixel], rects: I) {
        for (x, y, w, h) in rects {
            let x2 = (x + w).min(self.width);
            let y2 = (y + h).min(self.height);
            if x >= x2 || y >= y2 {
                continue;
            }
            for row in y..y2 {
                let src = &shadow[row * self.width + x..row * self.width + x2];
                unsafe {
                    let dst = self.map.add(row * self.stride_px + x);
                    std::ptr::copy_nonoverlapping(src.as_ptr().cast::<u32>(), dst, x2 - x);
                }
            }
        }
    }
}

impl Framebuffer {
    /// Write `old` blended towards `new` (`t` = 0..=256, 256 is all `new`) to the
    /// whole screen. Both buffers are full frames (width-stride). Split over a few
    /// threads: one core needs ~20 ms for the 2.3 Mpx panel, too slow for a smooth fade.
    pub fn crossfade(&self, old: &[FbPixel], new: &[FbPixel], t: u32) {
        let t = t.min(256);
        let (w, h, stride) = (self.width, self.height, self.stride_px);
        let map = self.map as usize;
        const THREADS: usize = 4;
        let rows_per = h.div_ceil(THREADS);
        std::thread::scope(|sc| {
            for i in 0..THREADS {
                let (y0, y1) = (i * rows_per, ((i + 1) * rows_per).min(h));
                if y0 >= y1 {
                    continue;
                }
                sc.spawn(move || {
                    let mut line = vec![0u32; w];
                    let inv = 256 - t;
                    for row in y0..y1 {
                        let o = &old[row * w..row * w + w];
                        let n = &new[row * w..row * w + w];
                        for ((d, a), b) in line.iter_mut().zip(o).zip(n) {
                            let (a, b) = (a.0, b.0);
                            // Two channels per multiply: R and B share one word, G the other.
                            let rb = ((a & 0x00ff_00ff) * inv + (b & 0x00ff_00ff) * t) >> 8;
                            let g = ((a & 0x0000_ff00) * inv + (b & 0x0000_ff00) * t) >> 8;
                            *d = 0xff00_0000 | (rb & 0x00ff_00ff) | (g & 0x0000_ff00);
                        }
                        unsafe {
                            let dst = (map as *mut u32).add(row * stride);
                            std::ptr::copy_nonoverlapping(line.as_ptr(), dst, w);
                        }
                    }
                });
            }
        });
    }
}

impl Drop for Framebuffer {
    fn drop(&mut self) {
        unsafe { libc::munmap(self.map.cast(), self.map_len) };
    }
}

/// Puts the virtual terminal into graphics mode so the text console (cursor,
/// kernel messages) stops drawing over the UI. Restores text mode on drop.
pub struct VtGraphics(Option<File>);

const KDSETMODE: libc::c_ulong = 0x4B3A;

impl VtGraphics {
    pub fn enter() -> Self {
        for tty in ["/dev/tty0", "/dev/tty1", "/dev/tty"] {
            if let Ok(f) = OpenOptions::new().read(true).write(true).open(tty) {
                if unsafe { libc::ioctl(f.as_raw_fd(), KDSETMODE, 1 as libc::c_int) } == 0 {
                    eprintln!("console: {tty} switched to graphics mode");
                    return Self(Some(f));
                }
            }
        }
        eprintln!("console: could not switch a VT to graphics mode; the text cursor may show through");
        Self(None)
    }
}

impl Drop for VtGraphics {
    fn drop(&mut self) {
        if let Some(f) = &self.0 {
            unsafe { libc::ioctl(f.as_raw_fd(), KDSETMODE, 0 as libc::c_int) };
        }
    }
}
