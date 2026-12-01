//! The conversation, drawn through `platform::overlay` instead of Slint.
//!
//! Slint keeps the scroll logic (ChatScroll: drag, stick to the bottom) and its
//! own Bubble items stay in the tree but hidden while `T3State.direct` is on.
//! Here the same layout is rebuilt from the message model as column-major
//! pictures, and before every frame the overlay gets the chat's rectangle and
//! scroll offset. Keep the numbers in sync with ChatScroll / Bubble / StatusPill.

use super::text;
use super::{BG, BUBBLE};
use crate::platform::overlay::{self, Picture, Placed, View};
use crate::{AppState, T3Msg, T3State};
use slint::{ComponentHandle, Model as _, ModelRc, SharedString};
use std::cell::RefCell;
use std::collections::HashMap;
use std::rc::Rc;

const S: usize = 2;
const PAD: usize = 20 * S;
const PAD_R: usize = 26 * S;
const GAP: usize = 14 * S;
const RUNNING: [u8; 3] = [0x4f, 0x9d, 0xff];
const RUNNING_TEXT: [u8; 3] = [0x80, 0xbb, 0xff];

#[derive(Clone, Copy, PartialEq)]
enum Side {
    /// Assistant text (Bubble adds 2 px padding).
    Left,
    /// User bubble, right-aligned.
    Right,
    /// Status pill / note, flush with the padding.
    Flush,
    Detail,
}

struct Layout {
    msgs: ModelRc<T3Msg>,
    status: SharedString,
    width: usize,
    items: Rc<Vec<Placed>>,
    content_h: usize,
    work: Vec<WorkTarget>,
}

struct WorkTarget {
    rect: (usize, usize, usize, usize),
    id: String,
}

pub fn work_at(x: f32, y: f32) -> Option<String> {
    let point = |v: f32| (v * S as f32).round().max(0.0) as usize;
    let mut found = None;
    super::with_state(|state| {
        if !state.get_direct() || state.get_right() != "thread" { return; }
        let x = point(x);
        let y = point(y + state.get_chat_offset());
        LAYOUT.with(|layout| {
            let layout = layout.borrow();
            let Some(layout) = layout.as_ref().filter(|layout| layout.msgs == state.get_messages()) else { return; };
            found = layout.work.iter().find(|target| {
                let (left, top, width, height) = target.rect;
                (left..left + width).contains(&x) && (top..top + height).contains(&y)
            }).map(|target| target.id.clone());
        });
    });
    found
}

thread_local! {
    static LAYOUT: RefCell<Option<Layout>> = const { RefCell::new(None) };
    /// Pictures by (user, pending, text): polls rebuild the model, not the pictures.
    static PICS: RefCell<HashMap<(bool, bool, SharedString), Rc<Picture>>> = RefCell::new(HashMap::new());
}

fn rgb(c: [u8; 3]) -> u32 {
    (c[0] as u32) << 16 | (c[1] as u32) << 8 | c[2] as u32
}

fn mix(a: [u8; 3], b: [u8; 3], t: f32) -> [u8; 3] {
    let m = |x: u8, y: u8| (x as f32 * t + y as f32 * (1.0 - t)).round() as u8;
    [m(a[0], b[0]), m(a[1], b[1]), m(a[2], b[2])]
}

fn unpack(c: u32) -> [u8; 3] {
    [(c >> 16) as u8, (c >> 8) as u8, c as u8]
}

/// Copy an RGB buffer into `pic` at (x, y).
fn blit(pic: &mut Picture, x: usize, y: usize, src: &slint::SharedPixelBuffer<slint::Rgb8Pixel>) {
    let (sw, sh) = (src.width() as usize, src.height() as usize);
    let px = src.as_slice();
    for cx in 0..sw.min(pic.w.saturating_sub(x)) {
        let col = &mut pic.px[(x + cx) * pic.h..];
        for cy in 0..sh.min(pic.h.saturating_sub(y)) {
            let p = px[cy * sw + cx];
            col[y + cy] = (p.r as u32) << 16 | (p.g as u32) << 8 | p.b as u32;
        }
    }
}

/// Fill a rounded rectangle covering the whole picture, antialiased against `outside`.
fn rounded(w: usize, h: usize, r: f32, inside: [u8; 3], outside: [u8; 3]) -> Picture {
    let mut pic = Picture::new(w, h, rgb(inside));
    for x in 0..w {
        for y in 0..h {
            let (fx, fy) = (x as f32 + 0.5, y as f32 + 0.5);
            let cx = if fx < r { r } else if fx > w as f32 - r { w as f32 - r } else { continue };
            let cy = if fy < r { r } else if fy > h as f32 - r { h as f32 - r } else { continue };
            let d = ((fx - cx).powi(2) + (fy - cy).powi(2)).sqrt();
            let cover = (r - d + 0.5).clamp(0.0, 1.0);
            if cover < 1.0 {
                pic.px[x * h + y] = rgb(mix(inside, outside, cover));
            }
        }
    }
    pic
}

/// Stroke a chevron centred on (cx, cy): pointing down when `open`, else right.
/// Noto Sans has no ▸/▾, so the disclosure mark is drawn rather than typed.
fn chevron(pic: &mut Picture, cx: f32, cy: f32, size: f32, open: bool, fg: [u8; 3], bg: [u8; 3]) {
    let (a, b) = (size / 2.0, size / 4.0);
    let pts = if open {
        [(cx - a, cy - b), (cx, cy + b), (cx + a, cy - b)]
    } else {
        [(cx - b, cy - a), (cx + b, cy), (cx - b, cy + a)]
    };
    let half = 1.1 * S as f32;
    let dist = |px: f32, py: f32, (x0, y0): (f32, f32), (x1, y1): (f32, f32)| {
        let (dx, dy) = (x1 - x0, y1 - y0);
        let t = (((px - x0) * dx + (py - y0) * dy) / (dx * dx + dy * dy)).clamp(0.0, 1.0);
        ((px - x0 - t * dx).powi(2) + (py - y0 - t * dy).powi(2)).sqrt()
    };
    let x0 = (cx - a - half - 1.0).max(0.0) as usize;
    let y0 = (cy - a - half - 1.0).max(0.0) as usize;
    for x in x0..((cx + a + half + 2.0) as usize).min(pic.w) {
        for y in y0..((cy + a + half + 2.0) as usize).min(pic.h) {
            let (fx, fy) = (x as f32 + 0.5, y as f32 + 0.5);
            let d = dist(fx, fy, pts[0], pts[1]).min(dist(fx, fy, pts[1], pts[2]));
            let cover = (half - d + 0.5).clamp(0.0, 1.0);
            if cover > 0.0 {
                pic.px[x * pic.h + y] = rgb(mix(fg, bg, cover));
            }
        }
    }
}

fn dim(pic: &mut Picture) {
    for p in pic.px.iter_mut() {
        *p = rgb(mix(unpack(*p), BG, 0.6));
    }
}

fn message_picture(m: &T3Msg) -> Option<(Side, Rc<Picture>)> {
    let side = if m.detail { Side::Detail } else if m.user { Side::Right } else { Side::Left };
    let cache_key = if m.photo {
        format!("image:{}", m.key).into()
    } else if !m.activity_key.is_empty() {
        format!("work:{}:{}", m.expanded, m.text).into()
    } else if m.section_label {
        format!("work-section:{}", m.text).into()
    } else {
        m.text.clone()
    };
    let key = (m.user, m.pending, cache_key);
    if let Some(p) = PICS.with(|c| c.borrow().get(&key).cloned()) {
        return Some((side, p));
    }
    if !m.activity_key.is_empty() || m.section_label {
        let header = !m.activity_key.is_empty();
        let accent = [0x9d, 0xe7, 0xd5];
        let bg = if header { [0x1b, 0x26, 0x2c] } else { BG };
        let style = text::Style { fg: accent, bg, width: 690, size: 13.0 * S as f32, bold: true };
        let buffer = text::render(&m.text, &style)?;
        let w = buffer.width() as usize;
        let h = buffer.height() as usize;
        // Header chip: 14 px padding, 10 px chevron, 8 px gap, text, 14 px padding.
        let icon = if header { 18 * S } else { 0 };
        let mut pic = if header {
            rounded(w + icon + 28 * S, 38 * S, 11.0 * S as f32, bg, BG)
        } else {
            Picture::new(w, h, rgb(BG))
        };
        if header {
            let (cx, cy) = ((14 * S + 5 * S) as f32, pic.h as f32 / 2.0);
            chevron(&mut pic, cx, cy, 10.0 * S as f32, m.expanded, accent, bg);
        }
        let top = pic.h.saturating_sub(h) / 2;
        blit(&mut pic, if header { 14 * S + icon } else { 0 }, top, &buffer);
        let pic = Rc::new(pic);
        PICS.with(|cache| cache.borrow_mut().insert(key, pic.clone()));
        return Some((side, pic));
    }
    let buf = if m.has_img { m.img.to_rgb8() } else { None };
    let buf = buf.or_else(|| super::render_message(m.user, &m.text))?;
    let (w, h) = (buf.width() as usize, buf.height() as usize);
    let mut pic = if m.photo {
        let mut p = Picture::new(w, h, rgb(BG));
        blit(&mut p, 0, 0, &buf);
        p
    } else if m.user {
        // Bubble: 16 / 10 px padding, radius 18 (logical).
        let mut p = rounded(w + 32 * S, h + 20 * S, 18.0 * S as f32, BUBBLE, BG);
        blit(&mut p, 16 * S, 10 * S, &buf);
        p
    } else {
        let mut p = Picture::new(w, h, rgb(BG));
        blit(&mut p, 0, 0, &buf);
        p
    };
    if m.pending {
        dim(&mut pic);
    }
    let pic = Rc::new(pic);
    PICS.with(|c| {
        let mut c = c.borrow_mut();
        if c.len() > 400 {
            c.clear();
        }
        c.insert(key, pic.clone());
    });
    Some((side, pic))
}

/// The "Agent is working…" pill (StatusPill: 24 px tall, dot at 10, label at 22).
fn running_pill() -> Rc<Picture> {
    thread_local! {
        static PILL: Rc<Picture> = {
            let bg = mix(RUNNING, BG, 0.16);
            let style = text::Style { fg: RUNNING_TEXT, bg, width: 600, size: 12.0 * S as f32, bold: true };
            let label = text::render("Agent is working…", &style).expect("label");
            let (lw, lh) = (label.width() as usize, label.height() as usize);
            let h = 24 * S;
            let mut p = rounded(22 * S + lw + 8 * S, h, h as f32 / 2.0, bg, BG);
            let dot = rounded(7 * S, 7 * S, 3.5 * S as f32, RUNNING, bg);
            let dy = (h - dot.h) / 2;
            for x in 0..dot.w {
                for y in 0..dot.h {
                    p.px[(10 * S + x) * p.h + dy + y] = dot.px[x * dot.h + y];
                }
            }
            blit(&mut p, 22 * S, (h.saturating_sub(lh)) / 2, &label);
            Rc::new(p)
        };
    }
    PILL.with(Rc::clone)
}

fn build(msgs: &ModelRc<T3Msg>, status: &str, width: usize) -> (Rc<Vec<Placed>>, usize, Vec<WorkTarget>) {
    let content_w = width.saturating_sub(PAD + PAD_R).min(740 * S);
    let left = (width.saturating_sub(content_w + PAD + PAD_R)) / 2 + PAD;
    let mut rows: Vec<_> = (0..msgs.row_count()).filter_map(|i| msgs.row_data(i)).filter_map(|m| {
        message_picture(&m).map(|(side, pic)| (side, pic, m.activity_key, m.detail))
    }).collect();
    if status == "running" {
        rows.push((Side::Flush, running_pill(), SharedString::default(), false));
    }
    let mut y = PAD;
    let mut items = Vec::with_capacity(rows.len());
    let mut work = Vec::new();
    let mut last_detail = false;
    for (side, pic, key, detail) in rows {
        if detail { y = y.saturating_sub(GAP / 2); }
        if last_detail && !detail { y += 3 * S; }
        let x = match side {
            Side::Right => (left + content_w).saturating_sub(pic.w).max(left),
            Side::Left => left + 2 * S,
            Side::Flush => left,
            Side::Detail => left + 18 * S,
        }.min(width.saturating_sub(pic.w.min(width)));
        let h = pic.h;
        if !key.is_empty() {
            work.push(WorkTarget { rect: (x, y, pic.w, h), id: key.to_string() });
        }
        items.push(Placed { x, y, pic });
        y += h + GAP;
        last_detail = detail;
    }
    let content_h = if items.is_empty() { 0 } else { y - GAP + PAD };
    (Rc::new(items), content_h, work)
}

/// Runs before every frame (platform::overlay hook).
pub fn hook() {
    super::with_ui(|ui| {
        let s = ui.global::<T3State>();
        let right = s.get_right();
        let chat = ui.global::<AppState>().get_current() == "t3" && (right == "thread" || right == "new");
        let msgs = s.get_messages();
        let direct = chat && msgs.row_count() > 0;
        if s.get_direct() != direct {
            s.set_direct(direct);
        }
        let px = |l: f32| (l * S as f32).round().max(0.0) as usize;
        let (x, y, w, h) = (px(s.get_chat_x()), px(s.get_chat_y()), px(s.get_chat_w()), px(s.get_chat_h()));
        if !direct || w == 0 || h == 0 {
            overlay::set(None);
            return;
        }
        let status: SharedString = if right == "thread" { s.get_status() } else { SharedString::default() };
        let (items, content_h) = LAYOUT.with(|l| {
            let mut l = l.borrow_mut();
            let fresh = l.as_ref().is_some_and(|l| l.msgs == msgs && l.status == status && l.width == w);
            if !fresh {
                let (items, content_h, work) = build(&msgs, &status, w);
                *l = Some(Layout { msgs: msgs.clone(), status: status.clone(), width: w, items, content_h, work });
            }
            let l = l.as_ref().unwrap();
            (l.items.clone(), l.content_h)
        });
        let logical_h = content_h as f32 / S as f32;
        if (s.get_direct_h() - logical_h).abs() > 0.1 {
            s.set_direct_h(logical_h);
        }
        let bg = rgb(BG);
        let bar = rgb(mix([255, 255, 255], BG, 0x28 as f32 / 255.0));
        overlay::set(Some(View { rect: (x, y, w, h), offset: px(s.get_chat_offset()), content_h, bg, bar, items }));
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn bubble_corners() {
        let p = rounded(40, 30, 10.0, [255, 255, 255], [0, 0, 0]);
        assert_eq!(p.px[0], 0); // corner outside
        assert_eq!(p.px[20 * 30 + 15], 0xffffff); // middle inside
    }
}
