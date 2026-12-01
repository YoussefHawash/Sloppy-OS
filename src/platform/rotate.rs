//! Turns the upright UI frame into the panel's orientation.
//!
//! The panel is mounted portrait and the UI is landscape. Slint can draw rotated by
//! itself, but then it reads every image down a column: one cache and TLB miss per
//! pixel (~95 ns on the tablet; the home wallpaper alone took 140–250 ms a frame).
//! So Slint draws upright into a buffer of its own and only the changed rectangles
//! are turned here: 4×4 blocks (NEON on aarch64), large rectangles split over a few
//! threads.
//!
//! Rotations are clockwise quarter turns, numbered like `Rotation`. An upright pixel
//! (x, y) lands on the `pw`×`ph` panel at
//!   0: (x, y)   1: (pw-1-y, x)   2: (pw-1-x, ph-1-y)   3: (y, ph-1-x)

/// x, y, width, height in pixels.
pub type Rect = (usize, usize, usize, usize);

/// Rectangles with at least this many pixels are split over `THREADS` threads.
const PARALLEL_MIN: usize = 64 * 1024;
const THREADS: usize = 8;
/// Upright rows per band when turning a quarter.
const BAND: usize = 32;

/// Panel buffer size for an upright buffer of `sw`×`sh`.
pub fn panel_size(sw: usize, sh: usize, rot: u8) -> (usize, usize) {
    if rot % 2 == 1 { (sh, sw) } else { (sw, sh) }
}

/// Where the upright rectangle `r` lands on the panel.
pub fn rect(r: Rect, rot: u8, sw: usize, sh: usize) -> Rect {
    let (x, y, w, h) = r;
    match rot & 3 {
        1 => (sh - (y + h), x, h, w),
        2 => (sw - (x + w), sh - (y + h), w, h),
        3 => (y, sw - (x + w), h, w),
        _ => r,
    }
}

/// Copy the upright rectangle `r` of `src` (`sw`×`sh`, row-major) into the panel
/// buffer `dst`, turned by `rot`.
pub fn copy(src: &[u32], sw: usize, sh: usize, dst: &mut [u32], rot: u8, r: Rect) {
    let rot = rot & 3;
    let (dw, dh) = panel_size(sw, sh, rot);
    assert!(src.len() >= sw * sh && dst.len() >= dw * dh, "rotate: buffers too small");
    let (x, y) = (r.0.min(sw), r.1.min(sh));
    let (w, h) = (r.2.min(sw - x), r.3.min(sh - y));
    if w == 0 || h == 0 {
        return;
    }
    // Split along the upright axis that becomes panel rows (x for quarter turns), so
    // every piece writes its own run of panel rows.
    let threads = if w * h >= PARALLEL_MIN { THREADS } else { 1 };
    let along_x = rot % 2 == 1;
    let len = if along_x { w } else { h };
    let per = len.div_ceil(threads).next_multiple_of(4).max(4);
    let mut pieces: Vec<(Rect, usize, usize)> = (0..len)
        .step_by(per)
        .map(|o| {
            let n = per.min(len - o);
            let ur = if along_x { (x + o, y, n, h) } else { (x, y + o, w, n) };
            let pr = rect(ur, rot, sw, sh);
            (ur, pr.1, pr.3)
        })
        .collect();
    pieces.sort_by_key(|p| p.1);

    let mut rest = &mut dst[..dw * dh];
    let mut consumed = 0;
    let mut jobs = Vec::with_capacity(pieces.len());
    for (ur, row0, rows) in pieces {
        let (_, tail) = std::mem::take(&mut rest).split_at_mut((row0 - consumed) * dw);
        let (mine, tail) = tail.split_at_mut(rows * dw);
        rest = tail;
        consumed = row0 + rows;
        jobs.push((ur, row0, mine));
    }
    if jobs.len() == 1 {
        let (ur, row0, mine) = jobs.pop().unwrap();
        turn(src, sw, mine, row0, dw, dh, rot, ur);
    } else {
        std::thread::scope(|sc| {
            for (ur, row0, mine) in jobs {
                sc.spawn(move || turn(src, sw, mine, row0, dw, dh, rot, ur));
            }
        });
    }
}

/// Turn the upright rectangle `(x, y, w, h)` (already clipped) into `dst`, which
/// holds panel rows from `row0` on and covers every row the rectangle lands on.
#[allow(clippy::too_many_arguments)]
fn turn(src: &[u32], sw: usize, dst: &mut [u32], row0: usize, dw: usize, dh: usize, rot: u8, (x, y, w, h): Rect) {
    match rot {
        0 => {
            for uy in y..y + h {
                let d = (uy - row0) * dw + x;
                dst[d..d + w].copy_from_slice(&src[uy * sw + x..uy * sw + x + w]);
            }
        }
        2 => {
            for uy in y..y + h {
                let d = (dh - 1 - uy - row0) * dw + dw - (x + w);
                let s = &src[uy * sw + x..uy * sw + x + w];
                for (d, s) in dst[d..d + w].iter_mut().rev().zip(s) {
                    *d = *s;
                }
            }
        }
        _ => {
            // Panel position of an upright pixel, relative to `dst`.
            let at = |ux: usize, uy: usize| {
                if rot == 1 { (ux - row0) * dw + dw - 1 - uy } else { (dh - 1 - ux - row0) * dw + uy }
            };
            let (xe, ye) = (x + w / 4 * 4, y + h / 4 * 4);
            let (sp, dp) = (src.as_ptr(), dst.as_mut_ptr());
            // Bands of BAND upright rows (so the pages they touch stay in the TLB), each
            // in strips 16 columns wide (16 panel rows), top to bottom in 4×4 blocks.
            for band in (y..ye).step_by(BAND) {
                let band_end = (band + BAND).min(ye);
                for sx in (x..xe).step_by(16) {
                    let sx1 = (sx + 16).min(xe);
                    for by in (band..band_end).step_by(4) {
                        for bx in (sx..sx1).step_by(4) {
                            // outs[j][i] = rows[i][j]. Rotation 1 reads the rows bottom-up so
                            // each panel row comes out in order (its columns run right to left).
                            let r = |i: usize| unsafe { sp.add((by + i) * sw + bx) };
                            let rows = if rot == 1 { [r(3), r(2), r(1), r(0)] } else { [r(0), r(1), r(2), r(3)] };
                            let fy = if rot == 1 { by + 3 } else { by };
                            let o = |j: usize| unsafe { dp.add(at(bx + j, fy)) };
                            unsafe { block4(rows, [o(0), o(1), o(2), o(3)]) };
                        }
                    }
                }
            }
            // Leftovers: the columns right of the blocks, then the rows below them.
            for uy in y..y + h {
                for ux in xe..x + w {
                    dst[at(ux, uy)] = src[uy * sw + ux];
                }
            }
            for uy in ye..y + h {
                for ux in x..xe {
                    dst[at(ux, uy)] = src[uy * sw + ux];
                }
            }
        }
    }
}

/// Transpose a 4×4 block: `outs[j][i] = rows[i][j]`.
#[cfg(target_arch = "aarch64")]
#[inline(always)]
unsafe fn block4(rows: [*const u32; 4], outs: [*mut u32; 4]) {
    use std::arch::aarch64::*;
    unsafe {
        let (a, b, c, d) = (vld1q_u32(rows[0]), vld1q_u32(rows[1]), vld1q_u32(rows[2]), vld1q_u32(rows[3]));
        let (ab0, ab1) = (vtrn1q_u32(a, b), vtrn2q_u32(a, b)); // a0 b0 a2 b2 | a1 b1 a3 b3
        let (cd0, cd1) = (vtrn1q_u32(c, d), vtrn2q_u32(c, d)); // c0 d0 c2 d2 | c1 d1 c3 d3
        let w = |v: uint32x4_t| vreinterpretq_u64_u32(v);
        let n = |v: uint64x2_t| vreinterpretq_u32_u64(v);
        vst1q_u32(outs[0], n(vtrn1q_u64(w(ab0), w(cd0))));
        vst1q_u32(outs[1], n(vtrn1q_u64(w(ab1), w(cd1))));
        vst1q_u32(outs[2], n(vtrn2q_u64(w(ab0), w(cd0))));
        vst1q_u32(outs[3], n(vtrn2q_u64(w(ab1), w(cd1))));
    }
}

#[cfg(not(target_arch = "aarch64"))]
#[inline(always)]
unsafe fn block4(rows: [*const u32; 4], outs: [*mut u32; 4]) {
    for j in 0..4 {
        for i in 0..4 {
            unsafe { *outs[j].add(i) = *rows[i].add(j) };
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Pixel by pixel, straight from the mapping in the module docs.
    fn reference(src: &[u32], sw: usize, sh: usize, dst: &mut [u32], rot: u8, (x, y, w, h): Rect) {
        let (pw, ph) = panel_size(sw, sh, rot);
        for uy in y..y + h {
            for ux in x..x + w {
                let (px, py) = match rot {
                    1 => (pw - 1 - uy, ux),
                    2 => (pw - 1 - ux, ph - 1 - uy),
                    3 => (uy, ph - 1 - ux),
                    _ => (ux, uy),
                };
                dst[py * pw + px] = src[uy * sw + ux];
            }
        }
    }

    #[test]
    fn matches_reference() {
        for &(sw, sh) in &[(37usize, 23usize), (64, 40), (480, 300)] {
            // Never 0, so written pixels can be told from untouched ones.
            let src: Vec<u32> = (0..sw * sh).map(|i| (i as u32).wrapping_mul(2654435761) | 1).collect();
            let rects = [(0, 0, sw, sh), (1, 2, 13, 7), (5, 3, 16, 16), (sw - 6, sh - 5, 6, 5), (3, 0, 1, sh), (0, 4, sw, 1)];
            for rot in 0..4u8 {
                for &r in &rects {
                    let mut a = vec![0u32; sw * sh];
                    let mut b = vec![0u32; sw * sh];
                    copy(&src, sw, sh, &mut a, rot, r);
                    reference(&src, sw, sh, &mut b, rot, r);
                    assert!(a == b, "rot {rot} rect {r:?} in {sw}x{sh}");
                    // The panel rectangle covers exactly what was written.
                    let (pw, _) = panel_size(sw, sh, rot);
                    let (px, py, pw2, ph2) = rect(r, rot, sw, sh);
                    for (i, v) in b.iter().enumerate() {
                        let inside = (px..px + pw2).contains(&(i % pw)) && (py..py + ph2).contains(&(i / pw));
                        assert_eq!(*v != 0, inside, "rect mapping rot {rot} rect {r:?}");
                    }
                }
            }
        }
    }

    #[test]
    fn parallel_matches_reference() {
        let (sw, sh) = (1920usize, 1200usize);
        let src: Vec<u32> = (0..sw * sh).map(|i| i as u32 ^ 0x9e37_79b9).collect();
        for rot in 0..4u8 {
            for &r in &[(0, 0, sw, sh), (7, 30, 1001, 333)] {
                let mut a = vec![0u32; sw * sh];
                let mut b = vec![0u32; sw * sh];
                copy(&src, sw, sh, &mut a, rot, r);
                reference(&src, sw, sh, &mut b, rot, r);
                assert!(a == b, "rot {rot} rect {r:?}");
            }
        }
    }
}
