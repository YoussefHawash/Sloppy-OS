//! Terminal module: a login shell on a pseudo-terminal, parsed with `vt100` and
//! drawn into an image with a bundled monospace font.

use crate::platform::power::ScreenPower;
use crate::{AppWindow, TermState};
use slint::{ComponentHandle, Image, Model, ModelRc, Rgb8Pixel, SharedPixelBuffer, VecModel};
use std::cell::RefCell;
use std::collections::HashMap;
use std::fs::File;
use std::io::{Read, Write};
use std::os::fd::{AsRawFd, FromRawFd, OwnedFd};
use std::os::unix::process::CommandExt;
use std::process::{Child, Command};
use std::num::NonZero;
use std::rc::Rc;
use std::time::Duration;

fn nz(v: u16) -> NonZero<u16> {
    NonZero::new(v.max(1)).unwrap()
}

pub(crate) const FONT: &[u8] = include_bytes!("../../../assets/fonts/DejaVuSansMono.ttf");
const FONT_BOLD: &[u8] = include_bytes!("../../../assets/fonts/DejaVuSansMono-Bold.ttf");
/// Font size in physical pixels (13 logical at 2x).
const FONT_PX: f32 = 26.0;
const SCROLLBACK: usize = 5000;
const BG: [u8; 3] = [0x08, 0x0b, 0x0f];
const FG: [u8; 3] = [0xe6, 0xe6, 0xea];

struct Glyph {
    xmin: i32,
    ymin: i32,
    w: usize,
    h: usize,
    bitmap: Vec<u8>,
}

struct Term {
    parser: vt100::Parser,
    pty: Option<File>,
    child: Option<Child>,
    rows: u16,
    cols: u16,
    px_w: usize,
    px_h: usize,
    font: fontdue::Font,
    bold: fontdue::Font,
    cell_w: usize,
    cell_h: usize,
    ascent: i32,
    glyphs: HashMap<(char, bool), Glyph>,
    render_pending: bool,
    /// One image per terminal row; only rows whose content changed are redrawn,
    /// so typing repaints one row instead of the whole terminal area.
    row_images: Rc<VecModel<Image>>,
    /// What each row image currently shows (see `row_key`).
    row_keys: Vec<Vec<u8>>,
}

thread_local! {
    static SCREEN_ON: std::cell::Cell<bool> = const { std::cell::Cell::new(true) };
    static TERM: RefCell<Option<Term>> = const { RefCell::new(None) };
    static UI: RefCell<Option<slint::Weak<AppWindow>>> = const { RefCell::new(None) };
    /// Command line typed into the shell as soon as it has started (see `run_command`).
    static PENDING: RefCell<Option<String>> = const { RefCell::new(None) };
}

/// Type `line` + Enter into the shell (other modules use it, e.g. Smart Home's SSH
/// button). If no shell runs yet, it is typed once the Terminal page starts one.
pub fn run_command(line: &str) {
    let line = format!("{line}\r");
    TERM.with(|t| match t.borrow_mut().as_mut() {
        Some(t) if t.pty.is_some() => t.write(line.as_bytes()),
        _ => PENDING.with(|p| *p.borrow_mut() = Some(line)),
    });
}

pub struct Handle;

impl Handle {
    pub fn opened(&self) {
        TERM.with(|t| {
            if let Some(t) = t.borrow_mut().as_mut() {
                if t.pty.is_none() && t.cols > 0 && t.child.is_none() {
                    t.spawn();
                }
            }
        });
        // The page becomes current right after this call; draw once it is.
        slint::Timer::single_shot(Duration::from_millis(1), schedule_render);
    }
}

fn palette(i: u8) -> [u8; 3] {
    const BASE: [[u8; 3]; 16] = [
        [0x1e, 0x1e, 0x24], [0xe5, 0x48, 0x4d], [0x46, 0xc7, 0x6e], [0xe5, 0xc0, 0x4d],
        [0x4c, 0x8d, 0xf6], [0xb1, 0x6c, 0xea], [0x3c, 0xc6, 0xd0], [0xd0, 0xd0, 0xd8],
        [0x5c, 0x5c, 0x6a], [0xff, 0x6b, 0x70], [0x6e, 0xe7, 0x8f], [0xff, 0xdd, 0x6b],
        [0x7a, 0xae, 0xff], [0xd2, 0x95, 0xff], [0x6a, 0xe5, 0xee], [0xff, 0xff, 0xff],
    ];
    match i {
        0..=15 => BASE[i as usize],
        16..=231 => {
            let i = i - 16;
            let v = |c: u8| if c == 0 { 0 } else { 55 + c * 40 };
            [v(i / 36), v((i / 6) % 6), v(i % 6)]
        }
        _ => {
            let g = 8 + (i - 232) * 10;
            [g, g, g]
        }
    }
}

fn color(c: vt100::Color, default: [u8; 3], bold: bool) -> [u8; 3] {
    match c {
        vt100::Color::Default => default,
        // Bold text in one of the 8 base colours uses the bright variant, like xterm.
        vt100::Color::Idx(i) if bold && i < 8 => palette(i + 8),
        vt100::Color::Idx(i) => palette(i),
        vt100::Color::Rgb(r, g, b) => [r, g, b],
    }
}

impl Term {
    fn new() -> Self {
        let settings = fontdue::FontSettings { scale: FONT_PX, ..Default::default() };
        let font = fontdue::Font::from_bytes(FONT, settings).expect("terminal font");
        let bold = fontdue::Font::from_bytes(FONT_BOLD, settings).expect("terminal bold font");
        let m = font.metrics('M', FONT_PX);
        let lm = font.horizontal_line_metrics(FONT_PX).expect("line metrics");
        Self {
            parser: vt100::Parser::new(nz(24), nz(80), SCROLLBACK),
            pty: None,
            child: None,
            rows: 0,
            cols: 0,
            px_w: 0,
            px_h: 0,
            cell_w: m.advance_width.ceil() as usize,
            cell_h: (lm.ascent - lm.descent + lm.line_gap).ceil() as usize,
            ascent: lm.ascent.round() as i32,
            font,
            bold,
            glyphs: HashMap::new(),
            render_pending: false,
            row_images: Rc::new(VecModel::default()),
            row_keys: Vec::new(),
        }
    }

    fn resize(&mut self, px_w: usize, px_h: usize) {
        if px_w == self.px_w && px_h == self.px_h {
            return;
        }
        self.px_w = px_w;
        self.px_h = px_h;
        let cols = (px_w / self.cell_w).max(10) as u16;
        let rows = (px_h / self.cell_h).max(3) as u16;
        if cols != self.cols || rows != self.rows {
            self.cols = cols;
            self.rows = rows;
            self.parser.screen_mut().set_size(nz(rows), nz(cols));
            self.set_winsize();
        }
    }

    fn set_winsize(&self) {
        if let Some(pty) = &self.pty {
            let ws = libc::winsize {
                ws_row: self.rows,
                ws_col: self.cols,
                ws_xpixel: (self.cols as usize * self.cell_w) as u16,
                ws_ypixel: (self.rows as usize * self.cell_h) as u16,
            };
            unsafe { libc::ioctl(pty.as_raw_fd(), libc::TIOCSWINSZ, &ws) };
        }
    }

    fn spawn(&mut self) {
        let (mut master, mut slave) = (0, 0);
        let ws = libc::winsize { ws_row: self.rows, ws_col: self.cols, ws_xpixel: 0, ws_ypixel: 0 };
        if unsafe { libc::openpty(&mut master, &mut slave, std::ptr::null_mut(), std::ptr::null(), &ws) } != 0 {
            eprintln!("terminal: openpty failed: {}", std::io::Error::last_os_error());
            return;
        }
        unsafe { libc::fcntl(master, libc::F_SETFD, libc::FD_CLOEXEC) };
        let master = unsafe { File::from_raw_fd(master) };
        let slave = unsafe { OwnedFd::from_raw_fd(slave) };

        let shell = std::env::var("SHELL").unwrap_or_else(|_| "/bin/bash".into());
        let home = std::env::var("HOME").unwrap_or_else(|_| "/".into());
        let mut cmd = Command::new(&shell);
        cmd.arg("-l")
            .current_dir(&home)
            .env("TERM", "xterm-256color")
            .env("COLORTERM", "truecolor")
            .env_remove("DECK_ROTATION")
            .stdin(slave.try_clone().expect("dup pty"))
            .stdout(slave.try_clone().expect("dup pty"))
            .stderr(slave);
        unsafe {
            cmd.pre_exec(|| {
                // New session with the pty as controlling terminal, so job control and Ctrl-C work.
                if libc::setsid() < 0 || libc::ioctl(0, libc::TIOCSCTTY, 0) < 0 {
                    return Err(std::io::Error::last_os_error());
                }
                Ok(())
            });
        }
        let child = match cmd.spawn() {
            Ok(c) => c,
            Err(e) => {
                eprintln!("terminal: cannot start {shell}: {e}");
                return;
            }
        };
        eprintln!("terminal: started {shell} (pid {}) {}x{}", child.id(), self.cols, self.rows);

        let mut reader = master.try_clone().expect("dup pty");
        self.pty = Some(master);
        self.child = Some(child);
        self.parser = vt100::Parser::new(nz(self.rows), nz(self.cols), SCROLLBACK);
        set_exited(false);
        if let Some(line) = PENDING.with(|p| p.borrow_mut().take()) {
            self.write(line.as_bytes());
        }

        std::thread::spawn(move || {
            let mut buf = vec![0u8; 16384];
            loop {
                match reader.read(&mut buf) {
                    Ok(0) | Err(_) => break, // EIO when the shell exits
                    Ok(n) => {
                        let data = buf[..n].to_vec();
                        let _ = slint::invoke_from_event_loop(move || {
                            TERM.with(|t| {
                                if let Some(t) = t.borrow_mut().as_mut() {
                                    t.parser.process(&data);
                                }
                            });
                            schedule_render();
                        });
                    }
                }
            }
            let _ = slint::invoke_from_event_loop(|| {
                TERM.with(|t| {
                    if let Some(t) = t.borrow_mut().as_mut() {
                        t.pty = None;
                        if let Some(mut c) = t.child.take() {
                            let _ = c.wait();
                        }
                    }
                });
                set_exited(true);
            });
        });
    }

    fn write(&mut self, bytes: &[u8]) {
        if let Some(pty) = &mut self.pty {
            let _ = pty.write_all(bytes);
        }
    }

    fn key(&mut self, text: &str, special: &str, ctrl: bool, alt: bool) {
        let app = self.parser.screen().application_cursor();
        let arrow = |c: char| if app { format!("\x1bO{c}") } else { format!("\x1b[{c}") };
        let mut out: Vec<u8> = match special {
            "esc" => b"\x1b".to_vec(),
            "tab" => b"\t".to_vec(),
            "enter" => b"\r".to_vec(),
            "bksp" => b"\x7f".to_vec(),
            "del" => b"\x1b[3~".to_vec(),
            "up" => arrow('A').into_bytes(),
            "down" => arrow('B').into_bytes(),
            "right" => arrow('C').into_bytes(),
            "left" => arrow('D').into_bytes(),
            "home" => arrow('H').into_bytes(),
            "end" => arrow('F').into_bytes(),
            "pgup" => b"\x1b[5~".to_vec(),
            "pgdn" => b"\x1b[6~".to_vec(),
            _ => {
                let mut chars = text.chars();
                match (ctrl, chars.next(), chars.next()) {
                    (true, Some(c), None) => {
                        let b = match c.to_ascii_lowercase() {
                            c @ 'a'..='z' => c as u8 - b'a' + 1,
                            '@' | ' ' | '2' => 0,
                            '[' | '3' => 27,
                            '\\' | '4' => 28,
                            ']' | '5' => 29,
                            '^' | '6' => 30,
                            '_' | '-' | '7' => 31,
                            '?' | '8' => 127,
                            _ => c as u8,
                        };
                        vec![b]
                    }
                    _ => text.as_bytes().to_vec(),
                }
            }
        };
        if alt {
            out.insert(0, 0x1b);
        }
        // Typing jumps back to the live screen.
        if self.parser.screen().scrollback() > 0 {
            self.parser.screen_mut().set_scrollback(0);
            schedule_render();
        }
        self.write(&out);
    }

    fn scroll(&mut self, lines: i32) {
        let cur = self.parser.screen().scrollback() as i64;
        let next = (cur + lines as i64).clamp(0, SCROLLBACK as i64) as usize;
        self.parser.screen_mut().set_scrollback(next);
    }

    fn glyph(&mut self, c: char, bold: bool) -> &Glyph {
        let font = if bold { &self.bold } else { &self.font };
        self.glyphs.entry((c, bold)).or_insert_with(|| {
            let (m, bitmap) = font.rasterize(c, FONT_PX);
            Glyph { xmin: m.xmin, ymin: m.ymin, w: m.width, h: m.height, bitmap }
        })
    }

    fn show_cursor(&self) -> bool {
        let sc = self.parser.screen();
        sc.scrollback() == 0 && !sc.hide_cursor() && self.pty.is_some()
    }

    /// Everything that affects how row `r` looks, to skip redrawing unchanged rows.
    fn row_key(&self, r: u16, cursor_col: Option<u16>) -> Vec<u8> {
        let sc = self.parser.screen();
        let mut k = Vec::with_capacity(self.cols as usize * 4 + 16);
        k.extend_from_slice(&(self.px_w as u32).to_le_bytes());
        k.extend_from_slice(&cursor_col.map_or(u16::MAX, |c| c).to_le_bytes());
        let col = |k: &mut Vec<u8>, c: vt100::Color| match c {
            vt100::Color::Default => k.push(0),
            vt100::Color::Idx(i) => k.extend_from_slice(&[1, i]),
            vt100::Color::Rgb(r, g, b) => k.extend_from_slice(&[2, r, g, b]),
        };
        for c in 0..self.cols {
            let Some(cell) = sc.cell(r, c) else { continue };
            k.extend_from_slice(cell.contents().as_bytes());
            k.push(0xff); // not valid UTF-8: separates cells
            k.push(cell.bold() as u8 | (cell.inverse() as u8) << 1 | (cell.underline() as u8) << 2 | (cell.is_wide() as u8) << 3);
            col(&mut k, cell.fgcolor());
            col(&mut k, cell.bgcolor());
        }
        k
    }

    /// Redraws the rows that changed. Returns false if nothing did.
    fn render(&mut self) -> bool {
        let rows = self.rows as usize;
        if self.row_keys.len() != rows {
            self.row_keys = vec![Vec::new(); rows];
            let blank = Image::default();
            self.row_images.set_vec(vec![blank; rows]);
        }
        let (cur_r, cur_c) = self.parser.screen().cursor_position();
        let show_cursor = self.show_cursor();
        let mut changed = false;
        for r in 0..self.rows {
            let cursor = (show_cursor && r == cur_r).then_some(cur_c);
            let key = self.row_key(r, cursor);
            if key == self.row_keys[r as usize] {
                continue;
            }
            let img = self.render_row(r, cursor);
            self.row_keys[r as usize] = key;
            self.row_images.set_row_data(r as usize, img);
            changed = true;
        }
        changed
    }

    fn render_row(&mut self, r: u16, cursor: Option<u16>) -> Image {
        let (cw, ch) = (self.cell_w, self.cell_h);
        let (w, h) = (self.px_w.max(1), ch);
        let mut px = SharedPixelBuffer::<Rgb8Pixel>::new(w as u32, h as u32);
        let buf = px.make_mut_slice();
        buf.fill(Rgb8Pixel { r: BG[0], g: BG[1], b: BG[2] });

        for c in 0..self.cols {
            // Copy what we need so the glyph cache can be borrowed mutably below.
            let (chr, bold, fgc, bgc, inverse, wide, under) = {
                let Some(cell) = self.parser.screen().cell(r, c) else { continue };
                if cell.is_wide_continuation() {
                    continue;
                }
                (cell.contents().chars().next(), cell.bold(), cell.fgcolor(), cell.bgcolor(), cell.inverse(), cell.is_wide(), cell.underline())
            };
            let mut fg = color(fgc, FG, bold);
            let mut bg = color(bgc, BG, false);
            let is_cursor = cursor == Some(c);
            if inverse ^ is_cursor {
                std::mem::swap(&mut fg, &mut bg);
                if is_cursor && !inverse && bgc == vt100::Color::Default {
                    bg = [0xd0, 0xd0, 0xd8];
                    fg = BG;
                }
            }
            let span = if wide { 2 } else { 1 };
            let x0 = c as usize * cw;
            if bg != BG {
                for y in 0..h {
                    for x in x0..(x0 + cw * span).min(w) {
                        buf[y * w + x] = Rgb8Pixel { r: bg[0], g: bg[1], b: bg[2] };
                    }
                }
            }
            let Some(chr) = chr.filter(|&c| c != ' ') else {
                if under {
                    underline(buf, w, h, x0, ch - 3, cw * span, fg);
                }
                continue;
            };
            let ascent = self.ascent;
            let g = self.glyph(chr, bold);
            let gx = x0 as i32 + g.xmin;
            let gy = ascent - g.h as i32 - g.ymin;
            for yy in 0..g.h {
                let y = gy + yy as i32;
                if y < 0 || y as usize >= h {
                    continue;
                }
                for xx in 0..g.w {
                    let x = gx + xx as i32;
                    if x < 0 || x as usize >= w {
                        continue;
                    }
                    let a = g.bitmap[yy * g.w + xx] as u16;
                    if a == 0 {
                        continue;
                    }
                    let p = &mut buf[y as usize * w + x as usize];
                    let mix = |f: u8, b: u8| ((f as u16 * a + b as u16 * (255 - a)) / 255) as u8;
                    *p = Rgb8Pixel { r: mix(fg[0], p.r), g: mix(fg[1], p.g), b: mix(fg[2], p.b) };
                }
            }
            if under {
                underline(buf, w, h, x0, ch - 3, cw * span, fg);
            }
        }
        Image::from_rgb8(px)
    }
}

fn underline(buf: &mut [Rgb8Pixel], w: usize, h: usize, x0: usize, y: usize, len: usize, c: [u8; 3]) {
    for yy in y..(y + 2).min(h) {
        for x in x0..(x0 + len).min(w) {
            buf[yy * w + x] = Rgb8Pixel { r: c[0], g: c[1], b: c[2] };
        }
    }
}

fn set_exited(v: bool) {
    UI.with(|u| {
        if let Some(ui) = u.borrow().as_ref().and_then(|w| w.upgrade()) {
            ui.global::<TermState>().set_exited(v);
        }
    });
}

/// Coalesces bursts of output into one redraw per frame.
fn schedule_render() {
    let pending = TERM.with(|t| match t.borrow_mut().as_mut() {
        Some(t) if !t.render_pending => {
            t.render_pending = true;
            false
        }
        _ => true,
    });
    if pending {
        return;
    }
    slint::Timer::single_shot(Duration::from_millis(16), || {
        // Output keeps being parsed, but only drawn while someone can see it.
        let visible = SCREEN_ON.with(|s| s.get())
            && UI.with(|u| {
                u.borrow()
                    .as_ref()
                    .and_then(|w| w.upgrade())
                    .is_some_and(|ui| ui.global::<crate::AppState>().get_current() == "terminal")
            });
        let scrollback = TERM.with(|t| {
            let mut t = t.borrow_mut();
            let t = t.as_mut()?;
            t.render_pending = false;
            if !visible || t.px_w == 0 {
                return None;
            }
            t.render();
            Some(t.parser.screen().scrollback() as i32)
        });
        let Some(sb) = scrollback else { return };
        UI.with(|u| {
            if let Some(ui) = u.borrow().as_ref().and_then(|w| w.upgrade()) {
                let st = ui.global::<TermState>();
                if st.get_scrollback() != sb {
                    st.set_scrollback(sb);
                }
            }
        });
    });
}

/// `assistant term-test out.png`: render sample output without a screen (debugging).
pub fn render_test(out: &str) {
    let mut t = Term::new();
    t.resize(960, 300);
    t.parser.process(b"theta@gtaxllte:~$ ls --color\r\n\x1b[1;34mDocuments\x1b[0m  \x1b[32mscript.sh\x1b[0m  notes.txt\r\n\x1b[7m inverse \x1b[0m \x1b[4munderline\x1b[0m \xe2\x94\x80\xe2\x94\x80 \xc3\xa9\r\n$ ");
    t.render();
    let mut bytes = Vec::new();
    for img in t.row_images.iter() {
        bytes.extend_from_slice(img.to_rgb8().expect("rgb8 image").as_bytes());
    }
    let height = (t.rows as usize * t.cell_h) as u32;
    image::RgbImage::from_raw(t.px_w as u32, height, bytes).unwrap().save(out).unwrap();
    let (cw, ch, asc) = (t.cell_w, t.cell_h, t.ascent);
    let g = t.glyph('A', false);
    println!("cell {cw}x{ch}, ascent {asc}, glyph A: {}x{} at ({}, {})", g.w, g.h, g.xmin, g.ymin);
}

pub fn init(ui: &AppWindow, screen: &Rc<ScreenPower>) -> Handle {
    TERM.with(|t| *t.borrow_mut() = Some(Term::new()));
    UI.with(|u| *u.borrow_mut() = Some(ui.as_weak()));
    screen.on_change(|on| {
        SCREEN_ON.with(|s| s.set(on));
        if on {
            schedule_render();
        }
    });
    let st = ui.global::<TermState>();
    TERM.with(|t| {
        if let Some(t) = t.borrow().as_ref() {
            st.set_rows(ModelRc::from(t.row_images.clone()));
            st.set_row_height(t.cell_h as f32 / crate::SCALE);
        }
    });

    st.on_resized(|w, h| {
        let scale = crate::SCALE;
        TERM.with(|t| {
            if let Some(t) = t.borrow_mut().as_mut() {
                t.resize((w * scale) as usize, (h * scale) as usize);
                if t.pty.is_none() && t.child.is_none() {
                    t.spawn();
                }
            }
        });
        schedule_render();
    });
    st.on_key(|text, special, ctrl, alt| {
        TERM.with(|t| {
            if let Some(t) = t.borrow_mut().as_mut() {
                t.key(&text, &special, ctrl, alt);
            }
        });
    });
    st.on_scroll(|lines| {
        TERM.with(|t| {
            if let Some(t) = t.borrow_mut().as_mut() {
                t.scroll(lines);
            }
        });
        schedule_render();
    });
    st.on_restart(|| {
        TERM.with(|t| {
            if let Some(t) = t.borrow_mut().as_mut() {
                t.spawn();
            }
        });
        schedule_render();
    });
    Handle
}
