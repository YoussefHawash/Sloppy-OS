//! Assistant: a personal assistant shell for the tablet, drawn on the bare framebuffer.
//!
//!   assistant                     run the assistant (on the tablet)
//!   assistant spotify-auth <id>   log in to Spotify once (on a computer with a browser)
//!   assistant tuya <ip> <id> <key> [dp=value]   test a Tuya switch on the LAN
//!   assistant home-bridge <socket>   serve Smart Home to the web app, without a screen

mod devtools;
mod modules;
mod platform;
mod preview;
mod settings;

use platform::power::{PowerKey, ScreenPower};
use slint::ComponentHandle;
use std::rc::Rc;

slint::include_modules!();

/// Logical UI size is 960x600 in landscape; the panel is 1200x1920, so render at 2x.
pub const SCALE: f32 = 2.0;

fn main() {
    let args: Vec<String> = std::env::args().collect();
    if devtools::run(&args) {
        return;
    }
    match args.get(1).map(String::as_str) {
        // "auth" kept for the old spotify-deck command line.
        Some("spotify-auth") | Some("auth") => {
            let Some(client_id) = args.get(2) else {
                eprintln!("usage: assistant spotify-auth <spotify-client-id> [output.json]");
                std::process::exit(2);
            };
            let out = args
                .get(3)
                .map(std::path::PathBuf::from)
                .unwrap_or_else(modules::spotify::api::config_path);
            if let Err(e) = modules::spotify::auth::run(client_id, &out) {
                eprintln!("login failed: {e}");
                std::process::exit(1);
            }
        }
        Some("preview") => preview::run(&args[2..]),
        Some("tuya") => modules::smarthome::cli(&args[2..]),
        Some("home-bridge") => modules::smarthome::bridge::run(&args[2..]),
        Some("-h") | Some("--help") => println!("usage: assistant [spotify-auth <client-id> [output.json]]"),
        _ => run(),
    }
}

fn run() {
    let fb_path = std::env::var("DECK_FB").unwrap_or_else(|_| "/dev/fb0".into());
    let fb = platform::fb::Framebuffer::open(&fb_path).unwrap_or_else(|e| {
        eprintln!("cannot open framebuffer {fb_path}: {e} (is the user in the 'video' group?)");
        std::process::exit(1);
    });
    let touch_path = std::env::var("DECK_TOUCH").ok().or_else(platform::touch::find_device);
    let touch = touch_path.as_deref().and_then(|p| {
        platform::touch::TouchScreen::open(p, fb.width, fb.height)
            .map_err(|e| eprintln!("cannot open touchscreen {p}: {e} (is the user in the 'input' group?)"))
            .ok()
    });
    let power_key = PowerKey::find();
    let _vt = platform::fb::VtGraphics::enter();

    // Default: landscape with the Home button on the right (fbcon rotation 1).
    let rotation = std::env::var("DECK_ROTATION")
        .ok()
        .and_then(|r| platform::Rotation::parse(&r))
        .unwrap_or(platform::Rotation(1));

    let settings = settings::Settings::load();
    let screen = Rc::new(ScreenPower::new(settings.timeout()));
    if let Some(b) = settings.brightness {
        screen.set_brightness(b);
    }

    slint::platform::set_platform(Box::new(platform::FbPlatform::new(
        fb,
        touch,
        power_key,
        screen.clone(),
        SCALE,
        rotation,
    )))
    .expect("platform already set");

    let ui = AppWindow::new().expect("create UI");
    let app = ui.global::<AppState>();
    app.set_wallpaper(decode_jpeg(include_bytes!("../assets/wallpapers/home.jpg")));
    modules::init(&ui, &screen, settings);

    ui.set_boot_splash_visible(true);
    let weak = ui.as_weak();
    ui.on_boot_splash_finished(move || {
        if let Some(ui) = weak.upgrade() {
            platform::request_transition();
            ui.set_boot_splash_visible(false);
        }
    });
    ui.run().expect("event loop");
}

/// Home wallpapers are pre-cropped to the home area at 2x (1920x1140) so they draw unscaled.
fn decode_jpeg(bytes: &[u8]) -> slint::Image {
    match image::load_from_memory(bytes) {
        Ok(img) => {
            let rgb = img.to_rgb8();
            slint::Image::from_rgb8(slint::SharedPixelBuffer::<slint::Rgb8Pixel>::clone_from_slice(
                rgb.as_raw(),
                rgb.width(),
                rgb.height(),
            ))
        }
        Err(e) => {
            eprintln!("wallpaper decode: {e}");
            slint::Image::default()
        }
    }
}
