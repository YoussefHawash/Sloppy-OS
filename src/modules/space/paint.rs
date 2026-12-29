//! Drawing for the globe and the sky: anti-aliased dots, rings and lines on an RGB image.
//! Coordinates are physical pixels.

use slint::{Rgb8Pixel, SharedPixelBuffer};

pub type Rgb = [u8; 3];

pub struct Canvas {
    pub w: usize,
    pub h: usize,
    px: SharedPixelBuffer<Rgb8Pixel>,
}

fn mix(p: &mut Rgb8Pixel, c: Rgb, a: f32) {
    let a = (a * 256.0) as i32;
    let m = |d: u8, s: u8| (d as i32 + (((s as i32 - d as i32) * a) >> 8)) as u8;
    *p = Rgb8Pixel { r: m(p.r, c[0]), g: m(p.g, c[1]), b: m(p.b, c[2]) };
}

pub fn blend(a: Rgb, b: Rgb, t: f32) -> Rgb {
    [0, 1, 2].map(|i| (a[i] as f32 + (b[i] as f32 - a[i] as f32) * t.clamp(0.0, 1.0)) as u8)
}

impl Canvas {
    pub fn new(w: usize, h: usize) -> Self {
        Self { w, h, px: SharedPixelBuffer::new(w as u32, h as u32) }
    }
    pub fn from(back: &[Rgb8Pixel], w: usize, h: usize) -> Self {
        let mut c = Self::new(w, h);
        c.px.make_mut_slice().copy_from_slice(back);
        c
    }
    pub fn done(self) -> SharedPixelBuffer<Rgb8Pixel> {
        self.px
    }
    pub fn rows(&mut self) -> std::slice::ChunksExactMut<'_, Rgb8Pixel> {
        self.px.make_mut_slice().chunks_exact_mut(self.w)
    }

    /// Calls `cover(dx, dy)` for every pixel within `r` of a point and paints that much of `c`.
    fn stamp(&mut self, x: f32, y: f32, r: f32, c: Rgb, cover: impl Fn(f32, f32) -> f32) {
        if !(x > -r && y > -r && x < self.w as f32 + r && y < self.h as f32 + r) {
            return;
        }
        let w = self.w;
        let (x0, x1) = ((x - r).max(0.0) as usize, ((x + r).ceil() as usize).min(w));
        let (y0, y1) = ((y - r).max(0.0) as usize, ((y + r).ceil() as usize).min(self.h));
        let px = self.px.make_mut_slice();
        for j in y0..y1 {
            for (i, p) in px[j * w + x0..j * w + x1].iter_mut().enumerate() {
                let a = cover((x0 + i) as f32 + 0.5 - x, j as f32 + 0.5 - y);
                if a > 0.004 {
                    mix(p, c, a.min(1.0));
                }
            }
        }
    }
    pub fn dot(&mut self, x: f32, y: f32, r: f32, c: Rgb, a: f32) {
        self.stamp(x, y, r + 1.0, c, |dx, dy| (r + 0.5 - dx.hypot(dy)).clamp(0.0, 1.0) * a);
    }
    pub fn ring(&mut self, x: f32, y: f32, r: f32, width: f32, c: Rgb, a: f32) {
        self.stamp(x, y, r + width, c, |dx, dy| (width / 2.0 + 0.5 - (dx.hypot(dy) - r).abs()).clamp(0.0, 1.0) * a);
    }
    pub fn diamond(&mut self, x: f32, y: f32, r: f32, c: Rgb, a: f32) {
        self.stamp(x, y, r + 1.0, c, |dx, dy| (r + 0.5 - dx.abs() - dy.abs()).clamp(0.0, 1.0) * a);
    }
    /// A soft light around a bright body.
    pub fn glow(&mut self, x: f32, y: f32, r: f32, c: Rgb, a: f32) {
        self.stamp(x, y, r, c, |dx, dy| (1.0 - dx.hypot(dy) / r).max(0.0).powi(2) * a);
    }
    /// The Moon, lit from the screen direction `sun`; `phase` is 1 at new moon, -1 at full.
    pub fn moon(&mut self, x: f32, y: f32, r: f32, sun: f32, phase: f32, lit: Rgb, dark: Rgb) {
        self.dot(x, y, r, dark, 1.0);
        let (s, c) = sun.sin_cos();
        self.stamp(x, y, r + 1.0, lit, |dx, dy| {
            let (along, across) = (dx * c + dy * s, dy * c - dx * s);
            let edge = phase * (r * r - across * across).max(0.0).sqrt();
            (r + 0.5 - dx.hypot(dy)).clamp(0.0, 1.0) * (along - edge + 0.5).clamp(0.0, 1.0)
        });
    }
    pub fn line(&mut self, a: (f32, f32), b: (f32, f32), width: f32, c: Rgb, alpha: f32) {
        let (w, h) = (self.w as f32, self.h as f32);
        let steep = (b.1 - a.1).abs() > (b.0 - a.0).abs();
        // Walk along the longer axis (u) and cover a few pixels across it (v).
        let flip = |p: (f32, f32)| if steep { (p.1, p.0) } else { p };
        let (mut p, mut q) = (flip(a), flip(b));
        if p.0 > q.0 {
            std::mem::swap(&mut p, &mut q);
        }
        let (along, across) = if steep { (h, w) } else { (w, h) };
        let len = q.0 - p.0;
        if len < 0.01 || !(len < 1e5) {
            return;
        }
        let slope = (q.1 - p.1) / len;
        let half = width / 2.0 * (1.0 + slope * slope).sqrt();
        let row = self.w;
        let px = self.px.make_mut_slice();
        // Each pixel column belongs to exactly one segment of a chain, so joints aren't drawn twice.
        let (from, to) = ((p.0 - 0.5).ceil().max(0.0), (q.0 - 0.5).ceil().min(along));
        let mut u = from;
        while u < to {
            let v = p.1 + (u + 0.5 - p.0) * slope;
            let mut k = (v - half - 0.5).floor().max(0.0);
            while k < across && k <= v + half + 0.5 {
                let cover = (half + 0.5 - (k + 0.5 - v).abs()).clamp(0.0, 1.0);
                if cover > 0.0 {
                    let i = if steep { u as usize * row + k as usize } else { k as usize * row + u as usize };
                    mix(&mut px[i], c, cover * alpha);
                }
                k += 1.0;
            }
            u += 1.0;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn nothing_paints_outside_the_image() {
        let mut c = Canvas::new(20, 10);
        for (x, y) in [(-50.0, 5.0), (0.0, 0.0), (19.9, 9.9), (25.0, 12.0), (f32::NAN, 1.0), (1e9, -1e9)] {
            c.dot(x, y, 4.0, [255; 3], 1.0);
            c.ring(x, y, 8.0, 2.0, [255; 3], 1.0);
            c.moon(x, y, 6.0, 1.0, 0.3, [255; 3], [20; 3]);
            c.line((x, y), (10.0, 5.0), 2.0, [255; 3], 0.5);
            c.line((5.0, 5.0), (x, y), 2.0, [255; 3], 0.5);
        }
    }

    #[test]
    fn a_half_moon_is_half_lit() {
        let lit = |phase: f32| {
            let mut c = Canvas::new(60, 60);
            c.moon(30.0, 30.0, 25.0, 0.0, phase, [255; 3], [0; 3]);
            c.px.as_slice().iter().map(|p| p.r as f32 / 255.0).sum::<f32>() / (std::f32::consts::PI * 625.0)
        };
        assert!((lit(0.0) - 0.5).abs() < 0.03 && lit(-1.0) > 0.95 && lit(1.0) < 0.05);
    }
}
