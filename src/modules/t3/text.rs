//! Conversation text, pre-rendered. Slint's software renderer re-rasterizes every
//! glyph of a scrolled text area each frame (a full chat = ~100 ms per frame on the
//! tablet). So each message is laid out and drawn once, here, into an opaque RGB
//! image at exactly its on-screen pixel size; scrolling then only copies pixels.
//!
//! Noto Sans (and DejaVu Sans Mono for code), no shaping: a character the font
//! lacks (emoji, Arabic, CJK) is drawn as a small box.

use slint::{Rgb8Pixel, SharedPixelBuffer};
use std::collections::HashMap;
use std::sync::{Mutex, OnceLock};

const FONT: &[u8] = include_bytes!("../../../assets/fonts/NotoSans-Regular.ttf");
const BOLD: &[u8] = include_bytes!("../../../assets/fonts/NotoSans-Bold.ttf");
/// 15 logical px at 2x: the conversation text.
pub const PX: f32 = 30.0;

pub struct Style {
    pub fg: [u8; 3],
    pub bg: [u8; 3],
    /// Wrap width in physical pixels.
    pub width: usize,
    /// Font size in physical pixels; lines are 1.4 × this.
    pub size: f32,
    pub bold: bool,
}

impl Style {
    pub fn text(fg: [u8; 3], bg: [u8; 3], width: usize) -> Self {
        Style { fg, bg, width, size: PX, bold: false }
    }
}

struct Glyph {
    w: usize,
    h: usize,
    xmin: i32,
    ymin: i32,
    advance: f32,
    bitmap: Vec<u8>,
}

struct Fonts {
    regular: fontdue::Font,
    bold: fontdue::Font,
    mono: fontdue::Font,
    glyphs: Mutex<HashMap<(u8, u32, char), std::sync::Arc<Glyph>>>,
}

fn fonts() -> &'static Fonts {
    static F: OnceLock<Fonts> = OnceLock::new();
    F.get_or_init(|| {
        let load = |b: &[u8]| fontdue::Font::from_bytes(b, fontdue::FontSettings { scale: PX, ..Default::default() }).expect("font");
        Fonts {
            regular: load(FONT),
            bold: load(BOLD),
            mono: load(crate::modules::terminal::FONT),
            glyphs: Mutex::new(HashMap::new()),
        }
    })
}

#[derive(Clone, Copy)]
struct Face {
    bold: bool,
    mono: bool,
    size: f32,
}

impl Face {
    fn font(self) -> &'static fontdue::Font {
        if self.mono { &fonts().mono } else if self.bold { &fonts().bold } else { &fonts().regular }
    }
    fn ascent(self) -> f32 {
        self.font().horizontal_line_metrics(self.size).map(|m| m.ascent).unwrap_or(self.size * 0.9)
    }
    fn line(self) -> usize {
        (self.size * 1.4).round() as usize
    }
    /// A character the font has: itself, else a box (or "?").
    fn fallback(self, c: char) -> char {
        let f = self.font();
        if c == '\n' || f.lookup_glyph_index(c) != 0 {
            c
        } else if f.lookup_glyph_index('\u{25A1}') != 0 {
            '\u{25A1}'
        } else {
            '?'
        }
    }
    fn glyph(self, c: char) -> std::sync::Arc<Glyph> {
        let key = (self.mono as u8 * 2 + self.bold as u8, self.size.to_bits(), c);
        if let Some(g) = fonts().glyphs.lock().unwrap().get(&key) {
            return g.clone();
        }
        let (m, bitmap) = self.font().rasterize(c, self.size);
        let g = std::sync::Arc::new(Glyph { w: m.width, h: m.height, xmin: m.xmin, ymin: m.ymin, advance: m.advance_width, bitmap });
        fonts().glyphs.lock().unwrap().insert(key, g.clone());
        g
    }
}

/// Greedy word wrap. Returns lines of text (no trailing spaces).
fn wrap(face: Face, text: &str, width: f32) -> Vec<String> {
    let adv = |s: &str| s.chars().map(|c| face.glyph(c).advance).sum::<f32>();
    let space = face.glyph(' ').advance;
    let mut lines = Vec::new();
    for para in text.split('\n') {
        let para = para.replace('\t', "    ");
        // Keep leading indentation (bullets, code).
        let indent: String = para.chars().take_while(|c| *c == ' ').collect();
        let mut line = indent.clone();
        let mut line_w = adv(&indent);
        let mut empty = true;
        for word in para.split(' ').filter(|w| !w.is_empty()) {
            let ww = adv(word);
            if !empty && line_w + space + ww > width {
                lines.push(std::mem::take(&mut line));
                line = indent.clone();
                line_w = adv(&indent);
                empty = true;
            }
            if ww > width - line_w {
                // A word longer than the line: split it.
                for c in word.chars() {
                    let a = face.glyph(c).advance;
                    if line_w + a > width && !line.trim().is_empty() {
                        lines.push(std::mem::take(&mut line));
                        line_w = 0.0;
                    }
                    line.push(c);
                    line_w += a;
                }
                empty = false;
                continue;
            }
            if !empty {
                line.push(' ');
                line_w += space;
            }
            line.push_str(word);
            line_w += ww;
            empty = false;
        }
        lines.push(line);
    }
    while lines.last().is_some_and(|l| l.trim().is_empty()) {
        lines.pop();
    }
    lines
}

/// Draw `text` wrapped to `style.width`. The image is as wide as the longest line
/// (so user bubbles hug their text) and opaque in `style.bg`.
pub fn render(text: &str, style: &Style) -> Option<SharedPixelBuffer<Rgb8Pixel>> {
    if text.is_empty() {
        return None;
    }
    let face = Face { bold: style.bold, mono: false, size: style.size };
    let text: String = text.chars().map(|c| if c == '\t' { c } else { face.fallback(c) }).collect();
    let line_h = face.line();
    let lines = wrap(face, &text, style.width as f32);
    let widths: Vec<f32> = lines.iter().map(|l| l.chars().map(|c| face.glyph(c).advance).sum()).collect();
    let w = (widths.iter().cloned().fold(0.0, f32::max).ceil() as usize + 2).min(style.width).max(2);
    // Even sizes: the image is shown at half its pixel size, unscaled.
    let w = w + (w & 1);
    let mut h = lines.len().max(1) * line_h + (line_h / 7);
    h += h & 1;
    let mut buf = SharedPixelBuffer::<Rgb8Pixel>::new(w as u32, h as u32);
    let [br, bgc, bb] = style.bg;
    let [fr, fg, fb] = style.fg;
    let px = buf.make_mut_slice();
    for p in px.iter_mut() {
        *p = Rgb8Pixel { r: br, g: bgc, b: bb };
    }
    let ascent = face.ascent();
    for (i, line) in lines.iter().enumerate() {
        let base = (i * line_h) as f32 + ascent + (line_h as f32 - style.size) / 2.0;
        let mut x = 0.0f32;
        for c in line.chars() {
            let g = face.glyph(c);
            draw_glyph(px, w, h, &g, x, base, [fr, fg, fb]);
            x += g.advance;
        }
    }
    Some(buf)
}

/// Blend one glyph (pen at x, baseline) over the opaque pixels of a w×h buffer.
fn draw_glyph(px: &mut [Rgb8Pixel], w: usize, h: usize, g: &Glyph, x: f32, base: f32, fg: [u8; 3]) {
    let gx = (x + g.xmin as f32).round() as i32;
    let gy = (base - g.h as f32 - g.ymin as f32).round() as i32;
    for row in 0..g.h {
        let y = gy + row as i32;
        if y < 0 || y as usize >= h {
            continue;
        }
        for col in 0..g.w {
            let cx = gx + col as i32;
            if cx < 0 || cx as usize >= w {
                continue;
            }
            let a = g.bitmap[row * g.w + col] as u32;
            if a == 0 {
                continue;
            }
            let p = &mut px[y as usize * w + cx as usize];
            let mix = |f: u8, b: u8| ((f as u32 * a + b as u32 * (255 - a)) / 255) as u8;
            *p = Rgb8Pixel { r: mix(fg[0], p.r), g: mix(fg[1], p.g), b: mix(fg[2], p.b) };
        }
    }
}

/// Monospace text in per-character colours, for code. Lines break at the
/// width (at a space in the second half of the line when there is one) and
/// keep every space. Returns None for empty input.
pub fn render_code(spans: &[(String, [u8; 3])], bg: [u8; 3], width: usize, size: f32) -> Option<SharedPixelBuffer<Rgb8Pixel>> {
    let face = Face { bold: false, mono: true, size };
    let mut lines: Vec<Vec<(char, [u8; 3])>> = vec![Vec::new()];
    for (text, color) in spans {
        for c in text.chars() {
            match c {
                '\n' => lines.push(Vec::new()),
                '\t' => lines.last_mut().unwrap().extend([(' ', *color); 4]),
                '\r' => {}
                c => lines.last_mut().unwrap().push((face.fallback(c), *color)),
            }
        }
    }
    while lines.last().is_some_and(|l| l.iter().all(|(c, _)| *c == ' ')) {
        lines.pop();
    }
    if lines.is_empty() {
        return None;
    }
    let advance = face.glyph('M').advance;
    let cols = ((width as f32 / advance) as usize).max(8);
    let mut rows: Vec<&[(char, [u8; 3])]> = Vec::new();
    for line in &lines {
        let mut rest = line.as_slice();
        while rest.len() > cols {
            let cut = rest[cols / 2..=cols].iter().rposition(|(c, _)| *c == ' ').map(|i| cols / 2 + i + 1).unwrap_or(cols);
            rows.push(&rest[..cut]);
            rest = &rest[cut..];
        }
        rows.push(rest);
    }
    let longest = rows.iter().map(|r| r.len()).max().unwrap_or(0);
    let line_h = face.line();
    let mut w = ((longest as f32 * advance).ceil() as usize + 2).clamp(2, width.max(2));
    w += w & 1;
    let mut h = rows.len() * line_h + line_h / 7;
    h += h & 1;
    let mut buf = SharedPixelBuffer::<Rgb8Pixel>::new(w as u32, h as u32);
    let px = buf.make_mut_slice();
    px.fill(Rgb8Pixel { r: bg[0], g: bg[1], b: bg[2] });
    let ascent = face.ascent();
    for (i, row) in rows.iter().enumerate() {
        let base = (i * line_h) as f32 + ascent + (line_h as f32 - size) / 2.0;
        for (j, (c, color)) in row.iter().enumerate() {
            if *c != ' ' {
                draw_glyph(px, w, h, &face.glyph(*c), j as f32 * advance, base, *color);
            }
        }
    }
    Some(buf)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn wraps() {
        let f = Face { bold: false, mono: false, size: PX };
        let lines = wrap(f, "one two three four five six seven", 200.0);
        assert!(lines.len() > 1);
        assert!(lines.iter().all(|l| !l.ends_with(' ')));
        assert_eq!(wrap(f, "a\n\nb", 500.0), vec!["a", "", "b"]);
    }

    #[test]
    fn renders() {
        let s = Style::text([255, 255, 255], [0, 0, 0], 400);
        let b = render("Hello world, this is a longer line that wraps.", &s).unwrap();
        assert!(b.width() <= 400 && b.width() % 2 == 0 && b.height() % 2 == 0);
        assert!(render("emoji 🙂", &s).is_some());
    }

    #[test]
    fn code_wraps_and_keeps_colors() {
        let red = [255, 0, 0];
        let spans = vec![("echo".to_owned(), red), (" hello   world ".repeat(20), [0, 255, 0])];
        let b = render_code(&spans, [0, 0, 0], 400, 26.0).unwrap();
        assert!(b.width() <= 400 && b.height() > 26 * 3);
        assert!(b.as_slice().iter().any(|p| p.r > 200 && p.g < 60));
        assert!(render_code(&[("  \n ".into(), red)], [0; 3], 400, 26.0).is_none());
    }
}
