//! Lights and computers: what Sloppy Deck and Ask Sloppy switch and control. No page of its own.
//!
//! - Switches: Tuya / Smart Life Wi-Fi devices, controlled directly on the LAN
//!   (iot.rs + tuya.rs; keys from scripts/tuya-keys.py). They stay connected while the
//!   screen is on.
//! - Devices: every machine on the tailnet (`tailscale status --json`), with the
//!   controls set up for it: open Spotify there (spotify-launch.json), sleep and wake
//!   (tailscale-power.json), SSH in the Terminal.
//!
//! bridge.rs offers the same controls to the web app (web/modules/smarthome).

pub mod bridge;
mod iot;
mod power;
pub mod tuya;

use crate::modules::spotify::launch;
use crate::platform::power::ScreenPower;
use serde_json::Value;
use slint::Timer;
use std::cell::RefCell;
use std::process::{Command, Stdio};
use std::rc::Rc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

/// How long a tapped switch shows its new state without the device confirming it.
const CONFIRM: Duration = Duration::from_secs(4);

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

impl Peer {
    fn ssh_host(&self) -> Option<String> {
        let address = || if self.dns.is_empty() { self.ip.clone() } else { self.dns.clone() };
        self.power_ssh.clone().or_else(|| self.tailscale_ssh.then(address))
    }
}

#[derive(Default)]
struct Model {
    switches: Vec<Switch>,
    peers: Vec<Peer>,
}

thread_local! {
    static MODEL: RefCell<Model> = RefCell::new(Model::default());
}

static FETCHING: AtomicBool = AtomicBool::new(false);

/// Change the model from a worker thread.
fn post(f: impl FnOnce(&mut Model) + Send + 'static) {
    let _ = slint::invoke_from_event_loop(move || MODEL.with(|m| f(&mut m.borrow_mut())));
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

fn os_name(os: &str) -> &str {
    match os {
        "linux" => "Linux",
        "windows" => "Windows",
        "android" => "Android",
        other => other,
    }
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
    let devices = iot::load().unwrap_or_else(|e| {
        eprintln!("smarthome: {e}");
        Vec::new()
    });
    MODEL.with(|m| m.borrow_mut().switches = switches_of(&devices));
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
    /// Takes SSH logins.
    pub ssh: bool,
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
        m.borrow().peers.iter().map(|p| Device { name: p.name.clone(), online: p.online, power: p.power_ssh.is_some(), spotify: p.spotify.is_some(), ssh: p.ssh_host().is_some() }).collect()
    })
}

/// Switch a light (UI thread). `lights()` tells when the switch has confirmed it.
pub(crate) fn set_light(device: &str, dp: &str, on: bool) {
    fn find<'a>(m: &'a mut Model, device: &str, dp: &str) -> Option<&'a mut Switch> {
        m.switches.iter_mut().find(|s| s.device == device && s.dp == dp)
    }
    let told = MODEL.with(|m| find(&mut m.borrow_mut(), device, dp).filter(|s| s.online).map(|s| s.wanted = Some(on)).is_some());
    if !told {
        return;
    }
    let (device, dp) = (device.to_string(), dp.to_string());
    {
        let (device, dp) = (device.clone(), dp.clone());
        std::thread::spawn(move || {
            if let Err(e) = iot::set(&device, &dp, Value::Bool(on)) {
                eprintln!("smarthome: couldn't switch: {e}");
                post(move |m| {
                    if let Some(s) = find(m, &device, &dp) {
                        s.wanted = None;
                    }
                });
            }
        });
    }
    // A switch doesn't report anything when told to keep its state, so an unconfirmed
    // tap isn't necessarily an error: ask for the real state and show that.
    Timer::single_shot(CONFIRM, move || {
        let unconfirmed = MODEL.with(|m| find(&mut m.borrow_mut(), &device, &dp).filter(|s| s.wanted == Some(on)).map(|s| s.wanted = None).is_some());
        if unconfirmed {
            std::thread::spawn(move || iot::query(&device));
        }
    });
}

/// Read the tailnet again. Nothing else does: the Deck asks while it is on screen.
pub(crate) fn refresh_devices() {
    if FETCHING.swap(true, Ordering::SeqCst) {
        return;
    }
    std::thread::spawn(|| {
        let res = fetch_peers();
        FETCHING.store(false, Ordering::SeqCst);
        match res {
            Ok(p) => post(move |m| m.peers = p),
            Err(e) => eprintln!("smarthome: {e}"),
        }
    });
}

/// Where `ssh` in the Terminal reaches a device.
pub(crate) fn ssh_host(name: &str) -> Result<String, String> {
    let p = MODEL.with(|m| m.borrow().peers.iter().find(|p| p.name == name).cloned()).ok_or(format!("{name} isn't on your tailnet"))?;
    let host = p.ssh_host().ok_or(format!("SSH isn't set up for {name}"))?;
    if p.online { Ok(host) } else { Err(format!("{name} is offline")) }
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

pub fn init(screen: &Rc<ScreenPower>) {
    SCREEN.with(|s| *s.borrow_mut() = Some(screen.clone()));
    screen.on_change(iot::set_active);
    start_iot();
}
