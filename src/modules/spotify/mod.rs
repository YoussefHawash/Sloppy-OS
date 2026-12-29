//! Spotify module: remote control through the Web API (playback happens on another device).

pub mod api;
pub mod auth;
pub(crate) mod launch;
mod lyrics;

use crate::platform::power::ScreenPower;
use crate::{AppWindow, Dev, SpotifyState, Tile, TrackItem};
use api::{Client, Config, PlayerState};
use slint::{ComponentHandle, Image, Model, ModelRc, Rgb8Pixel, SharedPixelBuffer, SharedString, VecModel};
use std::cell::Cell;
use std::rc::Rc;
use std::sync::mpsc::{self, Receiver, RecvTimeoutError, Sender};
use std::time::{Duration, Instant};

/// Physical pixel sizes for pre-scaled artwork.
const COVER_PX: u32 = 524; // 262 logical
/// Backdrop behind the player column (474x600 logical), at a quarter of the physical
/// resolution: the software renderer's per-frame cost grows with image size even
/// when the image isn't being redrawn, and a blur doesn't need the pixels.
const BACKDROP_W: u32 = 237;
const BACKDROP_H: u32 = 300;
// Tiles are ~133 logical px wide: pre-scale to the exact physical size so the
// renderer never scales them while scrolling.
const TILE_PX: u32 = 266;
/// How long a tap's optimistic value wins over polled state. Spotify often reports
/// the old state for a second or two after a command.
const HOLD: Duration = Duration::from_millis(2500);
const POLL: Duration = Duration::from_millis(1500);

enum Cmd {
    TogglePlay(bool),
    Next,
    Prev,
    Shuffle(bool),
    Repeat(i32),
    Seek(f32),
    Volume(f32),
    PlayUri(String, String),
    LoadDevices,
    Transfer(String),
    /// Load a playlist's tracks; the number tags the request so stale results are dropped.
    LoadTracks(String, u64),
    /// Load the next (older) batch of the open list, if it is still list `u64`.
    LoadMore(u64),
    PlayTrack { context: String, track: String, uris: Vec<String>, index: usize },
    /// Screen came on or the page opened: poll now.
    Wake,
}

pub struct Handle {
    tx: Option<Sender<Cmd>>,
}

/// Commands the worker has finished, and the last one's error (for `finished`).
static FINISHED: std::sync::Mutex<(u64, Option<String>)> = std::sync::Mutex::new((0, None));

/// How many commands have finished, and whether the last one failed. Sloppy Deck
/// compares the count from before a command to know when that command is done.
pub(crate) fn finished() -> (u64, Option<String>) {
    FINISHED.lock().unwrap().clone()
}

/// What Sloppy Deck and the assistant can ask for.
pub(crate) enum Music {
    Play,
    Pause,
    Toggle,
    Next,
    Previous,
    Volume(f32),
    Playlist(String),
}

/// Send a command the way the page does (UI thread). Ok(false): nothing to do.
pub(crate) fn command(ui: &AppWindow, what: Music) -> Result<bool, String> {
    let st = ui.global::<SpotifyState>();
    if !st.get_logged_in() {
        return Err("Spotify isn't logged in".into());
    }
    match what {
        Music::Play if st.get_playing() => return Ok(false),
        Music::Pause if !st.get_playing() => return Ok(false),
        Music::Play | Music::Pause | Music::Toggle => st.invoke_toggle_play(),
        Music::Next if !st.get_can_next() => return Err("Spotify can't skip right now".into()),
        Music::Next => st.invoke_next(),
        Music::Previous if !st.get_can_prev() => return Err("Spotify can't go back right now".into()),
        Music::Previous => st.invoke_prev(),
        Music::Volume(_) if !st.get_volume_supported() => return Err(format!("{} doesn't allow remote volume", st.get_device_name())),
        Music::Volume(v) => st.invoke_set_volume(v.clamp(0.0, 1.0)),
        Music::Playlist(uri) => {
            let name = st.get_playlists().iter().find(|t| t.uri == uri.as_str()).map(|t| t.name).unwrap_or_default();
            st.invoke_play_uri(uri.into(), name);
        }
    }
    Ok(true)
}

impl Handle {
    pub fn opened(&self) {
        if let Some(tx) = &self.tx {
            let _ = tx.send(Cmd::Wake);
        }
    }
}

/// Local playback clock so the progress bar moves smoothly between polls.
#[derive(Clone, Copy)]
struct Clock {
    pos_ms: i64,
    dur_ms: i64,
    playing: bool,
    at: Instant,
}

/// Until when each optimistic UI change overrides polled state.
#[derive(Clone, Copy)]
struct Holds {
    playing: Instant,
    shuffle: Instant,
    repeat: Instant,
    volume: Instant,
    position: Instant,
}

thread_local! {
    static CLOCK: Cell<Clock> = Cell::new(Clock { pos_ms: 0, dur_ms: 0, playing: false, at: Instant::now() });
    /// Uris of the open playlist's tracks, in order.
    static LIST_URIS: std::cell::RefCell<Vec<String>> = const { std::cell::RefCell::new(Vec::new()) };
    /// All rows of the open playlist; the UI only gets a window of them.
    static LIST_ROWS: std::cell::RefCell<Vec<TrackItem>> = const { std::cell::RefCell::new(Vec::new()) };
    static LIST_GEN: Cell<u64> = const { Cell::new(0) };
    /// All songs of the open list are loaded / a batch is being fetched.
    static LIST_DONE: Cell<bool> = const { Cell::new(true) };
    static LIST_FETCHING: Cell<bool> = const { Cell::new(false) };
    /// Asks the worker for the next batch of the open list.
    static LOAD_MORE: std::cell::RefCell<Option<Box<dyn Fn()>>> = const { std::cell::RefCell::new(None) };
    /// The rows the UI shows; updated in place so scrolling doesn't rebuild rows.
    static LIST_MODEL: Rc<VecModel<TrackItem>> = Rc::new(VecModel::default());
    static HOLDS: Cell<Holds> = Cell::new({
        let t = Instant::now();
        Holds { playing: t, shuffle: t, repeat: t, volume: t, position: t }
    });
}

fn clock_now() -> i64 {
    CLOCK.with(|c| {
        let c = c.get();
        let pos = if c.playing { c.pos_ms + c.at.elapsed().as_millis() as i64 } else { c.pos_ms };
        if c.dur_ms > 0 { pos.clamp(0, c.dur_ms) } else { pos.max(0) }
    })
}

fn hold(f: impl FnOnce(&mut Holds, Instant)) {
    HOLDS.with(|h| {
        let mut v = h.get();
        f(&mut v, Instant::now() + HOLD);
        h.set(v);
    });
}

/// A command failed: drop all optimistic values so the next poll shows the truth.
fn release_holds() {
    let t = Instant::now();
    HOLDS.with(|h| h.set(Holds { playing: t, shuffle: t, repeat: t, volume: t, position: t }));
}

/// Shows a message for actions Spotify has said it won't accept, instead of
/// sending a request that will just fail.
fn refuse(ui: &AppWindow, what: &str) {
    ui.global::<SpotifyState>().set_status(format!("Spotify doesn't allow {what} for this track or device").into());
    let weak = ui.as_weak();
    slint::Timer::single_shot(Duration::from_secs(4), move || {
        if let Some(ui) = weak.upgrade() {
            ui.global::<SpotifyState>().set_status(SharedString::new());
        }
    });
}

fn held(f: impl FnOnce(&Holds) -> Instant) -> bool {
    HOLDS.with(|h| Instant::now() < f(&h.get()))
}

fn rgb_image(data: &[u8], w: u32, h: u32) -> Image {
    Image::from_rgb8(SharedPixelBuffer::<Rgb8Pixel>::clone_from_slice(data, w, h))
}

pub fn init(ui: &AppWindow, screen: &Rc<ScreenPower>) -> Handle {
    let st = ui.global::<SpotifyState>();
    let (tx, rx) = mpsc::channel::<Cmd>();
    let refresh_devices = {
        let (tx, weak) = (tx.clone(), ui.as_weak());
        move || {
            let Some(ui) = weak.upgrade() else { return };
            let st = ui.global::<SpotifyState>();
            if st.get_logged_in() {
                st.set_devices_loading(true);
                let _ = tx.send(Cmd::LoadDevices);
            }
        }
    };
    launch::init(ui, refresh_devices);
    lyrics::init(ui);
    let config = match Config::load() {
        Ok(c) => c,
        Err(e) => {
            eprintln!("spotify: not logged in: {e}");
            st.set_logged_in(false);
            st.set_song_title("Spotify not logged in".into());
            return Handle { tx: None };
        }
    };
    {
        let (tx, weak) = (tx.clone(), ui.as_weak());
        st.on_toggle_play(move || {
            let Some(ui) = weak.upgrade() else { return };
            let st = ui.global::<SpotifyState>();
            let playing = !st.get_playing();
            st.set_playing(playing);
            hold(|h, t| h.playing = t);
            CLOCK.with(|c| {
                let pos = clock_now();
                c.set(Clock { pos_ms: pos, playing, at: Instant::now(), ..c.get() });
            });
            let _ = tx.send(Cmd::TogglePlay(playing));
        });
    }
    {
        let (tx1, tx2) = (tx.clone(), tx.clone());
        let weak = ui.as_weak();
        st.on_next(move || {
            if let Some(ui) = weak.upgrade() {
                if !ui.global::<SpotifyState>().get_can_next() {
                    return refuse(&ui, "skipping");
                }
            }
            let _ = tx1.send(Cmd::Next);
        });
        let weak = ui.as_weak();
        let tx2 = tx2.clone();
        let tx2 = move |c| {
            if let Some(ui) = weak.upgrade() {
                if !ui.global::<SpotifyState>().get_can_prev() {
                    return refuse(&ui, "going back");
                }
            }
            let _ = tx2.send(c);
        };
        st.on_prev(move || tx2(Cmd::Prev));
    }
    {
        let (tx, weak) = (tx.clone(), ui.as_weak());
        st.on_toggle_shuffle(move || {
            let Some(ui) = weak.upgrade() else { return };
            let st = ui.global::<SpotifyState>();
            if !st.get_can_shuffle() {
                return refuse(&ui, "shuffle");
            }
            let on = !st.get_shuffle();
            st.set_shuffle(on);
            hold(|h, t| h.shuffle = t);
            let _ = tx.send(Cmd::Shuffle(on));
        });
    }
    {
        let (tx, weak) = (tx.clone(), ui.as_weak());
        st.on_cycle_repeat(move || {
            let Some(ui) = weak.upgrade() else { return };
            let st = ui.global::<SpotifyState>();
            if !st.get_can_repeat() {
                return refuse(&ui, "repeat");
            }
            let mode = (st.get_repeat_mode() + 1) % 3;
            st.set_repeat_mode(mode);
            hold(|h, t| h.repeat = t);
            let _ = tx.send(Cmd::Repeat(mode));
        });
    }
    {
        let (tx, weak) = (tx.clone(), ui.as_weak());
        st.on_seek(move |f| {
            if let Some(ui) = weak.upgrade() {
                if !ui.global::<SpotifyState>().get_can_seek() {
                    return refuse(&ui, "seeking");
                }
            }
            CLOCK.with(|c| {
                let cur = c.get();
                c.set(Clock { pos_ms: (cur.dur_ms as f32 * f) as i64, at: Instant::now(), ..cur });
            });
            hold(|h, t| h.position = t);
            if let Some(ui) = weak.upgrade() {
                ui.global::<SpotifyState>().set_position_ms(clock_now() as i32);
                lyrics::update_position(&ui);
            }
            let _ = tx.send(Cmd::Seek(f));
        });
    }
    {
        let (tx, weak) = (tx.clone(), ui.as_weak());
        st.on_set_volume(move |v| {
            if let Some(ui) = weak.upgrade() {
                ui.global::<SpotifyState>().set_volume(v);
            }
            hold(|h, t| h.volume = t);
            let _ = tx.send(Cmd::Volume(v));
        });
    }
    {
        let (tx, weak) = (tx.clone(), ui.as_weak());
        st.on_play_uri(move |uri, name| {
            if let Some(ui) = weak.upgrade() {
                ui.global::<SpotifyState>().set_busy_uri(uri.clone());
            }
            let _ = tx.send(Cmd::PlayUri(uri.to_string(), name.to_string()));
        });
    }
    {
        let tx = tx.clone();
        st.on_pick_device(move |id| drop(tx.send(Cmd::Transfer(id.to_string()))));
    }
    {
        let (tx, weak) = (tx.clone(), ui.as_weak());
        st.on_open_list(move |uri, name, tile| {
            let Some(ui) = weak.upgrade() else { return };
            let st = ui.global::<SpotifyState>();
            let tile = slint::Model::row_data(&st.get_playlists(), tile.max(0) as usize);
            st.set_list_name(name);
            st.set_list_uri(uri.clone());
            st.set_list_has_art(tile.as_ref().is_some_and(|t| t.has_art));
            if let Some(t) = tile {
                st.set_list_art(t.art);
            }
            LIST_MODEL.with(|m| m.set_vec(Vec::new()));
            st.set_track_count(0);
            st.set_track_total(0);
            st.set_window_start(0);
            LIST_ROWS.with(|r| r.borrow_mut().clear());
            LIST_DONE.with(|d| d.set(false));
            LIST_FETCHING.with(|f| f.set(true));
            st.set_tracks_error(SharedString::new());
            st.set_tracks_loading(true);
            st.set_list_open(true);
            LIST_URIS.with(|u| u.borrow_mut().clear());
            let generation = LIST_GEN.with(|g| {
                g.set(g.get() + 1);
                g.get()
            });
            let _ = tx.send(Cmd::LoadTracks(uri.to_string(), generation));
        });
    }
    {
        let tx = tx.clone();
        st.set_tracks(ModelRc::from(LIST_MODEL.with(|m| m.clone())));
        LOAD_MORE.with(|l| {
            *l.borrow_mut() = Some(Box::new(move || {
                let _ = tx.send(Cmd::LoadMore(LIST_GEN.with(|g| g.get())));
            }))
        });
    }
    {
        let weak = ui.as_weak();
        st.on_list_scrolled(move |first| {
            if let Some(ui) = weak.upgrade() {
                show_window(&ui, first.max(0) as usize, false);
            }
        });
    }
    {
        let (tx, weak) = (tx.clone(), ui.as_weak());
        st.on_play_track(move |i, uri| {
            let Some(ui) = weak.upgrade() else { return };
            let st = ui.global::<SpotifyState>();
            let uris = LIST_URIS.with(|u| u.borrow().clone());
            // Find the tapped song by uri; the row index may be stale if the list
            // re-sorted while older songs were still loading.
            let i = uris.iter().position(|u| u.as_str() == uri.as_str()).unwrap_or(i.max(0) as usize);
            let Some(track) = uris.get(i).cloned() else { return };
            // Show it as current right away.
            st.set_current_uri(track.clone().into());
            st.set_playing(true);
            hold(|h, t| h.playing = t);
            let _ = tx.send(Cmd::PlayTrack {
                context: st.get_list_uri().to_string(),
                track,
                uris,
                index: i,
            });
        });
    }
    {
        let (tx, weak) = (tx.clone(), ui.as_weak());
        st.on_play_list(move || {
            let Some(ui) = weak.upgrade() else { return };
            let st = ui.global::<SpotifyState>();
            let uris = LIST_URIS.with(|u| u.borrow().clone());
            if let Some(first) = uris.first().cloned() {
                // Play in the order shown (newest added first).
                st.set_current_uri(first.clone().into());
                st.set_playing(true);
                hold(|h, t| h.playing = t);
                let _ = tx.send(Cmd::PlayTrack { context: st.get_list_uri().to_string(), track: first, uris, index: 0 });
            } else {
                st.set_busy_uri(st.get_list_uri());
                let _ = tx.send(Cmd::PlayUri(st.get_list_uri().to_string(), st.get_list_name().to_string()));
            }
        });
    }

    // Independent of the display refresh timer: screen-off must not cancel sleep.
    {
        let timer = Rc::new(slint::Timer::default());
        let (tx, weak) = (tx.clone(), ui.as_weak());
        st.on_set_sleep_timer(move |minutes| {
            timer.stop();
            let Some(ui) = weak.upgrade() else { return };
            let seconds = minutes.clamp(0, 60) * 60;
            ui.global::<SpotifyState>().set_sleep_seconds(seconds);
            if seconds == 0 {
                return;
            }
            let deadline = Instant::now() + Duration::from_secs(seconds as u64);
            let (weak, tx) = (weak.clone(), tx.clone());
            let timer_weak = Rc::downgrade(&timer);
            timer.start(slint::TimerMode::Repeated, Duration::from_secs(1), move || {
                let Some(ui) = weak.upgrade() else { return };
                let remaining = deadline.saturating_duration_since(Instant::now());
                let st = ui.global::<SpotifyState>();
                st.set_sleep_seconds(remaining.as_secs_f64().ceil() as i32);
                if remaining.is_zero() {
                    if let Some(timer) = timer_weak.upgrade() {
                        timer.stop();
                    }
                    st.set_playing(false);
                    hold(|h, t| h.playing = t);
                    CLOCK.with(|c| {
                        c.set(Clock { pos_ms: clock_now(), playing: false, at: Instant::now(), ..c.get() });
                    });
                    let _ = tx.send(Cmd::TogglePlay(false));
                }
            });
        });
    }

    // Move the progress bar locally; stop while the screen is off.
    let tick = Rc::new(slint::Timer::default());
    let start_tick = {
        let (tick, weak) = (tick.clone(), ui.as_weak());
        move || {
            let weak = weak.clone();
            tick.start(slint::TimerMode::Repeated, Duration::from_millis(500), move || {
                if let Some(ui) = weak.upgrade() {
                    let st = ui.global::<SpotifyState>();
                    let pos = clock_now() as i32;
                    if pos != st.get_position_ms() {
                        st.set_position_ms(pos);
                    }
                    lyrics::update_position(&ui);
                }
            });
        }
    };
    start_tick();

    // Volume buttons: change the Spotify volume (the tablet has no speaker of its own).
    {
        use crate::platform::power::Button;
        let (tx, weak) = (tx.clone(), ui.as_weak());
        let send = Rc::new(slint::Timer::default());
        let hide = Rc::new(slint::Timer::default());
        screen.on_button(move |b| {
            let step = match b {
                Button::VolumeUp => 0.05,
                Button::VolumeDown => -0.05,
                Button::Home => return,
            };
            let Some(ui) = weak.upgrade() else { return };
            let st = ui.global::<SpotifyState>();
            let app = ui.global::<crate::AppState>();
            let device = st.get_device_name();
            if device.is_empty() {
                app.set_osd_text("No active Spotify device".into());
            } else if !st.get_volume_supported() {
                app.set_osd_text(format!("{device} doesn't allow remote volume").into());
            } else {
                let v = (((st.get_volume() + step) * 20.0).round() / 20.0).clamp(0.0, 1.0);
                st.set_volume(v);
                hold(|h, t| h.volume = t);
                app.set_osd_text(SharedString::new());
                app.set_osd_value(v);
                // Coalesce quick presses into one request once the presses stop.
                let tx = tx.clone();
                send.start(slint::TimerMode::SingleShot, Duration::from_millis(350), move || {
                    let _ = tx.send(Cmd::Volume(v));
                });
            }
            app.set_osd_visible(true);
            let weak = ui.as_weak();
            hide.start(slint::TimerMode::SingleShot, Duration::from_millis(1500), move || {
                if let Some(ui) = weak.upgrade() {
                    ui.global::<crate::AppState>().set_osd_visible(false);
                }
            });
        });
    }

    let active = std::sync::Arc::new(std::sync::atomic::AtomicBool::new(true));
    {
        let (active, tx) = (active.clone(), tx.clone());
        screen.on_change(move |on| {
            active.store(on, std::sync::atomic::Ordering::Relaxed);
            if on {
                start_tick();
                let _ = tx.send(Cmd::Wake);
            } else {
                tick.stop();
            }
        });
    }

    let weak = ui.as_weak();
    std::thread::spawn(move || worker(Client::new(config), rx, weak, active));
    Handle { tx: Some(tx) }
}

// ---- Background worker ------------------------------------------------------

fn show_status(ui: &slint::Weak<AppWindow>, msg: String) {
    eprintln!("spotify status: {msg}");
    let _ = ui.upgrade_in_event_loop(move |ui| {
        ui.global::<SpotifyState>().set_status(msg.clone().into());
        let weak = ui.as_weak();
        slint::Timer::single_shot(Duration::from_secs(5), move || {
            if let Some(ui) = weak.upgrade() {
                let st = ui.global::<SpotifyState>();
                if st.get_status() == msg.as_str() {
                    st.set_status(SharedString::new());
                }
            }
        });
    });
}

struct Worker {
    client: Client,
    ui: slint::Weak<AppWindow>,
    images: ureq::Agent,
    state: Option<PlayerState>,
    cover_url: Option<String>,
    /// Device to wake when nothing is active (last one seen playing).
    last_device: Option<String>,
    last_summary: String,
    /// The open track list and where its next batch comes from.
    tracks: Option<(u64, api::TrackCursor)>,
}

/// The device to wake when nothing is active, remembered across restarts.
fn last_device_path() -> std::path::PathBuf {
    crate::settings::config_dir().join("spotify-last-device")
}

fn describe(s: &Option<PlayerState>) -> String {
    match s {
        None => "no active session".into(),
        Some(s) => format!(
            "{} on {} | {}",
            if s.is_playing { "playing" } else { "paused" },
            s.device.as_ref().map(|d| d.name.as_str()).unwrap_or("?"),
            s.item.as_ref().map(|i| i.name.as_str()).unwrap_or("-")
        ),
    }
}

impl Cmd {
    fn name(&self) -> &'static str {
        match self {
            Cmd::TogglePlay(true) => "play",
            Cmd::TogglePlay(false) => "pause",
            Cmd::Next => "next",
            Cmd::Prev => "prev",
            Cmd::Shuffle(_) => "shuffle",
            Cmd::Repeat(_) => "repeat",
            Cmd::Seek(_) => "seek",
            Cmd::Volume(_) => "volume",
            Cmd::PlayUri(..) => "play-uri",
            Cmd::LoadDevices => "devices",
            Cmd::Transfer(_) => "transfer",
            Cmd::LoadTracks(..) => "tracks",
            Cmd::LoadMore(_) => "more-tracks",
            Cmd::PlayTrack { .. } => "play-track",
            Cmd::Wake => "wake",
        }
    }
}

fn worker(client: Client, rx: Receiver<Cmd>, ui: slint::Weak<AppWindow>, active: std::sync::Arc<std::sync::atomic::AtomicBool>) {
    let mut w = Worker { client, ui, images: api::agent(), state: None,
        cover_url: None,
        last_device: std::fs::read_to_string(last_device_path()).ok().map(|s| s.trim().to_string()).filter(|s| !s.is_empty()),
        last_summary: String::new(),
        tracks: None,
    };
    let mut next_poll = Instant::now();
    let mut next_playlists = Instant::now();
    let mut offline = false;

    loop {
        let is_active = active.load(std::sync::atomic::Ordering::Relaxed);
        // Screen off: no polling at all, just wait for a command or a wake-up.
        let msg = if is_active {
            rx.recv_timeout(next_poll.saturating_duration_since(Instant::now()))
        } else {
            rx.recv().map_err(|_| RecvTimeoutError::Disconnected)
        };
        match msg {
            Ok(Cmd::Wake) => next_poll = Instant::now(),
            Ok(cmd) => {
                let name = cmd.name();
                let t0 = Instant::now();
                let result = w.run(cmd);
                eprintln!("spotify cmd {name}: {} in {} ms", match &result { Ok(_) => "ok".to_string(), Err(e) => e.clone() }, t0.elapsed().as_millis());
                {
                    let mut f = FINISHED.lock().unwrap();
                    *f = (f.0 + 1, result.as_ref().err().map(|e| if e == "NO_ACTIVE_DEVICE" { "Spotify isn't open anywhere".into() } else { e.clone() }));
                }
                if let Err(e) = result {
                    let _ = w.ui.upgrade_in_event_loop(|_| release_holds());
                    show_status(&w.ui, if e == "NO_ACTIVE_DEVICE" { "No active device: tap the device bar to pick one".into() } else { e });
                }
                // Give Spotify a moment to apply the command before re-reading state.
                next_poll = Instant::now() + Duration::from_millis(700);
                continue;
            }
            Err(RecvTimeoutError::Disconnected) => return,
            Err(RecvTimeoutError::Timeout) => {}
        }
        if Instant::now() < next_poll {
            continue;
        }

        if Instant::now() >= next_playlists {
            next_playlists = Instant::now() + Duration::from_secs(600);
            match w.client.playlists() {
                Ok(lists) => load_playlists(lists, w.ui.clone()),
                Err(e) => {
                    eprintln!("spotify playlists: {e}");
                    next_playlists = Instant::now() + Duration::from_secs(20);
                }
            }
        }

        let t0 = Instant::now();
        let polled = w.client.player();
        let ms = t0.elapsed().as_millis();
        if ms > 1500 {
            eprintln!("spotify poll slow: {ms} ms");
        }
        match polled {
            Ok(s) => {
                let summary = describe(&s);
                if summary != w.last_summary {
                    eprintln!("spotify state: {summary} ({ms} ms)");
                    w.last_summary = summary;
                }
                if offline {
                    offline = false;
                    let _ = w.ui.upgrade_in_event_loop(|ui| ui.global::<SpotifyState>().set_status(SharedString::new()));
                }
                w.update_cover(&s);
                if let Some(id) = s.as_ref().and_then(|s| s.device.as_ref()).and_then(|d| d.id.clone()) {
                    if w.last_device.as_deref() != Some(id.as_str()) {
                        let _ = std::fs::write(last_device_path(), &id);
                        w.last_device = Some(id);
                    }
                }
                push_state(&w.ui, s.clone());
                w.state = s;
                next_poll = Instant::now() + POLL;
            }
            Err(e) => {
                eprintln!("spotify player: {e}");
                if !offline {
                    offline = true;
                    show_status(&w.ui, format!("Can't reach Spotify: {e}"));
                }
                next_poll = Instant::now() + Duration::from_secs(5);
            }
        }
    }
}

impl Worker {
    fn update_cover(&mut self, s: &Option<PlayerState>) {
        if s.is_none() {
            return; // keep the last cover while no session is active
        }
        let url = s
            .as_ref()
            .and_then(|s| s.item.as_ref())
            .and_then(|i| api::pick_image(i.images(), COVER_PX).map(str::to_string));
        if url == self.cover_url {
            return;
        }
        self.cover_url = url.clone();
        let t0 = Instant::now();
        let art = url.and_then(|u| api::fetch_decoded(&self.images, &u).map_err(|e| eprintln!("cover: {e}")).ok()).map(|img| {
            let cover = api::square(&img, COVER_PX);
            let (back, palette) = api::backdrop(&img, BACKDROP_W, BACKDROP_H);
            (cover, back, palette)
        });
        if art.is_some() {
            eprintln!("spotify cover + backdrop ready in {} ms", t0.elapsed().as_millis());
        }
        let _ = self.ui.upgrade_in_event_loop(move |ui| {
            let st = ui.global::<SpotifyState>();
            match art {
                Some(((data, w, h), (bdata, bw, bh), pal)) => {
                    let c = |[r, g, b]: [u8; 3]| slint::Color::from_rgb_u8(r, g, b);
                    st.set_cover(rgb_image(&data, w, h));
                    st.set_has_cover(true);
                    st.set_backdrop(rgb_image(&bdata, bw, bh));
                    st.set_has_backdrop(true);
                    st.set_tint(c(pal.tint));
                    st.set_page_bg(c(pal.bg));
                    st.set_panel_bg(c(pal.panel));
                }
                None => {
                    st.set_has_cover(false);
                    st.set_has_backdrop(false);
                }
            }
        });
    }

    fn run(&mut self, cmd: Cmd) -> Result<(), String> {
        let s = self.state.clone().unwrap_or_default();
        let preferred = self.last_device.clone();
        match cmd {
            Cmd::Wake => Ok(()),
            Cmd::TogglePlay(play) => {
                if play { self.client.resume(preferred.as_deref()) } else { self.client.pause() }
            }
            Cmd::Next => self.client.next(),
            Cmd::Prev => self.client.prev(),
            Cmd::Shuffle(on) => self.client.shuffle(on),
            Cmd::Repeat(mode) => self.client.repeat(match mode {
                1 => "context",
                2 => "track",
                _ => "off",
            }),
            Cmd::Seek(f) => {
                let dur = s.item.as_ref().map(|i| i.duration_ms).unwrap_or(0);
                self.client.seek((dur as f32 * f) as i64)
            }
            Cmd::Volume(v) => self.client.volume((v * 100.0).round() as i64),
            Cmd::PlayUri(uri, name) => {
                let r = self.client.play_context(&uri, preferred.as_deref());
                let _ = self.ui.upgrade_in_event_loop(|ui| ui.global::<SpotifyState>().set_busy_uri(SharedString::new()));
                if r.is_ok() {
                    // Treat as playing right away; the poll fills in the track.
                    let _ = self.ui.upgrade_in_event_loop(move |ui| {
                        let st = ui.global::<SpotifyState>();
                        st.set_playing(true);
                        if !name.is_empty() {
                            st.set_artist(format!("Starting {name}…").into());
                        }
                    });
                }
                r
            }
            Cmd::Transfer(id) => self.client.transfer(&id, true),
            Cmd::PlayTrack { context, track, uris, index } => {
                let _ = (context, track);
                self.client.play_track(&uris, index, preferred.as_deref())
            }
            Cmd::LoadTracks(uri, generation) => {
                let r = self.client.open_tracks(&uri);
                let (rows, total, done, err) = match r {
                    Ok((c, rows, total)) => {
                        let done = c.done();
                        self.tracks = Some((generation, c));
                        (rows, total, done, None)
                    }
                    Err(e) => {
                        eprintln!("spotify playlist tracks: {e}");
                        self.tracks = None;
                        (Vec::new(), 0, true, Some(e))
                    }
                };
                publish_tracks(&self.ui, generation, rows, false, total, done, err);
                Ok(())
            }
            Cmd::LoadMore(generation) => {
                let Some((g, c)) = self.tracks.as_mut().filter(|(g, _)| *g == generation) else { return Ok(()) };
                let g = *g;
                let (rows, err) = match self.client.more_tracks(c) {
                    Ok(rows) => (rows, None),
                    Err(e) => {
                        eprintln!("spotify playlist more tracks: {e}");
                        (Vec::new(), Some(e))
                    }
                };
                let done = c.done() || err.is_some();
                publish_tracks(&self.ui, g, rows, true, 0, done, err);
                Ok(())
            }
            Cmd::LoadDevices => {
                let (devs, error) = match self.client.devices() {
                    Ok(devs) => (devs, String::new()),
                    Err(error) => (Vec::new(), error),
                };
                let _ = self.ui.upgrade_in_event_loop(move |ui| {
                    let st = ui.global::<SpotifyState>();
                    st.set_devices_loading(false);
                    st.set_devices_error(error.into());
                    let model: Vec<Dev> = devs
                        .into_iter()
                        .filter_map(|d| {
                            Some(Dev { id: d.id?.into(), name: d.name.into(), kind: d.kind.into(), active: d.is_active })
                        })
                        .collect();
                    st.set_devices(ModelRc::new(VecModel::from(model)));
                });
                Ok(())
            }
        }
    }
}

/// Rows kept alive around the visible part of a track list.
const WINDOW: usize = 32;
const WINDOW_STEP: usize = 8;

/// Adds a batch of songs to the open list (or replaces it) on the UI thread.
fn publish_tracks(ui: &slint::Weak<AppWindow>, generation: u64, rows: Vec<api::TrackRow>, append: bool, total: usize, done: bool, error: Option<String>) {
    let _ = ui.upgrade_in_event_loop(move |ui| {
        if LIST_GEN.with(|g| g.get()) != generation {
            return; // another playlist was opened meanwhile
        }
        let st = ui.global::<SpotifyState>();
        LIST_URIS.with(|u| {
            let mut u = u.borrow_mut();
            if !append {
                u.clear();
            }
            u.extend(rows.iter().map(|r| r.uri.clone()));
        });
        let items = rows.into_iter().map(|r| TrackItem {
            name: r.name.into(),
            artists: r.artists.into(),
            duration: fmt_ms(r.duration_ms).into(),
            uri: r.uri.into(),
        });
        let n = LIST_ROWS.with(|l| {
            let mut l = l.borrow_mut();
            if !append {
                l.clear();
            }
            l.extend(items);
            l.len()
        });
        st.set_track_count(n as i32);
        if !append {
            st.set_track_total(total as i32);
        }
        LIST_DONE.with(|d| d.set(done));
        LIST_FETCHING.with(|f| f.set(false));
        st.set_tracks_loading(false);
        if let Some(e) = error {
            st.set_tracks_error(format!("Couldn't load the songs. {e}").into());
        }
        let first = (st.get_window_start().max(0) as usize + WINDOW_STEP).min(n);
        show_window(&ui, first, true);
    });
}

/// Gives the UI the slice of rows around `first_visible`. The window moves in steps
/// so small scrolls don't touch it, and rows are updated in place. Asks for the
/// next batch of songs when the window gets near the end of what's loaded.
fn show_window(ui: &AppWindow, first_visible: usize, force: bool) {
    let st = ui.global::<SpotifyState>();
    let start = (first_visible / WINDOW_STEP * WINDOW_STEP).saturating_sub(WINDOW_STEP);
    let loaded = LIST_ROWS.with(|r| r.borrow().len());
    if first_visible + WINDOW * 2 >= loaded && !LIST_DONE.with(|d| d.get()) && !LIST_FETCHING.with(|f| f.get()) {
        LIST_FETCHING.with(|f| f.set(true));
        st.set_tracks_loading(true);
        LOAD_MORE.with(|l| {
            if let Some(f) = l.borrow().as_ref() {
                f()
            }
        });
    }
    let shown = LIST_MODEL.with(|m| m.row_count());
    let want = WINDOW.min(loaded.saturating_sub(start.min(loaded)));
    if !force && start as i32 == st.get_window_start() && shown == want {
        return;
    }
    let rows = LIST_ROWS.with(|r| {
        let r = r.borrow();
        let s = start.min(r.len());
        r[s..(s + WINDOW).min(r.len())].to_vec()
    });
    st.set_window_start(start as i32);
    LIST_MODEL.with(|m| {
        if m.row_count() == rows.len() {
            for (i, row) in rows.into_iter().enumerate() {
                if m.row_data(i).as_ref() != Some(&row) {
                    m.set_row_data(i, row);
                }
            }
        } else {
            m.set_vec(rows);
        }
    });
}

fn fmt_ms(ms: i64) -> String {
    let s = ms.max(0) / 1000;
    format!("{}:{:02}", s / 60, s % 60)
}

fn push_state(ui: &slint::Weak<AppWindow>, s: Option<PlayerState>) {
    let _ = ui.upgrade_in_event_loop(move |ui| {
        let st = ui.global::<SpotifyState>();
        let Some(s) = s else {
            lyrics::set_track(&ui, None);
            // No active session (Spotify returns this when the playing device goes
            // idle, e.g. a phone app in the background). Keep showing the last
            // track as paused so the screen doesn't flash empty; play resumes it
            // on the last device.
            st.set_device_name(SharedString::new());
            if !held(|h| h.playing) {
                st.set_playing(false);
                CLOCK.with(|c| c.set(Clock { pos_ms: clock_now(), playing: false, at: Instant::now(), ..c.get() }));
            }
            if st.get_duration_ms() == 0 {
                st.set_song_title("Nothing playing".into());
                st.set_artist("Pick a playlist, or start Spotify on any device".into());
            }
            return;
        };
        let empty = api::Item::default();
        let item = s.item.as_ref().unwrap_or(&empty);
        st.set_song_title(if item.name.is_empty() { "Nothing playing".into() } else { item.name.as_str().into() });
        st.set_artist(item.subtitle().into());
        st.set_current_uri(item.uri.as_str().into());
        let playing = if held(|h| h.playing) { st.get_playing() } else { s.is_playing };
        st.set_playing(playing);
        if !held(|h| h.shuffle) {
            st.set_shuffle(s.shuffle_state);
        }
        if !held(|h| h.repeat) {
            st.set_repeat_mode(match s.repeat_state.as_str() {
                "context" => 1,
                "track" => 2,
                _ => 0,
            });
        }
        st.set_duration_ms(item.duration_ms as i32);
        let no = &s.actions.disallows;
        st.set_can_shuffle(!no.toggling_shuffle);
        st.set_can_repeat(!no.toggling_repeat_context);
        st.set_can_seek(!no.seeking);
        st.set_can_next(!no.skipping_next);
        st.set_can_prev(!no.skipping_prev);
        if let Some(d) = &s.device {
            st.set_device_name(d.name.as_str().into());
            st.set_volume_supported(d.supports_volume && d.volume_percent.is_some());
            if let Some(v) = d.volume_percent {
                if !held(|h| h.volume) {
                    st.set_volume(v as f32 / 100.0);
                }
            }
        }
        if !held(|h| h.position) {
            CLOCK.with(|c| {
                c.set(Clock { pos_ms: s.progress_ms.unwrap_or(0), dur_ms: item.duration_ms, playing, at: Instant::now() })
            });
        } else {
            CLOCK.with(|c| c.set(Clock { dur_ms: item.duration_ms, playing, ..c.get() }));
        }
        st.set_position_ms(clock_now() as i32);
        lyrics::set_track(&ui, s.item.as_ref());
    });
}

/// Shows the playlist names right away, then fills in cover art in the background.
fn load_playlists(lists: Vec<api::Playlist>, ui: slint::Weak<AppWindow>) {
    let names: Vec<(String, String)> = lists.iter().map(|p| (p.name.clone(), p.uri.clone())).collect();
    let _ = ui.upgrade_in_event_loop(move |ui| {
        let tiles: Vec<Tile> = names
            .into_iter()
            .map(|(name, uri)| Tile { name: name.into(), uri: uri.into(), art: Image::default(), has_art: false })
            .collect();
        ui.global::<SpotifyState>().set_playlists(ModelRc::new(VecModel::from(tiles)));
    });
    std::thread::spawn(move || {
        let agent = api::agent();
        for (i, p) in lists.iter().enumerate() {
            let Some(url) = api::pick_image(&p.images, 300) else { continue };
            let Ok((data, w, h)) = api::fetch_image(&agent, url, TILE_PX) else { continue };
            let uri = p.uri.clone();
            let _ = ui.upgrade_in_event_loop(move |ui| {
                let model = ui.global::<SpotifyState>().get_playlists();
                if let Some(mut t) = slint::Model::row_data(&model, i).filter(|t| t.uri == uri.as_str()) {
                    t.art = rgb_image(&data, w, h);
                    t.has_art = true;
                    slint::Model::set_row_data(&model, i, t);
                }
            });
        }
    });
}
