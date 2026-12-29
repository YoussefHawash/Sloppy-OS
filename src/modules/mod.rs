//! Assistant modules. Each one owns a Slint global (its state + actions), a page in
//! ui/app.slint, and a Rust `init` that wires the global to real work.
//!
//! Adding a module:
//!   1. ui/<name>.slint: `export global <Name>State { ... }` and `export component <Name>Page`
//!   2. ui/app.slint: import it, re-export the global, add `if AppState.current == "<id>": <Name>Page {}`
//!   3. here: add a `ModuleInfo` entry to `MODULES` and call its `init`.

pub mod ask;
pub mod deck;
mod fetch;
mod news;
pub mod smarthome;
mod space;
pub mod spotify;
pub mod stats;
pub mod t3;
pub mod system;
pub mod terminal;
mod wifi;

use crate::platform::power::ScreenPower;
use crate::settings::Settings;
use crate::{AppState, AppWindow, ModuleInfo};
use slint::{Color, ComponentHandle, ModelRc, VecModel};
use std::rc::Rc;

struct Entry {
    id: &'static str,
    name: &'static str,
    icon: &'static str,
    /// Tile background and icon colour (0xRRGGBB), icon size in logical px.
    color: u32,
    icon_color: u32,
    icon_size: f32,
    /// Official logo PNG (176x176), drawn instead of `icon`.
    logo: Option<&'static [u8]>,
}

// Icon paths from ui/theme.slint (Material Design, 24x24).
const MODULES: &[Entry] = &[
    Entry {
        id: "deck",
        name: "Deck",
        icon: "M4 4h7v7H4zm9 0h7v7h-7zM4 13h7v7H4zm9 0h7v7h-7z",
        color: 0x22d3ee,
        icon_color: 0xffffff,
        icon_size: 42.0,
        logo: None,
    },
    Entry {
        id: "ask",
        name: "Ask Sloppy",
        icon: "M12 2l2.4 7.6L22 12l-7.6 2.4L12 22l-2.4-7.6L2 12l7.6-2.4z",
        color: 0x8b8cf8,
        icon_color: 0xffffff,
        icon_size: 42.0,
        logo: None,
    },
    Entry {
        id: "spotify",
        name: "Spotify",
        // Spotify logo: green on black, filling the tile's square.
        icon: "M12 0C5.4 0 0 5.4 0 12s5.4 12 12 12 12-5.4 12-12S18.66 0 12 0zm5.521 17.34c-.24.359-.66.48-1.021.24-2.82-1.74-6.36-2.101-10.561-1.141-.418.122-.779-.179-.899-.539-.12-.421.18-.78.54-.9 4.56-1.021 8.52-.6 11.64 1.32.42.18.479.659.301 1.02zm1.44-3.3c-.301.42-.841.6-1.262.3-3.239-1.98-8.159-2.58-11.939-1.38-.479.12-1.02-.12-1.14-.6-.12-.48.12-1.021.6-1.141C9.6 9.9 15 10.561 18.72 12.84c.361.181.54.78.241 1.2zm.12-3.36C15.24 8.4 8.82 8.16 5.16 9.301c-.6.179-1.2-.181-1.38-.721-.18-.601.18-1.2.72-1.381 4.26-1.26 11.28-1.02 15.721 1.621.539.3.719 1.02.419 1.56-.299.421-1.02.599-1.559.3z",
        color: 0x000000,
        icon_color: 0x1db954,
        icon_size: 56.0,
        logo: None,
    },
    Entry {
        id: "news",
        name: "News",
        // A folded newspaper.
        icon: "M3 4h15v2h3v12a2 2 0 0 1-2 2H5a2 2 0 0 1-2-2zM5 6v12h11.300A2 2 0 0 1 16 17V6zM18 8v9.500a.5.5 0 0 0 1 0V8zM6.500 7.500h8v4h-8zM6.500 13h8v1.500h-8zM6.500 15.500h8V17h-8z",
        color: 0xe5484d,
        icon_color: 0xffffff,
        icon_size: 44.0,
        logo: None,
    },
    Entry {
        id: "space",
        name: "Space",
        // A planet with a ring and a star.
        icon: "M12 6.5a5.5 5.5 0 0 0-5.3 7C3.9 15.6 2.300 17.700 2.900 18.700c.7 1.200 4.700.1 9.100-2.400s7.400-5.500 6.700-6.700c-.4-.7-1.900-.6-3.900 0A5.500 5.500 0 0 0 12 6.500zM15.400 14.200a26 26 0 0 1-6.200 3.300 5.500 5.500 0 0 0 6.200-3.300zM19 2l.8 2.200L22 5l-2.200.8L19 8l-.8-2.200L16 5l2.200-.8z",
        color: 0x7c5cf0,
        icon_color: 0xffffff,
        icon_size: 46.0,
        logo: None,
    },
    Entry {
        id: "terminal",
        name: "Terminal",
        icon: "M20 4H4c-1.11 0-2 .9-2 2v12c0 1.1.89 2 2 2h16c1.1 0 2-.9 2-2V6c0-1.1-.9-2-2-2zm0 14H4V8h16v10zm-2-1h-6v-2h6v2zM7.5 17l-1.41-1.41L8.67 13l-2.59-2.59L7.5 9l4 4-4 4z",
        color: 0x9aa4b2,
        icon_color: 0xffffff,
        icon_size: 40.0,
        logo: None,
    },
    Entry {
        id: "stats",
        name: "Stats",
        icon: "M3.5 18.49l6-6.01 4 4L22 6.92l-1.41-1.41-7.09 7.97-4-4L2 16.99z",
        color: 0xe0752d,
        icon_color: 0xffffff,
        icon_size: 40.0,
        logo: None,
    },
    Entry {
        id: "t3",
        name: "T3 Code",
        // "T3" in white block letters on black.
        icon: "M2 6h9v2.6H7.8V18H5.2V8.6H2zM13 6h9v12h-9v-2.6h6.4v-2.1H15v-2.6h4.4V8.6H13z",
        color: 0x000000,
        icon_color: 0xffffff,
        icon_size: 46.0,
        logo: Some(include_bytes!("../../assets/icons/t3.png")),
    },
    Entry {
        id: "settings",
        name: "Settings",
        icon: "M19.14 12.94c.04-.3.06-.61.06-.94 0-.32-.02-.64-.07-.94l2.03-1.58c.18-.14.23-.41.12-.61l-1.92-3.32c-.12-.22-.37-.29-.59-.22l-2.39.96c-.5-.38-1.03-.7-1.62-.94l-.36-2.54c-.04-.24-.24-.41-.48-.41h-3.84c-.24 0-.43.17-.47.41l-.36 2.54c-.59.24-1.13.57-1.62.94l-2.39-.96c-.22-.08-.47 0-.59.22L2.74 8.87c-.12.21-.08.47.12.61l2.03 1.58c-.05.3-.09.63-.09.94s.02.64.07.94l-2.03 1.58c-.18.14-.23.41-.12.61l1.92 3.32c.12.22.37.29.59.22l2.39-.96c.5.38 1.03.7 1.62.94l.36 2.54c.05.24.24.41.48.41h3.84c.24 0 .44-.17.47-.41l.36-2.54c.59-.24 1.13-.56 1.62-.94l2.39.96c.22.08.47 0 .59-.22l1.92-3.32c.12-.22.07-.47-.12-.61l-2.01-1.58zM12 15.6c-1.98 0-3.6-1.62-3.6-3.6s1.62-3.6 3.6-3.6 3.6 1.62 3.6 3.6-1.62 3.6-3.6 3.6z",
        color: 0x5b5bd6,
        icon_color: 0xffffff,
        icon_size: 40.0,
        logo: None,
    },
];

pub fn init(ui: &AppWindow, screen: &Rc<ScreenPower>, settings: Settings) {
    let app = ui.global::<AppState>();
    let infos: Vec<ModuleInfo> = MODULES
        .iter()
        .map(|m| ModuleInfo {
            id: m.id.into(),
            name: m.name.into(),
            icon: m.icon.into(),
            color: Color::from_argb_encoded(0xff00_0000 | m.color),
            icon_color: Color::from_argb_encoded(0xff00_0000 | m.icon_color),
            icon_size: m.icon_size,
            logo: m.logo.map(decode_png).unwrap_or_default(),
        })
        .collect();
    app.set_modules(ModelRc::new(VecModel::from(infos)));
    app.set_tile_shadow(tile_shadow(crate::SCALE));

    let spotify = spotify::init(ui, screen);
    let terminal = terminal::init(ui, screen);
    let stats = stats::init(ui, screen);
    let t3 = t3::init(ui, screen);
    let space = space::init(ui, screen);
    let news = news::init(ui, screen);
    // Before the Deck: its first layout uses the lights.
    smarthome::init(screen);
    let deck = deck::init(ui, screen);
    ask::init(ui, screen);
    system::init(ui, screen, settings);
    wifi::init(ui);

    let weak = ui.as_weak();
    app.on_animate(crate::platform::request_transition);
    app.on_open(move |id| {
        let Some(ui) = weak.upgrade() else { return };
        match id.as_str() {
            "spotify" => spotify.opened(),
            "terminal" => terminal.opened(),
            "stats" => stats.opened(),
            "t3" => t3.opened(),
            "space" => space.opened(),
            "news" => news.opened(),
            "deck" => deck.opened(),
            "wifi" => ui.global::<crate::WifiState>().invoke_scan(),
            _ => {}
        }
        let app = ui.global::<AppState>();
        if app.get_current() != id {
            // Crossfade from the old page instead of swapping it in one frame.
            crate::platform::request_transition();
            app.set_current(id);
        }
    });
}

/// The module tiles' drop shadow, blurred once: a 88px rounded square (radius 24px)
/// blurred like Slint's `drop-shadow-blur: 14px` (Gaussian, σ = blur / 2, reaching
/// `blur` past the edge) in #00000070. 116×116 logical px with the square 14px in;
/// ModuleTile in ui/app.slint places it.
fn tile_shadow(scale: f32) -> slint::Image {
    let (side, radius, blur, alpha) = (88.0 * scale, 24.0 * scale, 14.0 * scale, 0x70 as f32 / 255.0);
    let pad = blur.round() as usize;
    let n = side.round() as usize + 2 * pad;
    // Anti-aliased rounded square (4×4 samples per pixel).
    let inside = |x: f32, y: f32| {
        let (x, y) = (x - pad as f32, y - pad as f32);
        if x < 0.0 || y < 0.0 || x > side || y > side {
            return false;
        }
        let cx = x.clamp(radius, side - radius);
        let cy = y.clamp(radius, side - radius);
        (x - cx).powi(2) + (y - cy).powi(2) <= radius * radius
    };
    let mut mask = vec![0f32; n * n];
    for py in 0..n {
        for px in 0..n {
            let hits = (0..16).filter(|i| inside(px as f32 + (i % 4) as f32 / 4.0 + 0.125, py as f32 + (i / 4) as f32 / 4.0 + 0.125)).count();
            mask[py * n + px] = hits as f32 / 16.0;
        }
    }
    // Separable Gaussian blur (rows, then columns).
    let sigma = blur / 2.0;
    let reach = (3.0 * sigma).ceil() as isize;
    let kernel: Vec<f32> = (-reach..=reach).map(|i| (-(i * i) as f32 / (2.0 * sigma * sigma)).exp()).collect();
    let sum: f32 = kernel.iter().sum();
    let blur_1d = |src: &[f32], dst: &mut [f32], horizontal: bool| {
        for a in 0..n {
            for b in 0..n {
                let mut acc = 0.0;
                for (k, w) in kernel.iter().enumerate() {
                    let c = b as isize + k as isize - reach;
                    if (0..n as isize).contains(&c) {
                        let c = c as usize;
                        acc += w * if horizontal { src[a * n + c] } else { src[c * n + a] };
                    }
                }
                let i = if horizontal { a * n + b } else { b * n + a };
                dst[i] = acc / sum;
            }
        }
    };
    let mut tmp = vec![0f32; n * n];
    blur_1d(&mask, &mut tmp, true);
    blur_1d(&tmp, &mut mask, false);
    // Black with that alpha (premultiplied black is all zero but the alpha).
    let mut px = slint::SharedPixelBuffer::<slint::Rgba8Pixel>::new(n as u32, n as u32);
    for (d, m) in px.make_mut_slice().iter_mut().zip(&mask) {
        *d = slint::Rgba8Pixel { r: 0, g: 0, b: 0, a: (m * alpha * 255.0).round() as u8 };
    }
    slint::Image::from_rgba8_premultiplied(px)
}

pub fn decode_png(bytes: &[u8]) -> slint::Image {
    match image::load_from_memory(bytes) {
        Ok(img) => {
            let rgba = img.to_rgba8();
            slint::Image::from_rgba8(slint::SharedPixelBuffer::<slint::Rgba8Pixel>::clone_from_slice(
                rgba.as_raw(),
                rgba.width(),
                rgba.height(),
            ))
        }
        Err(e) => {
            eprintln!("logo decode: {e}");
            slint::Image::default()
        }
    }
}
