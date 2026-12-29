//! Smart Home: every device in one place.
//!
//! - Switches: Tuya / Smart Life Wi-Fi devices, controlled directly on the LAN
//!   (iot.rs + tuya.rs; keys from scripts/tuya-keys.py).
//! - Devices: every machine on the tailnet (`tailscale status --json`), with the
//!   controls that exist for it elsewhere in the app: open Spotify there
//!   (spotify-launch.json), sleep and wake (tailscale-power.json), SSH in the
//!   Terminal.
//!
//! The tailnet list is polled every 5 s while the page is open and the screen is on;
//! switches stay connected while the screen is on.
//!
//! bridge.rs offers the same controls to the web app (web/modules/smarthome).

pub mod bridge;
mod iot;
mod power;
pub mod tuya;

use crate::modules::spotify::launch;
use crate::platform::power::ScreenPower;
use crate::{AppState, AppWindow, HomeDevice, HomeSwitch, SmartHomeState};
use serde_json::Value;
use slint::{Color, ComponentHandle, ModelRc, Timer, TimerMode, VecModel};
use std::cell::RefCell;
use std::collections::HashSet;
use std::process::{Command, Stdio};
use std::rc::Rc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

const POLL: Duration = Duration::from_secs(5);
/// How long a tapped switch shows its new state without the device confirming it.
const CONFIRM: Duration = Duration::from_secs(4);

const ICON_DESKTOP: &str = "M21 2H3c-1.1 0-2 .9-2 2v12c0 1.1.9 2 2 2h7v2H8v2h8v-2h-2v-2h7c1.1 0 2-.9 2-2V4c0-1.1-.9-2-2-2zm0 14H3V4h18v12z";
const ICON_LAPTOP: &str = "M20 18c1.1 0 1.99-.9 1.99-2L22 6c0-1.1-.9-2-2-2H4c-1.1 0-2 .9-2 2v10c0 1.1.9 2 2 2H0v2h24v-2h-4zM4 6h16v10H4V6z";
const ICON_PHONE: &str = "M17 1.01L7 1c-1.1 0-2 .9-2 2v18c0 1.1.9 2 2 2h10c1.1 0 2-.9 2-2V3c0-1.1-.9-1.99-2-1.99zM17 19H7V5h10v14z";
const ICON_SERVER: &str = "M20 13H4c-.55 0-1 .45-1 1v6c0 .55.45 1 1 1h16c.55 0 1-.45 1-1v-6c0-.55-.45-1-1-1zM7 19c-1.1 0-2-.9-2-2s.9-2 2-2 2 .9 2 2-.9 2-2 2zM20 3H4c-.55 0-1 .45-1 1v6c0 .55.45 1 1 1h16c.55 0 1-.45 1-1V4c0-.55-.45-1-1-1zM7 9c-1.1 0-2-.9-2-2s.9-2 2-2 2 .9 2 2-.9 2-2 2z";

// ---------------------------------------------------------------- model

struct Switch {
    device: String,
    dp: String,
    name: String,
    /// Last state the device reported.
    confirmed: Option<bool>,
    /// State tapped but not yet confirmed.
    wanted: Option<bool>,
    online: bool,
    error: String,
}

impl Switch {
    fn on(&self) -> bool {
        self.wanted.or(self.confirmed).unwrap_or(false)
    }
}

#[derive(Clone)]
struct Peer {
    id: String,
    name: String,
    dns: String,
    os: String,
    online: bool,
    ip: String,
    last_seen: Option<i64>,
    tailscale_ssh: bool,
    /// SSH destination from tailscale-power.json (sleep/wake configured).
    power_ssh: Option<String>,
    spotify: Option<launch::Target>,
}

#[derive(Default)]
struct Model {
    switches: Vec<Switch>,
    switch_hint: String,
    iot_started: bool,
    peers: Vec<Peer>,
    peers_loaded: bool,
    peers_error: String,
    /// Devices with an action running (ids).
    busy: HashSet<String>,
    message: String,
    message_error: bool,
    /// Bumped per message, so an old auto-dismiss timer leaves a newer one alone.
    message_gen: u32,
}

thread_local! {
    static UI: RefCell<Option<slint::Weak<AppWindow>>> = const { RefCell::new(None) };
    static MODEL: RefCell<Model> = RefCell::new(Model::default());
}

static FETCHING: AtomicBool = AtomicBool::new(false);

fn with_ui(f: impl FnOnce(&AppWindow)) {
    if let Some(ui) = UI.with(|u| u.borrow().as_ref().and_then(|w| w.upgrade())) {
        f(&ui);
    }
}

/// Change the model on the UI thread and redraw the page.
fn update(f: impl FnOnce(&mut Model)) {
    MODEL.with(|m| f(&mut m.borrow_mut()));
    with_ui(show);
}

/// Same, from a worker thread.
fn post(f: impl FnOnce(&mut Model) + Send + 'static) {
    let _ = slint::invoke_from_event_loop(move || update(f));
}

/// Show a message at the bottom of the page; it goes away by itself.
fn say(m: &mut Model, text: impl Into<String>, error: bool) {
    m.message = text.into();
    m.message_error = error;
    m.message_gen = m.message_gen.wrapping_add(1);
    let generation = m.message_gen;
    let keep = Duration::from_secs(if error { 8 } else { 5 });
    Timer::single_shot(keep, move || {
        update(|m| {
            if m.message_gen == generation {
                m.message.clear();
            }
        })
    });
}

// ---------------------------------------------------------------- tailnet

/// What sort of machine a peer is.
fn kind(p: &Peer) -> &'static str {
    let name = p.name.to_lowercase();
    match p.os.as_str() {
        "iOS" | "android" => "phone",
        "macOS" => "laptop",
        _ if name.contains("vps") || name.contains("server") => "server",
        _ => "desktop",
    }
}

fn os_icon(p: &Peer) -> &'static str {
    match kind(p) {
        "phone" => ICON_PHONE,
        "laptop" => ICON_LAPTOP,
        "server" => ICON_SERVER,
        _ => ICON_DESKTOP,
    }
}

/// Avatar colour per kind of device.
fn os_tint(p: &Peer) -> Color {
    let rgb = match os_icon(p) {
        ICON_PHONE => 0xe0528f,
        ICON_LAPTOP => 0x9b5de5,
        ICON_SERVER => 0x5f7389,
        _ if p.os == "windows" => 0x1f8fd6,
        _ => 0x2f6fe0,
    };
    Color::from_argb_encoded(0xff00_0000 | rgb)
}

fn os_name(os: &str) -> &str {
    match os {
        "linux" => "Linux",
        "windows" => "Windows",
        "android" => "Android",
        other => other,
    }
}

fn now() -> i64 {
    SystemTime::now().duration_since(UNIX_EPOCH).map(|d| d.as_secs() as i64).unwrap_or(0)
}

/// Parse an RFC 3339 UTC timestamp as Unix seconds. Go's zero time returns None.
fn parse_time(t: &str) -> Option<i64> {
    if t.len() < 19 || t.starts_with("0001") {
        return None;
    }
    let n = |a: usize, b: usize| t.get(a..b)?.parse::<i64>().ok();
    let (y, mo, d) = (n(0, 4)?, n(5, 7)?, n(8, 10)?);
    let (h, mi, se) = (n(11, 13)?, n(14, 16)?, n(17, 19)?);
    // Days from civil (H. Hinnant).
    let y = if mo <= 2 { y - 1 } else { y };
    let era = y.div_euclid(400);
    let yoe = y - era * 400;
    let doy = (153 * ((mo + 9) % 12) + 2) / 5 + d - 1;
    let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
    Some((era * 146097 + doe - 719468) * 86400 + h * 3600 + mi * 60 + se)
}

fn span(secs: i64) -> String {
    let s = secs.max(0);
    match s {
        0..60 => format!("{s} s"),
        60..3600 => format!("{} min", s / 60),
        3600..86400 => format!("{} h", s / 3600),
        _ => format!("{} d", s / 86400),
    }
}

fn ago(t: Option<i64>) -> String {
    match t {
        Some(t) if now() - t < 10 => "just now".into(),
        Some(t) => format!("{} ago", span(now() - t)),
        None => "—".into(),
    }
}

fn fetch_peers() -> Result<Vec<Peer>, String> {
    let out = Command::new("tailscale")
        .args(["status", "--json"])
        .stdin(Stdio::null())
        .output()
        .map_err(|e| if e.kind() == std::io::ErrorKind::NotFound { "Tailscale isn't installed".into() } else { e.to_string() })?;
    let text = String::from_utf8_lossy(&out.stdout);
    let v: Value = text.find('{').and_then(|i| serde_json::from_str(&text[i..]).ok()).unwrap_or(Value::Null);
    if !out.status.success() || v.is_null() {
        return Err("Tailscale isn't running".into());
    }
    if v["BackendState"].as_str() != Some("Running") {
        return Err("Tailscale is disconnected".into());
    }
    let s = |p: &Value, k: &str| p[k].as_str().unwrap_or("").to_string();
    let mut peers: Vec<Peer> = v["Peer"]
        .as_object()
        .map(|m| {
            m.values()
                .map(|p| {
                    let dns = s(p, "DNSName").trim_end_matches('.').to_string();
                    let short = dns.split('.').next().unwrap_or("").to_string();
                    Peer {
                        id: s(p, "ID"),
                        name: if short.is_empty() { s(p, "HostName") } else { short },
                        dns,
                        os: s(p, "OS"),
                        online: p["Online"].as_bool().unwrap_or(false),
                        ip: p["TailscaleIPs"].as_array().and_then(|a| a.iter().filter_map(Value::as_str).find(|i| !i.contains(':'))).unwrap_or("").into(),
                        last_seen: parse_time(&s(p, "LastSeen")),
                        tailscale_ssh: p["sshHostKeys"].as_array().is_some_and(|a| !a.is_empty()),
                        power_ssh: None,
                        spotify: None,
                    }
                })
                .collect()
        })
        .unwrap_or_default();
    // Controls configured elsewhere in the app (read here, off the UI thread).
    let targets = launch::targets().unwrap_or_default();
    for p in &mut peers {
        p.power_ssh = if p.os == "linux" { power::ssh_destination(&p.name) } else { None };
        p.spotify = spotify_target(p, &targets);
    }
    peers.sort_by(|a, b| b.online.cmp(&a.online).then_with(|| a.name.to_lowercase().cmp(&b.name.to_lowercase())));
    Ok(peers)
}

fn refresh() {
    if FETCHING.swap(true, Ordering::SeqCst) {
        return;
    }
    std::thread::spawn(|| {
        let res = fetch_peers();
        FETCHING.store(false, Ordering::SeqCst);
        post(move |m| {
            m.peers_loaded = true;
            match res {
                Ok(p) => {
                    m.peers = p;
                    m.peers_error.clear();
                }
                Err(e) => m.peers_error = e,
            }
        });
    });
}

/// The Spotify launcher for a peer: one naming it in "peer", sharing its power SSH
/// destination, or with the same name.
fn spotify_target(p: &Peer, targets: &[launch::Target]) -> Option<launch::Target> {
    targets
        .iter()
        .find(|t| {
            t.peer.as_deref().is_some_and(|n| n.eq_ignore_ascii_case(&p.name))
                || p.power_ssh.as_deref().is_some_and(|s| s == t.ssh)
                || t.name.eq_ignore_ascii_case(&p.name)
        })
        .cloned()
}

fn peer(id: &str) -> Option<Peer> {
    MODEL.with(|m| m.borrow().peers.iter().find(|p| p.id == id).cloned())
}

/// Run `work` for device `id` on a thread, showing `doing` meanwhile and its result after.
fn act(id: &str, doing: String, work: impl FnOnce() -> Result<String, String> + Send + 'static) {
    let id = id.to_string();
    let started = MODEL.with(|m| m.borrow_mut().busy.insert(id.clone()));
    if !started {
        return;
    }
    update(|m| say(m, doing, false));
    std::thread::spawn(move || {
        let res = work();
        post(move |m| {
            m.busy.remove(&id);
            match res {
                Ok(s) => say(m, s, false),
                Err(e) => say(m, e, true),
            }
        });
        // Let the tailnet catch up (a sleeping PC goes offline, a woken one comes back).
        std::thread::sleep(Duration::from_secs(3));
        let _ = slint::invoke_from_event_loop(refresh);
    });
}

// ---------------------------------------------------------------- switches

/// One entry per on/off control of each configured device.
fn switches_of(devices: &[iot::DevConf]) -> Vec<Switch> {
    let mut switches = Vec::new();
    for d in devices {
        let dps = iot::switch_dps(d);
        let many = dps.len() > 1;
        // Never renamed in Smart Life: the product name is too long for a card.
        let base = if d.name == d.product_name || d.name.is_empty() { "Light".to_string() } else { d.name.clone() };
        for (i, (dp, _code)) in dps.iter().enumerate() {
            switches.push(Switch {
                device: d.id.clone(),
                dp: dp.clone(),
                name: if many { format!("{base} {}", i + 1) } else { base.clone() },
                confirmed: None,
                wanted: None,
                online: false,
                error: String::new(),
            });
        }
    }
    switches
}

fn start_iot() {
    let (devices, error) = match iot::load() {
        Ok(d) => (d, None),
        Err(e) => (Vec::new(), Some(e)),
    };
    let switches = switches_of(&devices);
    let hint = match (&error, devices.is_empty()) {
        (Some(e), _) => e.clone(),
        (None, true) => "No lights yet. Add them from the PC with scripts/tuya-keys.py, then deploy.".into(),
        _ => String::new(),
    };
    let started = !devices.is_empty();
    update(|m| {
        m.switches = switches;
        m.switch_hint = hint;
        m.iot_started = started;
    });
    iot::start(devices, screen_on(), |ev| post(move |m| apply(&mut m.switches, ev)));
}

thread_local! {
    static SCREEN: RefCell<Option<Rc<ScreenPower>>> = const { RefCell::new(None) };
}

fn screen_on() -> bool {
    SCREEN.with(|s| s.borrow().as_ref().is_none_or(|s| s.is_on()))
}

fn apply(switches: &mut [Switch], ev: iot::Event) {
    match ev {
        iot::Event::Online { id } => {
            for s in switches.iter_mut().filter(|s| s.device == id) {
                s.online = true;
                s.error.clear();
            }
        }
        iot::Event::Offline { id, error } => {
            for s in switches.iter_mut().filter(|s| s.device == id) {
                s.online = false;
                s.wanted = None;
                if let Some(e) = &error {
                    s.error = e.clone();
                }
            }
        }
        iot::Event::Dps { id, dps } => {
            for s in switches.iter_mut().filter(|s| s.device == id) {
                if let Some(v) = dps.get(&s.dp).and_then(Value::as_bool) {
                    s.confirmed = Some(v);
                    s.wanted = None;
                }
            }
        }
    }
}

fn toggle(device: String, dp: String, on: bool) {
    let name = MODEL.with(|m| {
        let mut m = m.borrow_mut();
        let s = m.switches.iter_mut().find(|s| s.device == device && s.dp == dp)?;
        if !s.online {
            return Some(Err(s.name.clone()));
        }
        s.wanted = Some(on);
        Some(Ok(s.name.clone()))
    });
    let name = match name {
        Some(Ok(n)) => n,
        Some(Err(n)) => return update(|m| say(m, format!("{n} isn't connected"), true)),
        None => return,
    };
    with_ui(show);
    {
        let (device, dp, name) = (device.clone(), dp.clone(), name.clone());
        std::thread::spawn(move || {
            if let Err(e) = iot::set(&device, &dp, Value::Bool(on)) {
                post(move |m| {
                    if let Some(s) = m.switches.iter_mut().find(|s| s.device == device && s.dp == dp) {
                        s.wanted = None;
                    }
                    say(m, format!("Couldn't switch {name}: {e}"), true);
                });
            }
        });
    }
    // A switch doesn't report anything when told to keep its state, so an unconfirmed
    // tap isn't necessarily an error: ask for the real state and show that.
    Timer::single_shot(CONFIRM, move || {
        let unconfirmed = MODEL.with(|m| {
            let mut m = m.borrow_mut();
            let s = m.switches.iter_mut().find(|s| s.device == device && s.dp == dp && s.wanted == Some(on))?;
            s.wanted = None;
            Some(())
        });
        if unconfirmed.is_some() {
            with_ui(show);
            std::thread::spawn(move || {
                if iot::query(&device).is_err() {
                    post(move |m| say(m, format!("No answer from {name}"), true));
                }
            });
        }
    });
}

// ---------------------------------------------------------------- for Sloppy Deck

/// A light as other modules see it.
#[derive(Clone, PartialEq)]
pub(crate) struct Light {
    pub device: String,
    pub dp: String,
    pub name: String,
    pub online: bool,
    pub on: bool,
    /// Told to change, not confirmed by the switch yet.
    pub pending: bool,
}

/// A tailnet device and the actions that exist for it right now.
#[derive(Clone, PartialEq)]
pub(crate) struct Device {
    pub name: String,
    pub online: bool,
    /// Sleep and wake are set up for it.
    pub power: bool,
    pub spotify: bool,
}

pub(crate) fn lights() -> Vec<Light> {
    MODEL.with(|m| {
        m.borrow()
            .switches
            .iter()
            .map(|s| Light { device: s.device.clone(), dp: s.dp.clone(), name: s.name.clone(), online: s.online, on: s.on(), pending: s.wanted.is_some() })
            .collect()
    })
}

pub(crate) fn devices() -> Vec<Device> {
    MODEL.with(|m| {
        m.borrow().peers.iter().map(|p| Device { name: p.name.clone(), online: p.online, power: p.power_ssh.is_some(), spotify: p.spotify.is_some() }).collect()
    })
}

/// Switch a light (UI thread). `lights()` tells when the switch has confirmed it.
pub(crate) fn set_light(device: &str, dp: &str, on: bool) {
    toggle(device.into(), dp.into(), on);
}

/// Read the tailnet again; the page itself only does so while it is open.
pub(crate) fn refresh_devices() {
    refresh();
}

pub(crate) enum DeviceAction {
    Sleep,
    Wake,
    Spotify,
}

/// The work for one device action, to run off the UI thread.
pub(crate) fn device_job(name: &str, action: DeviceAction) -> Result<impl FnOnce() -> Result<(), String> + Send + use<>, String> {
    let p = MODEL.with(|m| m.borrow().peers.iter().find(|p| p.name == name).cloned()).ok_or(format!("{name} isn't on your tailnet"))?;
    Ok(move || match action {
        DeviceAction::Sleep => power::sleep_peer(&p.name).map(drop),
        DeviceAction::Wake => power::wake_peer(&p.name).map(drop),
        DeviceAction::Spotify => launch::open(&p.spotify.ok_or(format!("Spotify isn't set up for {}", p.name))?),
    })
}

// ---------------------------------------------------------------- view

fn show(ui: &AppWindow) {
    let st = ui.global::<SmartHomeState>();
    MODEL.with(|m| {
        let m = m.borrow();
        let switches: Vec<HomeSwitch> = m
            .switches
            .iter()
            .map(|s| HomeSwitch {
                device: s.device.as_str().into(),
                dp: s.dp.as_str().into(),
                name: s.name.as_str().into(),
                on: s.on(),
                online: s.online,
                pending: s.wanted.is_some(),
                detail: if s.online {
                    match (s.wanted, s.confirmed) {
                        (Some(_), _) => "Switching…".into(),
                        (None, Some(true)) => "On".into(),
                        (None, Some(false)) => "Off".into(),
                        (None, None) => "Connected".into(),
                    }
                } else if !s.error.is_empty() {
                    s.error.as_str().into()
                } else {
                    "Connecting…".into()
                },
            })
            .collect();
        st.set_switches(ModelRc::new(VecModel::from(switches)));
        st.set_switch_hint(m.switch_hint.as_str().into());

        let devices: Vec<HomeDevice> = m
            .peers
            .iter()
            .map(|p| {
                let power_ok = p.power_ssh.is_some();
                let spotify = p.online && p.spotify.is_some();
                let detail = if p.online {
                    os_name(&p.os).to_string()
                } else if p.last_seen.is_some() {
                    format!("Seen {}", ago(p.last_seen))
                } else {
                    "Offline".into()
                };
                HomeDevice {
                    id: p.id.as_str().into(),
                    name: p.name.as_str().into(),
                    icon: os_icon(p).into(),
                    tint: os_tint(p),
                    online: p.online,
                    detail: detail.into(),
                    spotify,
                    sleep: power_ok && p.online,
                    wake: power_ok && !p.online,
                    ssh: p.online && (power_ok || p.tailscale_ssh),
                    busy: m.busy.contains(&p.id),
                }
            })
            .collect();
        st.set_devices(ModelRc::new(VecModel::from(devices)));
        st.set_device_hint(
            if !m.peers_error.is_empty() {
                m.peers_error.as_str()
            } else if !m.peers_loaded {
                "Loading…"
            } else if m.peers.is_empty() {
                "No other devices on your tailnet"
            } else {
                ""
            }
            .into(),
        );
        st.set_summary(summary(&m).into());
        st.set_message(m.message.as_str().into());
        st.set_message_error(m.message_error);
    });
}

fn summary(m: &Model) -> String {
    let mut parts = Vec::new();
    if m.peers_loaded && m.peers_error.is_empty() {
        let online = m.peers.iter().filter(|p| p.online).count();
        parts.push(format!("{online} of {} devices online", m.peers.len()));
    }
    if !m.switches.is_empty() {
        let lit = m.switches.iter().filter(|s| s.online && s.on()).count();
        parts.push(match lit {
            0 => "all lights off".to_string(),
            1 => "1 light on".to_string(),
            n => format!("{n} lights on"),
        });
    }
    let text = parts.join(" · ");
    let mut c = text.chars();
    c.next().map(|f| f.to_uppercase().chain(c).collect()).unwrap_or_default()
}

// ---------------------------------------------------------------- CLI

/// `assistant tuya <ip> <device-id> <local-key> [dp=true|false ...]`: connect, set the
/// given data points, and print every frame for a few seconds (for testing on a PC).
pub fn cli(args: &[String]) {
    let [ip, id, key, sets @ ..] = args else {
        eprintln!("usage: assistant tuya <ip> <device-id> <local-key> [dp=true|false ...]");
        std::process::exit(2);
    };
    let (Ok(ip), Some(key)) = (ip.parse(), tuya::key_from_str(key)) else {
        eprintln!("bad IP or key (the key is 16 characters)");
        std::process::exit(2);
    };
    let (tx, mut rx) = match tuya::connect(ip, id, &key) {
        Ok(c) => c,
        Err(e) => {
            eprintln!("connect: {e}");
            std::process::exit(1);
        }
    };
    println!("session key agreed");
    tx.query().expect("query");
    for s in sets {
        let Some((dp, v)) = s.split_once('=') else { continue };
        let v: Value = serde_json::from_str(v).unwrap_or(Value::String(v.into()));
        tx.set(serde_json::json!({ dp: v })).expect("set");
        println!("sent {dp} = {v}");
    }
    let _ = rx.set_timeout(Some(Duration::from_secs(4)));
    while let Ok(f) = rx.recv() {
        println!("cmd {:#04x}: {}", f.cmd, String::from_utf8_lossy(&f.payload));
    }
}

// ---------------------------------------------------------------- wiring

pub struct Handle {
    _poll: Rc<Timer>,
}

impl Handle {
    pub fn opened(&self) {
        update(|m| m.message.clear());
        refresh();
        // Pick up a smarthome.json that appeared since start.
        if !MODEL.with(|m| m.borrow().iot_started) {
            start_iot();
        }
    }
}

fn visible() -> bool {
    let mut v = false;
    with_ui(|ui| v = ui.global::<AppState>().get_current() == "smarthome");
    v
}

pub fn init(ui: &AppWindow, screen: &Rc<ScreenPower>) -> Handle {
    UI.with(|u| *u.borrow_mut() = Some(ui.as_weak()));
    SCREEN.with(|s| *s.borrow_mut() = Some(screen.clone()));
    let st = ui.global::<SmartHomeState>();

    let poll = Rc::new(Timer::default());
    {
        let screen = screen.clone();
        poll.start(TimerMode::Repeated, POLL, move || {
            if screen.is_on() && visible() {
                refresh();
            }
        });
    }
    screen.on_change(|on| {
        iot::set_active(on);
        if on && visible() {
            refresh();
        }
    });

    st.on_toggle(|device, dp, on| toggle(device.into(), dp.into(), on));
    st.on_spotify(|id| {
        let Some(p) = peer(&id) else { return };
        let Some(t) = p.spotify.clone() else { return };
        act(&id, format!("Opening Spotify on {}…", p.name), move || {
            launch::open(&t).map(|()| format!("Spotify is opening on {}", p.name)).map_err(|e| format!("Couldn't open Spotify on {}: {e}", p.name))
        });
    });
    st.on_sleep(|id| {
        let Some(p) = peer(&id) else { return };
        act(&id, format!("Putting {} to sleep…", p.name), move || power::sleep_peer(&p.name).map(String::from));
    });
    st.on_wake(|id| {
        let Some(p) = peer(&id) else { return };
        act(&id, format!("Waking {}…", p.name), move || power::wake_peer(&p.name).map(String::from));
    });
    st.on_ssh(|id| {
        let Some(p) = peer(&id) else { return };
        let host = p.power_ssh.clone().unwrap_or_else(|| if p.dns.is_empty() { p.ip.clone() } else { p.dns.clone() });
        crate::modules::terminal::run_command(&format!("ssh {host}"));
        with_ui(|ui| ui.global::<AppState>().invoke_open("terminal".into()));
    });
    st.on_dismiss(|| update(|m| m.message.clear()));

    start_iot();
    show(ui);
    Handle { _poll: poll }
}
