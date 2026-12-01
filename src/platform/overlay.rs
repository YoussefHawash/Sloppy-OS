//! A scrolling picture drawn straight into the frame, next to Slint.
//!
//! Slint's software renderer redraws everything inside a scrolled area on every
//! frame (when it still drew rotated, a full chat frame cost ~40 ms on the tablet).
//! The overlay is composed into the panel-oriented shadow buffer after rotate.rs
//! has turned Slint's upright frame, so it never touches Slint's own buffer.
//!
//! A module that has a long list of pre-drawn pictures (the T3 chat) can instead
//! hand them here with the screen rectangle they fill and a scroll offset. After
//! Slint renders a frame, `compose` copies the visible slice into the buffer.
//! The pictures are stored column by column, so each column of the landscape UI
//! is one contiguous run, which is exactly one row of the portrait framebuffer:
//! a scroll frame is a few plain copies (a few ms).
//!
//! Slint keeps drawing everything else. The module hides its own copy of what
//! the overlay shows (so Slint has nothing to redraw while scrolling) and must not
//! put Slint items over the rectangle.

use slint::platform::software_renderer::TargetPixel;
use std::cell::{Cell, RefCell};
use std::rc::Rc;

/// An opaque picture, column-major (`px[x * h + y]`), 0x00RRGGBB.
pub struct Picture {
    pub w: usize,
    pub h: usize,
    pub px: Vec<u32>,
}

impl Picture {
    pub fn new(w: usize, h: usize, fill: u32) -> Self {
        Picture { w, h, px: vec![fill; w * h] }
    }
}

/// A picture at a position in the scrolled content (physical px).
pub struct Placed {
    pub x: usize,
    pub y: usize,
    pub pic: Rc<Picture>,
}

#[derive(Clone)]
pub struct View {
    /// Rectangle on screen in landscape UI physical px: x, y, w, h.
    pub rect: (usize, usize, usize, usize),
    /// Scroll offset into the content, physical px.
    pub offset: usize,
    pub content_h: usize,
    pub bg: u32,
    /// Scrollbar thumb color (already blended over `bg`).
    pub bar: u32,
    pub items: Rc<Vec<Placed>>,
}

impl PartialEq for View {
    fn eq(&self, o: &Self) -> bool {
        self.rect == o.rect
            && self.offset == o.offset
            && self.content_h == o.content_h
            && self.bg == o.bg
            && self.bar == o.bar
            && Rc::ptr_eq(&self.items, &o.items)
    }
}

thread_local! {
    static VIEW: RefCell<Option<View>> = const { RefCell::new(None) };
    static DIRTY: Cell<bool> = const { Cell::new(false) };
    static FULL: Cell<bool> = const { Cell::new(false) };
    static HOOK: RefCell<Option<Box<dyn Fn()>>> = const { RefCell::new(None) };
}

/// `hook` runs before every frame (on the UI thread) and calls `set`.
pub fn set_hook(hook: impl Fn() + 'static) {
    HOOK.with(|h| *h.borrow_mut() = Some(Box::new(hook)));
}

pub fn run_hook() {
    HOOK.with(|h| {
        if let Some(f) = h.borrow().as_ref() {
            f();
        }
    });
}

pub fn set(view: Option<View>) {
    VIEW.with(|v| {
        let mut v = v.borrow_mut();
        if *v == view {
            return;
        }
        // Turned off or moved: what Slint thinks is in the buffer under the old
        // rectangle is gone, so the next frame must be drawn in full.
        if let Some(old) = v.as_ref() {
            if view.as_ref().is_none_or(|n| n.rect != old.rect) {
                FULL.set(true);
            }
        }
        DIRTY.set(view.is_some());
        *v = view;
    });
}

/// Something changed since the last `compose`: the window should redraw.
pub fn dirty() -> bool {
    DIRTY.get() || FULL.get()
}

/// The next frame must be rendered in full (then call `compose(.., force)`).
pub fn take_full() -> bool {
    FULL.replace(false)
}

/// Where the rectangle lands in a `bw`×`bh` buffer drawn with `rotation`.
fn buffer_rect(rect: (usize, usize, usize, usize), rotation: u8, bw: usize, bh: usize) -> (usize, usize, usize, usize) {
    let (x, y, w, h) = rect;
    match rotation {
        1 => (bw - (y + h), x, h, w),
        2 => (bw - (x + w), bh - (y + h), w, h),
        3 => (y, bh - (x + w), h, w),
        _ => (x, y, w, h),
    }
}

/// Draw the overlay into `buf` (row stride `stride`, `bh` rows) if it changed or
/// `force`d (Slint drew over it). Returns the buffer rectangle to flush.
pub fn compose<P: TargetPixel + Send + Sync>(buf: &mut [P], stride: usize, bh: usize, rotation: u8, force: bool) -> Option<(usize, usize, usize, usize)> {
    if !DIRTY.get() && !force {
        return None;
    }
    DIRTY.set(false);
    VIEW.with(|v| {
        let v = v.borrow();
        let v = v.as_ref()?;
        let (lw, lh) = if rotation % 2 == 1 { (bh, stride) } else { (stride, bh) };
        let (rx, ry, rw, rh) = v.rect;
        if rw == 0 || rh == 0 || rx + rw > lw || ry + rh > lh {
            return None;
        }
        let max_off = v.content_h.saturating_sub(rh);
        let off = v.offset.min(max_off);
        let visible: Vec<(usize, usize, &Picture)> =
            v.items.iter().filter(|p| p.y < off + rh && p.y + p.pic.h > off).map(|p| (p.x, p.y, &*p.pic)).collect();
        // Scrollbar: 3 px wide (logical), 5 from the right edge, min 28 tall.
        let bar = (v.content_h > rh).then(|| {
            let th = (rh * rh / v.content_h).max(56).min(rh);
            let ty = if max_off == 0 { 0 } else { (rh - th) * off / max_off };
            (rw.saturating_sub(10), rw.saturating_sub(4), ty, ty + th)
        });
        let conv = |c: u32| P::from_rgb((c >> 16) as u8, (c >> 8) as u8, c as u8);
        let (bg, bar_px) = (conv(v.bg), conv(v.bar));
        // One landscape column `cx` of the rectangle into `dst` (rh pixels, in
        // landscape y order if !rev, else reversed).
        let column = |cx: usize, dst: &mut [P], rev: bool| {
            dst.fill(bg);
            // Landscape rows [a, b) of the rectangle -> dst range.
            let span = |a: usize, b: usize| if rev { rh - b..rh - a } else { a..b };
            for &(px, py, pic) in &visible {
                if cx < px || cx >= px + pic.w {
                    continue;
                }
                let top = py.max(off);
                let bot = (py + pic.h).min(off + rh);
                let src = &pic.px[(cx - px) * pic.h..][top - py..bot - py];
                let d = &mut dst[span(top - off, bot - off)];
                if rev {
                    for (d, s) in d.iter_mut().rev().zip(src) {
                        *d = conv(*s);
                    }
                } else {
                    for (d, s) in d.iter_mut().zip(src) {
                        *d = conv(*s);
                    }
                }
            }
            if let Some((x0, x1, y0, y1)) = bar {
                if cx >= x0 && cx < x1 {
                    dst[span(y0, y1)].fill(bar_px);
                }
            }
        };
        match rotation {
            1 | 3 => {
                // Each landscape column is one buffer row: split the rows over threads.
                // Rotation 1: UI (x, y) -> buffer (stride-1-y, x), so rows rx.. and the
                // column runs right to left. Rotation 3: UI (x, y) -> buffer (y, bh-1-x).
                let (row0, x0) = if rotation == 1 { (rx, stride - (ry + rh)) } else { (bh - (rx + rw), ry) };
                let rows = &mut buf[row0 * stride..(row0 + rw) * stride];
                const THREADS: usize = 4;
                let per = rw.div_ceil(THREADS);
                std::thread::scope(|sc| {
                    for (i, chunk) in rows.chunks_mut(per * stride).enumerate() {
                        let column = &column;
                        sc.spawn(move || {
                            for (j, row) in chunk.chunks_mut(stride).enumerate() {
                                let r = i * per + j;
                                let cx = if rotation == 1 { r } else { rw - 1 - r };
                                column(cx, &mut row[x0..x0 + rh], rotation == 1);
                            }
                        });
                    }
                });
            }
            _ => {
                let mut col = vec![bg; rh];
                for cx in 0..rw {
                    column(cx, &mut col, false);
                    let ux = rx + cx;
                    for (i, p) in col.iter().enumerate() {
                        let (bx, by) = if rotation == 2 { (stride - 1 - ux, bh - 1 - (ry + i)) } else { (ux, ry + i) };
                        buf[by * stride + bx] = *p;
                    }
                }
            }
        }
        Some(buffer_rect(v.rect, rotation, stride, bh))
    })
}

/// Whether any of Slint's dirty rectangles (buffer coordinates) touches the overlay.
pub fn touches(rects: &[(usize, usize, usize, usize)], stride: usize, bh: usize, rotation: u8) -> bool {
    VIEW.with(|v| {
        let v = v.borrow();
        let Some(v) = v.as_ref() else { return false };
        let (ox, oy, ow, oh) = buffer_rect(v.rect, rotation, stride, bh);
        rects.iter().any(|&(x, y, w, h)| x < ox + ow && ox < x + w && y < oy + oh && oy < y + h)
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use slint::Rgb8Pixel;

    fn view(rect: (usize, usize, usize, usize), offset: usize) -> View {
        let mut pic = Picture::new(4, 6, 0x0000ff);
        // Mark the picture's top-left pixel.
        pic.px[0] = 0xff0000;
        View { rect, offset, content_h: 100, bg: 0x00ff00, bar: 0xffffff, items: Rc::new(vec![Placed { x: 2, y: 10, pic: Rc::new(pic) }]) }
    }

    /// The same overlay composed with rotation 1 and 3 must match the unrotated
    /// image under the screenshot tool's mapping (devtools.rs).
    #[test]
    fn rotations_agree() {
        let (lw, lh) = (40usize, 30usize);
        let draw = |rot: u8| {
            let (bw, bh) = if rot % 2 == 1 { (lh, lw) } else { (lw, lh) };
            let mut buf = vec![Rgb8Pixel::default(); bw * bh];
            set(Some(view((5, 3, 20, 20), 8)));
            compose(&mut buf, bw, bh, rot, true).unwrap();
            set(None);
            take_full();
            (buf, bw)
        };
        let (flat, _) = draw(0);
        for rot in [1u8, 3] {
            let (b, bw) = draw(rot);
            for uy in 0..lh {
                for ux in 0..lw {
                    let (x, y) = if rot == 1 { (bw - 1 - uy, ux) } else { (uy, lw - 1 - ux) };
                    assert_eq!(b[y * bw + x], flat[uy * lw + ux], "rot {rot} at {ux},{uy}");
                }
            }
        }
        // Picture top-left (content y 10, offset 8) lands at rect y 2, x 2.
        assert_eq!(flat[(3 + 2) * lw + 5 + 2], Rgb8Pixel { r: 255, g: 0, b: 0 });
    }
}
