//! Sloppy Deck: pages of eight buttons, each a list of steps (step.rs) that run.rs carries out
//! with the other modules and the PC (link.rs). The assistant (modules/ask) uses the same steps.
//!
//! The layout is ~/.config/assistant/deck.json. While the page is open the PC is asked for its
//! state every 3 s; the connection closes a minute after the page does.

pub mod icons;
pub mod link;
pub mod run;
pub mod step;
pub mod world;

use crate::modules::{smarthome, t3};
use crate::platform::power::ScreenPower;
use crate::{AppState, AppWindow, DeckItem, DeckState, DeckTile};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use slint::{Color, ComponentHandle, Model as _, ModelRc, SharedString, Timer, TimerMode, VecModel};
use std::cell::RefCell;
use std::collections::HashMap;
use std::io::Write;
use std::rc::Rc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc;
use std::time::{Duration, Instant, SystemTime};
use step::Step;
use world::World;

pub const SLOTS: usize = 8;
const MAX_PAGES: usize = 7;
const MAX_STEPS: usize = 8;
const PC_EVERY: Duration = Duration::from_secs(3);
/// After a failed connection, leave the PC alone this long (taps still try at once).
const PC_RETRY: Duration = Duration::from_secs(15);
const DEVICES_EVERY: Duration = Duration::from_secs(15);
const AGENTS_EVERY: Duration = Duration::from_secs(15);
const HANG_UP: Duration = Duration::from_secs(60);

const CYAN: u32 = 0x22d3ee;
const AMBER: u32 = 0xffc53d;
const GREEN: u32 = 0x3ddc97;
const RED: u32 = 0xf2555a;
const SPOTIFY: u32 = 0x1ed760;

// ---------------------------------------------------------------- layout file

#[derive(Clone, Serialize, Deserialize, PartialEq, Debug)]
pub struct Button {
    pub name: String,
    pub icon: String,
    pub steps: Vec<String>,
}

impl Button {
    pub fn steps(&self) -> Vec<Step> {
        self.steps.iter().filter_map(|s| Step::parse(s)).collect()
    }
}

#[derive(Clone, Serialize, Deserialize, PartialEq, Debug)]
pub struct Page {
    pub name: String,
    pub buttons: Vec<Option<Button>>,
}

#[derive(Serialize, Deserialize)]
struct Layout {
    pages: Vec<Page>,
}

fn layout_path() -> std::path::PathBuf {
    crate::settings::config_dir().join("deck.json")
}

fn load_layout() -> Option<Vec<Page>> {
    let path = layout_path();
    let text = std::fs::read_to_string(&path).ok()?;
    match serde_json::from_str::<Layout>(&text) {
        Ok(l) if !l.pages.is_empty() => Some(
            l.pages
                .into_iter()
                .map(|mut p| {
                    p.buttons.resize(SLOTS, None);
                    p
                })
                .collect(),
        ),
        other => {
            // Never overwrite a layout that can't be read: set it aside.
            eprintln!("deck: deck.json is unusable, kept as deck.json.broken: {:?}", other.err());
            let _ = std::fs::rename(&path, path.with_extension("json.broken"));
            None
        }
    }
}

fn save_layout(pages: &[Page]) -> std::io::Result<()> {
    let path = layout_path();
    std::fs::create_dir_all(path.parent().unwrap())?;
    let tmp = path.with_extension("json.tmp");
    std::fs::write(&tmp, serde_json::to_vec_pretty(&Layout { pages: pages.to_vec() })?)?;
    std::fs::rename(tmp, path)
}

/// The first layout, from what this tablet has.
fn starter(light: Option<&smarthome::Light>, pc: Option<&str>) -> Vec<Page> {
    let b = |name: &str, icon: &str, steps: &[String]| (!steps.is_empty()).then(|| Button { name: name.into(), icon: icon.into(), steps: steps.to_vec() });
    let keys = |s: &[&str]| s.iter().map(|s| s.to_string()).collect::<Vec<_>>();
    let lamp = |set: &str| light.map(|l| format!("light:{}:{}:{set}", l.device, l.dp));
    let name = light.map_or("Light", |l| l.name.as_str());
    let with = |first: Option<String>, rest: &[&str]| first.into_iter().chain(keys(rest)).collect::<Vec<_>>();
    let sleep = pc.map(|p| format!("sleep:{p}"));
    let night: Vec<String> = keys(&["music:pause"]).into_iter().chain(lamp("off")).chain(sleep.clone()).collect();
    let light_button = b(name, "bulb", &with(lamp("toggle"), &[]));
    let page = |name: &str, mut buttons: Vec<Option<Button>>| {
        buttons.resize(SLOTS, None);
        Page { name: name.into(), buttons }
    };
    vec![
        page("Desk", vec![
            b("Mic", "mic", &keys(&["pc:mic:toggle"])),
            light_button.clone(),
            b("Focus", "clock", &keys(&["timer:25"])),
            b("T3 Code", "code", &keys(&["open:t3"])),
            b("Lock PC", "lock", &keys(&["pc:lock"])),
            b("PC stats", "chart", &keys(&["pc:stats"])),
            b("Work mode", "bolt", &with(lamp("on"), &["music:play", "timer:25"])),
            b("Good night", "moon", &night),
        ]),
        page("Code", vec![
            b("T3 Code", "code", &keys(&["open:t3"])),
            b("Terminal", "terminal", &keys(&["open:terminal"])),
            b("PC stats", "chart", &keys(&["pc:stats"])),
            b("Mic", "mic", &keys(&["pc:mic:toggle"])),
        ]),
        page("Room", vec![
            light_button.clone(),
            b("Music", "music", &keys(&["music:toggle"])),
            b("PC sound", "volume", &keys(&["pc:mute:toggle"])),
            b("Next song", "next", &keys(&["music:next"])),
            b("Wake PC", "power", &pc.map(|p| format!("wake:{p}")).into_iter().collect::<Vec<_>>()),
            b("Sleep PC", "moon", &sleep.into_iter().collect::<Vec<_>>()),
            b("Screen off", "screen", &keys(&["screen:off"])),
            b("Good night", "moon", &night),
        ]),
        page("Study", vec![
            b("Study", "book", &with(lamp("on"), &["pc:mic:off", "timer:45"])),
            b("Break", "coffee", &keys(&["timer:5"])),
            b("Focus", "clock", &keys(&["timer:25"])),
            light_button,
            b("Music", "music", &keys(&["music:toggle"])),
            b("Next song", "next", &keys(&["music:next"])),
        ]),
    ]
}

// ---------------------------------------------------------------- model

/// The button being edited.
struct Draft {
    page: usize,
    slot: usize,
    /// None: named after its first step.
    name: Option<String>,
    icon: Option<String>,
    steps: Vec<Step>,
}

enum Confirm {
    Run(usize, usize),
    DeletePage(usize),
}

#[derive(Default)]
struct Model {
    pages: Vec<Page>,
    page: usize,
    edit: bool,
    moving: Option<(usize, usize)>,
    draft: Option<Draft>,
    group: usize,
    /// What the picker shows, row by row.
    offered: Vec<Offer>,
    confirm: Option<Confirm>,
    /// Buttons at work: (page, slot) -> step number.
    busy: HashMap<(usize, usize), usize>,
    pc: Option<Value>,
    pc_error: String,
    pc_asked: Option<Instant>,
    devices_asked: Option<Instant>,
    /// End and length in minutes. Wall clock, so time spent suspended counts.
    timer: Option<(SystemTime, u16)>,
    last_visible: Option<Instant>,
    message_gen: u32,
}

#[derive(Clone)]
enum Offer {
    Step(Step),
    Icon(&'static str),
}

thread_local! {
    static UI: RefCell<Option<slint::Weak<AppWindow>>> = const { RefCell::new(None) };
    static MODEL: RefCell<Model> = RefCell::new(Model::default());
    static SCREEN: RefCell<Option<Rc<ScreenPower>>> = const { RefCell::new(None) };
    static TILES: Rc<VecModel<DeckTile>> = Rc::new(VecModel::default());
}

static ASKING_PC: AtomicBool = AtomicBool::new(false);

fn model<R>(f: impl FnOnce(&mut Model) -> R) -> R {
    MODEL.with(|m| f(&mut m.borrow_mut()))
}

fn with_ui(f: impl FnOnce(&AppWindow)) {
    if let Some(ui) = UI.with(|u| u.borrow().as_ref().and_then(|w| w.upgrade())) {
        f(&ui);
    }
}

/// Run `f` on the UI thread and wait for its answer. Only for worker threads.
pub fn on_ui<R: Send + 'static>(f: impl FnOnce(&AppWindow) -> R + Send + 'static) -> Option<R> {
    let (tx, rx) = mpsc::channel();
    slint::invoke_from_event_loop(move || {
        with_ui(|ui| {
            let _ = tx.send(f(ui));
        })
    })
    .ok()?;
    rx.recv().ok()
}

pub fn pc_name() -> String {
    link::config().map_or("PC".into(), |c| c.name)
}

pub fn world(ui: &AppWindow) -> World {
    let (pc, timer) = model(|m| (m.pc.clone(), m.timer));
    let timer = timer.map(|(end, minutes)| (end.duration_since(SystemTime::now()).map_or(0, |d| d.as_secs_f32().ceil() as u64), minutes));
    World::now(ui, pc.as_ref(), timer)
}

pub fn pc_summary(w: &World) -> String {
    if !w.pc_online {
        return "Not connected".into();
    }
    let mut parts = vec![format!("CPU {}%", w.pc["cpu"]), format!("memory {}%", w.pc["mem"])];
    if let Some(g) = w.pc["gpu"].as_i64() {
        parts.push(format!("GPU {g}% at {}°C", w.pc["gpuTemp"]));
    }
    parts.join(" · ")
}

/// Show a line at the bottom of the page for a few seconds.
fn say(text: impl Into<SharedString>, error: bool) {
    let text = text.into();
    let generation = model(|m| {
        m.message_gen = m.message_gen.wrapping_add(1);
        m.message_gen
    });
    with_ui(|ui| {
        let st = ui.global::<DeckState>();
        st.set_message(text);
        st.set_message_error(error);
    });
    Timer::single_shot(Duration::from_secs(if error { 8 } else { 4 }), move || {
        if model(|m| m.message_gen) == generation {
            with_ui(|ui| ui.global::<DeckState>().set_message(SharedString::new()));
        }
    });
}

// ---------------------------------------------------------------- PC and timer

pub fn pc_answered(r: Result<Value, String>) {
    model(|m| {
        m.pc_asked = Some(Instant::now());
        match r {
            Ok(v) => {
                m.pc = Some(v);
                m.pc_error.clear();
            }
            Err(e) => {
                m.pc = None;
                m.pc_error = e;
            }
        }
    });
    with_ui(show);
}

fn ask_pc() {
    if ASKING_PC.swap(true, Ordering::SeqCst) {
        return;
    }
    std::thread::spawn(|| {
        let r = link::request(json!({ "op": "stats" }), Duration::from_secs(10));
        ASKING_PC.store(false, Ordering::SeqCst);
        let _ = slint::invoke_from_event_loop(move || pc_answered(r));
    });
}

pub fn set_timer(minutes: Option<u16>) {
    model(|m| m.timer = minutes.map(|n| (SystemTime::now() + Duration::from_secs(n as u64 * 60), n)));
    with_ui(show);
}

fn timer_done(minutes: u16) {
    if let Some(s) = SCREEN.with(|s| s.borrow().clone()) {
        s.set_on(true);
        s.poke();
    }
    let text = format!("{minutes} minutes are up");
    with_ui(|ui| {
        let app = ui.global::<AppState>();
        app.set_osd_text(text.as_str().into());
        app.set_osd_visible(true);
    });
    Timer::single_shot(Duration::from_secs(12), move || {
        with_ui(|ui| {
            let app = ui.global::<AppState>();
            if app.get_osd_text() == text.as_str() {
                app.set_osd_visible(false);
            }
        })
    });
    std::thread::spawn(|| {
        if let Err(e) = chime() {
            eprintln!("deck: chime: {e}");
        }
    });
}

/// Three soft rising notes, twice, on the tablet's speakers.
fn chime() -> std::io::Result<()> {
    const RATE: usize = 16000;
    let mut pcm = Vec::new();
    for _ in 0..2 {
        for hz in [659.3f32, 784.0, 1046.5] {
            pcm.extend((0..RATE * 28 / 100).flat_map(|i| {
                let t = i as f32 / RATE as f32;
                let envelope = (t * 120.0).min(1.0) * (-t * 9.0).exp();
                (((t * hz * std::f32::consts::TAU).sin() * envelope * 20000.0) as i16).to_le_bytes()
            }));
        }
        pcm.extend(std::iter::repeat_n(0u8, RATE));
    }
    let mut p = std::process::Command::new("aplay")
        .args(["-q", "-t", "raw", "-f", "S16_LE", "-r", "16000", "-c", "1"])
        .stdin(std::process::Stdio::piped())
        .spawn()?;
    p.stdin.take().unwrap().write_all(&pcm)?;
    p.wait().map(drop)
}

/// Once a second.
fn tick() {
    let ended = model(|m| match m.timer {
        Some((end, minutes)) if SystemTime::now() >= end => {
            m.timer = None;
            Some(minutes)
        }
        _ => None,
    });
    if let Some(minutes) = ended {
        timer_done(minutes);
    }
    let on = SCREEN.with(|s| s.borrow().as_ref().is_none_or(|s| s.is_on()));
    let mut page = String::new();
    with_ui(|ui| page = ui.global::<AppState>().get_current().into());
    if on && matches!(page.as_str(), "deck" | "ask") {
        let due = |last: Option<Instant>, every: Duration| last.is_none_or(|t| t.elapsed() >= every);
        let (pc, devices) = model(|m| {
            m.last_visible = Some(Instant::now());
            let every = if m.pc_error.is_empty() { PC_EVERY } else { PC_RETRY };
            (due(m.pc_asked, every), due(m.devices_asked, DEVICES_EVERY))
        });
        if pc {
            ask_pc();
        }
        if devices {
            model(|m| m.devices_asked = Some(Instant::now()));
            smarthome::refresh_devices();
        }
        t3::refresh_agents(AGENTS_EVERY);
        if page == "deck" {
            with_ui(show);
        }
    } else if model(|m| m.last_visible.is_some_and(|t| t.elapsed() > HANG_UP)) {
        model(|m| {
            m.last_visible = None;
            m.pc = None;
            m.pc_asked = None;
        });
        std::thread::spawn(link::close_idle);
    }
}

// ---------------------------------------------------------------- tiles

fn rgb(c: u32) -> Color {
    Color::from_argb_encoded(0xff00_0000 | c)
}

struct Look {
    detail: String,
    on: bool,
    tone: u32,
    /// Bar along the bottom, 0..1; negative: none.
    level: f32,
    ready: bool,
}

fn look(steps: &[Step], w: &World) -> Look {
    let plain = |detail: String| Look { detail, on: false, tone: CYAN, level: -1.0, ready: true };
    // A running timer shows on the button that starts one of that length.
    if let Some((left, total)) = w.timer.filter(|t| steps.contains(&Step::Timer(t.1))) {
        return Look { on: true, level: left as f32 / (total as f32 * 60.0), ..plain(format!("{}:{:02}", left / 60, left % 60)) };
    }
    let [step] = steps else {
        return plain(format!("{} steps", steps.len()));
    };
    if step.needs_pc() && !w.pc_online {
        return Look { ready: false, ..plain(format!("{} offline", w.pc_name)) };
    }
    match step {
        Step::Light { device, dp, .. } => match w.light(device, dp) {
            None => Look { ready: false, ..plain("Not set up".into()) },
            Some(l) if !l.online => Look { ready: false, ..plain("Connecting…".into()) },
            Some(l) => Look { on: l.on, tone: AMBER, ..plain(if l.pending { "Switching…" } else if l.on { "On" } else { "Off" }.into()) },
        },
        Step::PlayPause | Step::Play | Step::Pause => Look { on: w.playing, tone: SPOTIFY, ..plain(if w.playing { w.song.clone() } else { "Paused".into() }) },
        Step::Playlist(_) => plain("Playlist".into()),
        Step::Next | Step::Previous | Step::MusicVolume(_) => plain("Spotify".into()),
        Step::Mic(_) => match w.pc["mic"].as_bool() {
            Some(true) => Look { on: true, tone: GREEN, ..plain("Live".into()) },
            Some(false) => Look { on: true, tone: RED, ..plain("Muted".into()) },
            None => Look { ready: false, ..plain("No microphone".into()) },
        },
        Step::Mute(_) | Step::PcVolume(_) | Step::PcVolumeBy(_) => {
            let v = w.pc["volume"].as_i64().unwrap_or(0);
            let muted = w.pc["muted"].as_bool().unwrap_or(false);
            Look { on: muted, tone: RED, level: v as f32 / 100.0, ..plain(if muted { "Muted".into() } else { format!("{v}%") }) }
        }
        Step::PcStats => {
            let cpu = w.pc["cpu"].as_i64().unwrap_or(0);
            Look { level: cpu as f32 / 100.0, ..plain(format!("CPU {cpu}% · RAM {}%", w.pc["mem"])) }
        }
        Step::Lock => plain(if w.pc["locked"] == true { "Locked" } else { "Unlocked" }.into()),
        Step::App(_) | Step::Url(_) | Step::Command(_) => plain(w.pc_name.clone()),
        Step::Sleep(d) | Step::Wake(d) | Step::SpotifyOn(d) | Step::Ssh(d) => match w.device(d) {
            Some(d) if d.online => plain("Online".into()),
            Some(_) => plain("Offline".into()),
            None => Look { ready: false, ..plain("Not found".into()) },
        },
        Step::Open(p) if p == "t3" => match &w.agents {
            None => plain("Not connected".into()),
            Some(a) => {
                let waiting = a.iter().filter(|a| a.waiting).count();
                match (waiting, a.len() - waiting) {
                    (0, 0) => plain("Nothing running".into()),
                    (0, n) => Look { on: true, ..plain(format!("{n} running")) },
                    (n, _) => Look { on: true, tone: AMBER, ..plain(format!("{n} need you")) },
                }
            }
        },
        Step::Open(_) | Step::ScreenOff => plain("Tablet".into()),
        Step::Timer(m) => plain(format!("{m} min")),
        Step::TimerStop => plain(if w.timer.is_some() { "Running" } else { "No timer" }.into()),
        Step::Wait(_) => plain(String::new()),
    }
}

fn tiles(m: &Model, w: &World) -> Vec<DeckTile> {
    let Some(page) = m.pages.get(m.page) else { return Vec::new() };
    page.buttons
        .iter()
        .enumerate()
        .map(|(slot, b)| {
            let moving = m.moving == Some((m.page, slot));
            let Some(b) = b else { return DeckTile { empty: true, moving, level: -1.0, ..Default::default() } };
            let steps = b.steps();
            let l = look(&steps, w);
            let busy = m.busy.get(&(m.page, slot));
            DeckTile {
                name: b.name.as_str().into(),
                icon: icons::path(&b.icon).into(),
                detail: match busy {
                    Some(i) if steps.len() > 1 => format!("Step {} of {}", i + 1, steps.len()).into(),
                    Some(_) => "Working…".into(),
                    None => l.detail.into(),
                },
                on: l.on,
                tone: rgb(l.tone),
                level: l.level,
                ready: l.ready || busy.is_some(),
                busy: busy.is_some(),
                empty: false,
                moving,
            }
        })
        .collect()
}

/// Change only the rows that differ, so an idle page isn't redrawn.
fn sync<T: Clone + PartialEq + 'static>(model: &VecModel<T>, rows: Vec<T>) {
    if model.row_count() != rows.len() {
        return model.set_vec(rows);
    }
    for (i, r) in rows.into_iter().enumerate() {
        if model.row_data(i).as_ref() != Some(&r) {
            model.set_row_data(i, r);
        }
    }
}

fn show(ui: &AppWindow) {
    let w = world(ui);
    let st = ui.global::<DeckState>();
    model(|m| {
        TILES.with(|t| sync(t, tiles(m, &w)));
        st.set_page(m.page as i32);
        st.set_edit(m.edit);
        st.set_moving(m.moving.is_some());
        st.set_can_add_page(m.pages.len() < MAX_PAGES);
        st.set_can_delete_page(m.pages.len() > 1);
        st.set_pc_name(w.pc_name.as_str().into());
        st.set_pc_online(w.pc_online);
        st.set_pc_text(if w.pc_online { format!("{}%", w.pc["cpu"]) } else if m.pc_error.is_empty() { "…".into() } else { "offline".into() }.into());
    });
    st.set_timer_text(w.timer.map_or(String::new(), |(left, _)| format!("{}:{:02}", left / 60, left % 60)).into());
}

fn show_pages() {
    let names: Vec<SharedString> = model(|m| m.pages.iter().map(|p| p.name.as_str().into()).collect());
    with_ui(|ui| {
        ui.global::<DeckState>().set_pages(ModelRc::new(VecModel::from(names)));
        show(ui);
    });
}

fn save() {
    if let Err(e) = model(|m| save_layout(&m.pages)) {
        say(format!("The deck couldn't be saved: {e}"), true);
    }
}

// ---------------------------------------------------------------- running

fn tap(slot: usize) {
    if model(|m| m.edit) {
        return tap_edit(slot);
    }
    let page = model(|m| m.page);
    let Some(button) = model(|m| m.pages.get(page)?.buttons.get(slot)?.clone()) else { return open_editor(slot) };
    let steps = button.steps();
    if steps.is_empty() {
        return open_editor(slot);
    }
    // The button that started the running timer stops it.
    if let [Step::Timer(n)] = steps[..] {
        if model(|m| m.timer.is_some_and(|t| t.1 == n)) {
            return set_timer(None);
        }
    }
    if let Some(s) = steps.iter().find(|s| s.disruptive()) {
        let mut label = String::new();
        with_ui(|ui| label = s.label(&world(ui)));
        model(|m| m.confirm = Some(Confirm::Run(page, slot)));
        let text = if steps.len() == 1 { "Work that is still running there will pause.".into() } else { format!("It has {} steps, including “{label}”. Work still running there will pause.", steps.len()) };
        return ask_first(&format!("{}?", button.name), &text, "Go ahead");
    }
    run_button(page, slot, steps);
}

fn run_button(page: usize, slot: usize, steps: Vec<Step>) {
    let at = (page, slot);
    if model(|m| m.busy.insert(at, 0).is_some()) {
        return;
    }
    with_ui(show);
    let names: Vec<String> = {
        let mut n = Vec::new();
        with_ui(|ui| {
            let w = world(ui);
            n = steps.iter().map(|s| s.label(&w)).collect();
        });
        n
    };
    run::start(
        steps,
        move |i| {
            model(|m| m.busy.insert(at, i));
            with_ui(show);
        },
        move |results| {
            model(|m| m.busy.remove(&at));
            with_ui(show);
            let failed: Vec<String> = names
                .iter()
                .zip(&results)
                .filter_map(|(n, r)| r.as_ref().err().map(|e| if results.len() > 1 { format!("{n}: {e}") } else { e.clone() }))
                .collect();
            if !failed.is_empty() {
                say(failed.join(" · "), true);
            } else if let Some(text) = results.iter().rev().find_map(|r| r.as_ref().ok()?.clone()) {
                say(text, false);
            }
        },
    );
}

fn ask_first(title: &str, text: &str, yes: &str) {
    with_ui(|ui| {
        let st = ui.global::<DeckState>();
        st.set_confirm_title(title.into());
        st.set_confirm_text(text.into());
        st.set_confirm_yes(yes.into());
        st.set_confirm_open(true);
    });
}

fn answered(yes: bool) {
    with_ui(|ui| ui.global::<DeckState>().set_confirm_open(false));
    let what = model(|m| m.confirm.take());
    if !yes {
        return;
    }
    match what {
        Some(Confirm::Run(page, slot)) => {
            if let Some(b) = model(|m| m.pages.get(page)?.buttons.get(slot)?.clone()) {
                run_button(page, slot, b.steps());
            }
        }
        Some(Confirm::DeletePage(page)) => {
            model(|m| {
                if m.pages.len() > 1 && page < m.pages.len() {
                    m.pages.remove(page);
                    m.moving = None;
                    m.page = m.page.min(m.pages.len() - 1);
                }
            });
            save();
            show_pages();
        }
        None => {}
    }
}

// ---------------------------------------------------------------- editing

/// Put the button being moved into `slot` of the open page; whatever is there takes its old place.
fn drop_moving(slot: usize) -> bool {
    model(|m| {
        let Some((page, from)) = m.moving.take() else { return false };
        let moving = m.pages[page].buttons[from].take();
        let to = m.page;
        let there = if (page, from) == (to, slot) { None } else { m.pages[to].buttons[slot].take() };
        m.pages[page].buttons[from] = there;
        m.pages[to].buttons[slot] = moving;
        true
    })
}

fn tap_edit(slot: usize) {
    let moved = drop_moving(slot);
    if moved {
        save();
        with_ui(show);
    } else {
        open_editor(slot);
    }
}

fn open_editor(slot: usize) {
    model(|m| {
        let page = m.page;
        let b = m.pages.get(page).and_then(|p| p.buttons.get(slot)).cloned().flatten();
        m.draft = Some(match b {
            Some(b) => Draft { page, slot, steps: b.steps(), name: Some(b.name), icon: Some(b.icon) },
            None => Draft { page, slot, name: None, icon: None, steps: Vec::new() },
        });
    });
    with_ui(|ui| {
        let st = ui.global::<DeckState>();
        let groups: Vec<SharedString> = step::GROUPS.iter().chain(&["Icon"]).map(|g| (*g).into()).collect();
        st.set_groups(ModelRc::new(VecModel::from(groups)));
        st.set_editor_new(model(|m| m.pages[m.page].buttons[slot].is_none()));
        st.set_editor_open(true);
    });
    show_group(model(|m| m.group));
    show_draft();
}

fn show_group(group: usize) {
    with_ui(|ui| {
        let w = world(ui);
        let st = ui.global::<DeckState>();
        let offered: Vec<Offer> = match step::GROUPS.get(group) {
            Some(g) => step::catalogue(g, &w).into_iter().map(Offer::Step).collect(),
            None => icons::ICONS.iter().map(|i| Offer::Icon(i.0)).collect(),
        };
        let rows: Vec<DeckItem> = offered
            .iter()
            .map(|o| match o {
                Offer::Step(s) => DeckItem { label: s.label(&w).into(), icon: icons::path(s.icon()).into() },
                Offer::Icon(i) => DeckItem { label: (*i).into(), icon: icons::path(i).into() },
            })
            .collect();
        st.set_group_hint(
            match step::GROUPS.get(group) {
                _ if !rows.is_empty() => "",
                Some(&"Apps") if !w.pc_online => "The PC's apps show up once it is connected.",
                Some(&"Apps") => "No apps found on the PC.",
                Some(&"Lights") => "No lights yet. Add them from the PC with scripts/tuya-keys.py.",
                _ => "Nothing is set up here yet.",
            }
            .into(),
        );
        st.set_group(group as i32);
        st.set_items(ModelRc::new(VecModel::from(rows)));
        model(|m| {
            m.group = group;
            m.offered = offered;
        });
    });
}

fn draft_button(d: &Draft, w: &World) -> Button {
    let first = d.steps.first();
    let auto = match (first, d.steps.len()) {
        (None, _) => "New button".into(),
        (Some(s), 1) => s.label(w),
        (Some(s), n) => format!("{} +{}", s.label(w), n - 1),
    };
    Button {
        name: d.name.clone().unwrap_or(auto).chars().take(40).collect(),
        icon: d.icon.clone().unwrap_or_else(|| if d.steps.len() > 1 { "bolt".into() } else { first.map_or("bolt", Step::icon).into() }),
        steps: d.steps.iter().map(Step::key).collect(),
    }
}

fn show_draft() {
    with_ui(|ui| {
        let w = world(ui);
        let st = ui.global::<DeckState>();
        model(|m| {
            let Some(d) = &m.draft else { return };
            let b = draft_button(d, &w);
            st.set_draft_name(b.name.into());
            st.set_draft_icon(icons::path(&b.icon).into());
            let rows: Vec<DeckItem> = d.steps.iter().map(|s| DeckItem { label: s.label(&w).into(), icon: icons::path(s.icon()).into() }).collect();
            st.set_draft_steps(ModelRc::new(VecModel::from(rows)));
        });
    });
}

fn pick(row: usize) {
    let full = model(|m| {
        let offer = m.offered.get(row).cloned()?;
        let d = m.draft.as_mut()?;
        match offer {
            Offer::Icon(i) => d.icon = Some(i.into()),
            Offer::Step(_) if d.steps.len() >= MAX_STEPS => return Some(()),
            Offer::Step(s) => d.steps.push(s),
        }
        None
    });
    if full.is_some() {
        say(format!("A button can have {MAX_STEPS} steps"), true);
    }
    show_draft();
}

fn close_editor() {
    model(|m| m.draft = None);
    with_ui(|ui| {
        let st = ui.global::<DeckState>();
        st.set_naming(SharedString::new());
        st.set_editor_open(false);
        show(ui);
    });
}

/// Store the draft (or clear its slot) and leave the editor.
fn store_draft(keep: bool) {
    with_ui(|ui| {
        let w = world(ui);
        model(|m| {
            let Some(d) = &m.draft else { return };
            let b = (keep && !d.steps.is_empty()).then(|| draft_button(d, &w));
            if let Some(s) = m.pages.get_mut(d.page).and_then(|p| p.buttons.get_mut(d.slot)) {
                *s = b;
            }
        })
    });
    save();
    close_editor();
}

fn named(name: &str) {
    let name = name.trim();
    let mut what = String::new();
    with_ui(|ui| {
        let st = ui.global::<DeckState>();
        what = st.get_naming().into();
        st.set_naming(SharedString::new());
    });
    match what.as_str() {
        // An empty name goes back to the automatic one.
        "button" => {
            model(|m| {
                if let Some(d) = &mut m.draft {
                    d.name = (!name.is_empty()).then(|| name.into());
                }
            });
            show_draft();
        }
        "page" if !name.is_empty() => {
            model(|m| {
                let i = m.page;
                m.pages[i].name = name.chars().take(16).collect();
            });
            save();
            show_pages();
        }
        _ => {}
    }
}

fn add_page() {
    let added = model(|m| {
        if m.pages.len() >= MAX_PAGES {
            return false;
        }
        m.pages.push(Page { name: format!("Page {}", m.pages.len() + 1), buttons: vec![None; SLOTS] });
        m.page = m.pages.len() - 1;
        true
    });
    if added {
        save();
        show_pages();
    }
}

// ---------------------------------------------------------------- for the assistant

/// Put a button on the open page, or wherever there is room. Returns the page's name.
pub fn add_button(b: Button) -> Result<String, String> {
    let page = model(|m| {
        let free = |p: &Page| p.buttons.iter().position(Option::is_none);
        let order = std::iter::once(m.page).chain(0..m.pages.len());
        let mut found = order.filter_map(|i| Some((i, free(m.pages.get(i)?)?))).next();
        if found.is_none() && m.pages.len() < MAX_PAGES {
            m.pages.push(Page { name: format!("Page {}", m.pages.len() + 1), buttons: vec![None; SLOTS] });
            found = Some((m.pages.len() - 1, 0));
        }
        let (i, slot) = found.ok_or("The deck is full. Remove a button first.")?;
        m.pages[i].buttons[slot] = Some(b);
        m.page = i;
        Ok::<_, String>(m.pages[i].name.clone())
    })?;
    save();
    show_pages();
    Ok(page)
}

pub fn add_whole_page(name: String, buttons: Vec<Button>) -> Result<String, String> {
    model(|m| {
        if m.pages.len() >= MAX_PAGES {
            return Err(format!("The deck already has {MAX_PAGES} pages. Delete one first."));
        }
        let mut buttons: Vec<Option<Button>> = buttons.into_iter().map(Some).collect();
        buttons.resize(SLOTS, None);
        m.pages.push(Page { name: name.clone(), buttons });
        m.page = m.pages.len() - 1;
        Ok(())
    })?;
    save();
    show_pages();
    Ok(name)
}

// ---------------------------------------------------------------- wiring

pub struct Handle {
    _tick: Timer,
}

impl Handle {
    pub fn opened(&self) {
        model(|m| {
            m.edit = false;
            m.moving = None;
            if !m.pc_error.is_empty() {
                m.pc_asked = None;
            }
        });
        close_editor();
        // The page becomes current right after this call.
        Timer::single_shot(Duration::from_millis(1), tick);
    }
}

pub fn init(ui: &AppWindow, screen: &Rc<ScreenPower>) -> Handle {
    UI.with(|u| *u.borrow_mut() = Some(ui.as_weak()));
    SCREEN.with(|s| *s.borrow_mut() = Some(screen.clone()));
    let pages = load_layout().unwrap_or_else(|| starter(smarthome::lights().first(), link::config().ok().and_then(|c| c.peer).as_deref()));
    model(|m| m.pages = pages);
    let st = ui.global::<DeckState>();
    st.set_tiles(ModelRc::from(TILES.with(|t| t.clone())));

    st.on_select_page(|i| {
        model(|m| m.page = (i.max(0) as usize).min(m.pages.len().saturating_sub(1)));
        with_ui(show);
    });
    st.on_tap(|i| tap((i.max(0) as usize).min(SLOTS - 1)));
    st.on_toggle_edit(|| {
        model(|m| {
            m.edit = !m.edit;
            m.moving = None;
        });
        with_ui(show);
    });
    st.on_add_page(add_page);
    st.on_delete_page(|| {
        let (page, name, used) = model(|m| (m.page, m.pages[m.page].name.clone(), m.pages[m.page].buttons.iter().flatten().count()));
        model(|m| m.confirm = Some(Confirm::DeletePage(page)));
        ask_first(&format!("Delete {name}?"), &format!("Its {used} buttons go with it."), "Delete");
    });
    st.on_answer(answered);
    st.on_stop_timer(|| set_timer(None));
    st.on_dismiss(|| with_ui(|ui| ui.global::<DeckState>().set_message(SharedString::new())));
    st.on_select_group(|i| show_group(i.max(0) as usize));
    st.on_pick(|i| pick(i.max(0) as usize));
    st.on_remove_step(|i| {
        model(|m| {
            if let Some(d) = m.draft.as_mut().filter(|d| (i as usize) < d.steps.len()) {
                d.steps.remove(i as usize);
            }
        });
        show_draft();
    });
    st.on_editor_save(|| store_draft(true));
    st.on_editor_clear(|| store_draft(false));
    st.on_editor_cancel(close_editor);
    st.on_editor_move(|| {
        model(|m| {
            m.moving = m.draft.as_ref().map(|d| (d.page, d.slot));
            m.edit = true;
        });
        close_editor();
    });
    st.on_named(|n| named(&n));
    st.on_without_last(|t| {
        let mut t = t.to_string();
        t.pop();
        t.into()
    });

    let timer = Timer::default();
    timer.start(TimerMode::Repeated, Duration::from_secs(1), tick);
    show_pages();
    Handle { _tick: timer }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn lamp() -> smarthome::Light {
        smarthome::Light { device: "d1".into(), dp: "1".into(), name: "Lamp".into(), online: true, on: true, pending: false }
    }

    #[test]
    fn starter_buttons_are_valid_and_fit() {
        for (light, pc) in [(Some(lamp()), Some("desk")), (None, None)] {
            for p in starter(light.as_ref(), pc) {
                assert_eq!(p.buttons.len(), SLOTS);
                for b in p.buttons.iter().flatten() {
                    assert_eq!(b.steps().len(), b.steps.len(), "{b:?}");
                    assert!(icons::ICONS.iter().any(|i| i.0 == b.icon), "{b:?}");
                }
            }
        }
    }

    #[test]
    fn moving_swaps_two_buttons_and_dropping_in_place_keeps_it() {
        let b = |n: &str| Some(Button { name: n.into(), icon: "bolt".into(), steps: vec!["timer:5".into()] });
        let mut buttons = vec![None; SLOTS];
        (buttons[0], buttons[1]) = (b("a"), b("b"));
        let names = || model(|m| m.pages[0].buttons.iter().map(|b| b.as_ref().map(|b| b.name.clone())).collect::<Vec<_>>());
        model(|m| {
            m.pages = vec![Page { name: "p".into(), buttons }];
            m.moving = Some((0, 0));
        });
        super::drop_moving(1);
        assert_eq!(names()[..2], [Some("b".into()), Some("a".into())]);
        model(|m| m.moving = Some((0, 0)));
        super::drop_moving(0);
        assert_eq!(names()[..2], [Some("b".into()), Some("a".into())]);
    }

    #[test]
    fn tiles_show_the_live_state() {
        let w = World { lights: vec![lamp()], pc_online: true, pc: json!({ "mic": false, "cpu": 24, "mem": 61 }), timer: Some((90, 25)), ..Default::default() };
        let of = |keys: &[&str]| look(&keys.iter().map(|k| Step::parse(k).unwrap()).collect::<Vec<_>>(), &w);
        assert!(of(&["light:d1:1:toggle"]).on);
        assert_eq!(of(&["pc:mic:toggle"]).detail, "Muted");
        assert_eq!(of(&["pc:stats"]).detail, "CPU 24% · RAM 61%");
        assert_eq!(of(&["music:play", "timer:25"]).detail, "1:30");
        assert_eq!(of(&["music:play", "timer:45"]).detail, "2 steps");
        assert!(!look(&[Step::Lock], &World::default()).ready);
    }
}
