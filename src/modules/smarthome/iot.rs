//! Tuya Wi-Fi devices on the LAN: config, discovery and one connection per device.
//!
//! Keys come from ~/.config/assistant/smarthome.json (written on the PC by
//! scripts/tuya-keys.py). Device IPs come from their UDP broadcasts. While the screen
//! is on, every device keeps one TCP connection open, so taps act at once and the
//! wall switch's own button shows up live (the device pushes STATUS frames). With the
//! screen off all connections close and the threads sleep.

use super::tuya::{self, Sender};
use serde::Deserialize;
use serde_json::{Map, Value};
use std::collections::HashMap;
use std::net::{IpAddr, UdpSocket};
use std::os::fd::FromRawFd;
use std::sync::{Arc, Condvar, Mutex, OnceLock};
use std::time::{Duration, Instant};

const HEARTBEAT: Duration = Duration::from_secs(10);
/// No frame for this long (heartbeats are answered) means the device is gone.
const SILENCE: Duration = Duration::from_secs(25);

#[derive(Clone, Deserialize)]
pub struct DevConf {
    pub id: String,
    pub name: String,
    pub local_key: String,
    #[serde(default)]
    pub product_name: String,
    /// DP number -> code, e.g. "1" -> "switch_1".
    #[serde(default)]
    pub dps: HashMap<String, String>,
    /// Fixed LAN address, if broadcasts don't reach the tablet.
    #[serde(default)]
    pub lan_ip: Option<String>,
}

#[derive(Deserialize)]
struct Config {
    devices: Vec<DevConf>,
}

pub fn config_path() -> std::path::PathBuf {
    crate::settings::config_dir().join("smarthome.json")
}

/// Ok(empty) when there is no config yet.
pub fn load() -> Result<Vec<DevConf>, String> {
    let text = match std::fs::read_to_string(config_path()) {
        Ok(t) => t,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(Vec::new()),
        Err(e) => return Err(e.to_string()),
    };
    let c: Config = serde_json::from_str(&text).map_err(|e| format!("smarthome.json: {e}"))?;
    Ok(c.devices.into_iter().filter(|d| tuya::key_from_str(&d.local_key).is_some()).collect())
}

/// The on/off data points of a device, sorted, with their codes.
pub fn switch_dps(d: &DevConf) -> Vec<(String, String)> {
    let is_switch = |code: &str| {
        code == "switch" || code == "switch_led" || code.strip_prefix("switch_").is_some_and(|n| n.parse::<u32>().is_ok())
    };
    let mut v: Vec<(String, String)> =
        d.dps.iter().filter(|(_, code)| is_switch(code)).map(|(dp, code)| (dp.clone(), code.clone())).collect();
    if v.is_empty() {
        v.push(("1".into(), "switch_1".into()));
    }
    v.sort_by_key(|(dp, _)| dp.parse::<u32>().unwrap_or(u32::MAX));
    v
}

pub enum Event {
    Online { id: String },
    Offline { id: String, error: Option<String> },
    Dps { id: String, dps: Map<String, Value> },
}

struct Hub {
    active: Mutex<bool>,
    wake: Condvar,
    ips: Mutex<HashMap<String, IpAddr>>,
    senders: Mutex<HashMap<String, Arc<Sender>>>,
    notify: Box<dyn Fn(Event) + Send + Sync>,
}

static HUB: OnceLock<Hub> = OnceLock::new();

impl Hub {
    /// Block until the screen is on.
    fn wait_active(&self) {
        let mut a = self.active.lock().unwrap();
        while !*a {
            a = self.wake.wait(a).unwrap();
        }
    }

    fn is_active(&self) -> bool {
        *self.active.lock().unwrap()
    }

    /// Sleep up to `d`, waking early when the screen turns off or an IP is found.
    fn nap(&self, d: Duration) {
        let a = self.active.lock().unwrap();
        let _ = self.wake.wait_timeout(a, d).unwrap();
    }
}

/// Start discovery and one worker per device (once).
pub fn start(devices: Vec<DevConf>, active: bool, notify: impl Fn(Event) + Send + Sync + 'static) {
    if devices.is_empty() || HUB.get().is_some() {
        return;
    }
    let mut ips = HashMap::new();
    for d in &devices {
        if let Some(ip) = d.lan_ip.as_deref().and_then(|s| s.parse().ok()) {
            ips.insert(d.id.clone(), ip);
        }
    }
    let _ = HUB.set(Hub {
        active: Mutex::new(active),
        wake: Condvar::new(),
        ips: Mutex::new(ips),
        senders: Mutex::new(HashMap::new()),
        notify: Box::new(notify),
    });
    std::thread::Builder::new().name("tuya-discovery".into()).spawn(discovery).ok();
    for d in devices {
        std::thread::Builder::new().name(format!("tuya-{}", &d.id[..d.id.len().min(6)])).spawn(move || worker(d)).ok();
    }
}

/// Screen on: connect; screen off: drop every connection.
pub fn set_active(on: bool) {
    let Some(hub) = HUB.get() else { return };
    let was = std::mem::replace(&mut *hub.active.lock().unwrap(), on);
    if on && was {
        return; // waking the workers would cut their retry delays short
    }
    hub.wake.notify_all();
    if !on {
        for s in hub.senders.lock().unwrap().values() {
            s.close();
        }
    }
}

/// Set one data point (blocking: call from a worker thread).
pub fn set(id: &str, dp: &str, value: Value) -> Result<(), String> {
    let sender = HUB.get().and_then(|h| h.senders.lock().unwrap().get(id).cloned()).ok_or("not connected")?;
    let mut dps = Map::new();
    dps.insert(dp.to_string(), value);
    sender.set(Value::Object(dps)).map_err(|e| e.to_string())
}

/// Ask a device for all its data points again; the answer arrives as an Event::Dps.
pub fn query(id: &str) -> Result<(), String> {
    let sender = HUB.get().and_then(|h| h.senders.lock().unwrap().get(id).cloned()).ok_or("not connected")?;
    sender.query().map_err(|e| e.to_string())
}

/// UDP port 6667 with SO_REUSEADDR, so a second listener (tinytuya on the tablet,
/// a test script) doesn't take the port away from the app.
fn discovery_socket() -> std::io::Result<UdpSocket> {
    unsafe {
        let fd = libc::socket(libc::AF_INET, libc::SOCK_DGRAM | libc::SOCK_CLOEXEC, 0);
        if fd < 0 {
            return Err(std::io::Error::last_os_error());
        }
        let sock = UdpSocket::from_raw_fd(fd);
        let one: libc::c_int = 1;
        let len = std::mem::size_of::<libc::c_int>() as libc::socklen_t;
        libc::setsockopt(fd, libc::SOL_SOCKET, libc::SO_REUSEADDR, &one as *const _ as *const libc::c_void, len);
        libc::setsockopt(fd, libc::SOL_SOCKET, libc::SO_REUSEPORT, &one as *const _ as *const libc::c_void, len);
        let addr = libc::sockaddr_in {
            sin_family: libc::AF_INET as libc::sa_family_t,
            sin_port: tuya::DISCOVERY_PORT.to_be(),
            sin_addr: libc::in_addr { s_addr: 0 },
            sin_zero: [0; 8],
        };
        if libc::bind(fd, &addr as *const _ as *const libc::sockaddr, std::mem::size_of::<libc::sockaddr_in>() as libc::socklen_t) != 0 {
            return Err(std::io::Error::last_os_error());
        }
        Ok(sock)
    }
}

fn discovery() {
    let hub = HUB.get().unwrap();
    let sock = loop {
        match discovery_socket() {
            Ok(s) => break s,
            Err(e) => {
                eprintln!("smarthome: discovery port {}: {e}", tuya::DISCOVERY_PORT);
                std::thread::sleep(Duration::from_secs(30));
            }
        }
    };
    let _ = sock.set_read_timeout(Some(Duration::from_secs(5)));
    let mut buf = [0u8; 2048];
    loop {
        hub.wait_active();
        let Ok((n, _)) = sock.recv_from(&mut buf) else { continue };
        let Some((id, ip, _version)) = tuya::parse_discovery(&buf[..n]) else { continue };
        let Ok(ip) = ip.parse::<IpAddr>() else { continue };
        let changed = hub.ips.lock().unwrap().insert(id, ip) != Some(ip);
        if changed {
            hub.wake.notify_all();
        }
    }
}

fn worker(d: DevConf) {
    let hub = HUB.get().unwrap();
    let key = tuya::key_from_str(&d.local_key).unwrap();
    let mut backoff = Duration::from_secs(2);
    let mut last_error = String::new();
    loop {
        hub.wait_active();
        let Some(ip) = hub.ips.lock().unwrap().get(&d.id).copied() else {
            hub.nap(Duration::from_secs(10));
            continue;
        };
        let started = Instant::now();
        match tuya::connect(ip, &d.id, &key) {
            Err(e) => {
                let msg = match e.kind() {
                    std::io::ErrorKind::InvalidData => "Key rejected: run scripts/tuya-keys.py again".to_string(),
                    // The switch hangs up on a wrong key, and when another app holds
                    // its single local connection.
                    std::io::ErrorKind::UnexpectedEof | std::io::ErrorKind::ConnectionReset => {
                        "The switch hung up (wrong key, or another app is connected)".to_string()
                    }
                    _ => format!("Can't reach it at {ip}"),
                };
                if msg != last_error {
                    eprintln!("smarthome: {} ({ip}): {e}", d.name);
                }
                (hub.notify)(Event::Offline { id: d.id.clone(), error: Some(msg.clone()) });
                last_error = msg;
                hub.nap(backoff);
                backoff = (backoff * 2).min(Duration::from_secs(60));
                // The IP may have changed: forget it unless it is fixed in the config.
                if d.lan_ip.is_none() {
                    hub.ips.lock().unwrap().remove(&d.id);
                }
            }
            Ok((tx, mut rx)) => {
                last_error.clear();
                let tx = Arc::new(tx);
                hub.senders.lock().unwrap().insert(d.id.clone(), tx.clone());
                (hub.notify)(Event::Online { id: d.id.clone() });
                let _ = tx.query();
                let _ = rx.set_timeout(Some(SILENCE));

                // Heartbeats from a second thread; it ends at its first failed write
                // after the connection closes (not joined, so reconnecting isn't delayed).
                {
                    let tx = tx.clone();
                    std::thread::spawn(move || {
                        loop {
                            std::thread::sleep(HEARTBEAT);
                            if tx.heartbeat().is_err() {
                                break;
                            }
                        }
                    });
                }
                let error = loop {
                    match rx.recv() {
                        Ok(frame) => {
                            if let Some(dps) = frame.dps() {
                                (hub.notify)(Event::Dps { id: d.id.clone(), dps });
                            }
                        }
                        Err(e) => break e,
                    }
                };
                hub.senders.lock().unwrap().remove(&d.id);
                tx.close();
                let screen_off = !hub.is_active();
                if !screen_off {
                    eprintln!("smarthome: {} disconnected: {error}", d.name);
                }
                (hub.notify)(Event::Offline { id: d.id.clone(), error: None });
                // A connection that lasted a while: retry soon. Flapping: back off.
                backoff = if started.elapsed() > Duration::from_secs(60) { Duration::from_secs(2) } else { (backoff * 2).min(Duration::from_secs(60)) };
                if !screen_off {
                    hub.nap(backoff);
                }
            }
        }
    }
}
