//! Raw readings from /proc and /sys. Everything here is a cheap file read except
//! `wifi()` (runs nmcli/ip; call it off the UI thread) and `power()`/`temps()`,
//! which go through kernel drivers that can block: read those via `DriverReader`.

use std::collections::HashMap;
use std::fs;
use std::path::{Path, PathBuf};
use std::str::FromStr;
use std::sync::mpsc::{Receiver, SyncSender, channel, sync_channel};
use std::time::Instant;

pub fn read(p: impl AsRef<Path>) -> Option<String> {
    fs::read_to_string(p).ok().map(|s| s.trim().to_string())
}

pub fn num<T: FromStr>(p: impl AsRef<Path>) -> Option<T> {
    read(p)?.parse().ok()
}

// ---------------------------------------------------------------- sources

#[derive(Clone)]
pub struct Zone {
    pub name: String,
    pub path: PathBuf,
    /// Highest trip point (°C): where the kernel starts throttling / shuts down.
    pub trip: Option<f32>,
}

/// Where each reading comes from on this device, found once at start.
#[derive(Clone)]
pub struct Sources {
    pub ncpu: usize,
    pub net_if: Option<String>,
    pub disk: Option<String>,
    pub battery: Option<PathBuf>,
    pub charger: Option<PathBuf>,
    pub backlight: Option<PathBuf>,
    pub zones: Vec<Zone>,
    /// cpuidle state names (same on every core).
    pub idle_names: Vec<String>,
}

impl Sources {
    pub fn find() -> Self {
        let ncpu = (0..)
            .take_while(|i| Path::new(&format!("/sys/devices/system/cpu/cpu{i}")).exists())
            .count()
            .max(1);

        let net_if = list("/sys/class/net")
            .into_iter()
            .filter(|n| n != "lo")
            .min_by_key(|n| (!n.starts_with("wl"), n.clone()));

        let disk = list("/sys/block").into_iter().find(|n| {
            !["loop", "ram", "zram", "dm-"].iter().any(|p| n.starts_with(p))
                && !n.contains("boot")
                && !n.contains("rpmb")
        });

        let supplies: Vec<PathBuf> = list("/sys/class/power_supply")
            .into_iter()
            .map(|n| Path::new("/sys/class/power_supply").join(n))
            .collect();
        let battery = supplies.iter().find(|p| read(p.join("type")).as_deref() == Some("Battery")).cloned();
        let charger = supplies.iter().find(|p| read(p.join("type")).as_deref() != Some("Battery")).cloned();

        let backlight = list("/sys/class/backlight").into_iter().next().map(|n| Path::new("/sys/class/backlight").join(n));

        let mut zone_dirs = list("/sys/class/thermal");
        zone_dirs.retain(|n| n.starts_with("thermal_zone"));
        zone_dirs.sort_by_key(|n| n.trim_start_matches("thermal_zone").parse::<u32>().unwrap_or(0));
        let zones = zone_dirs
            .into_iter()
            .map(|n| {
                let path = Path::new("/sys/class/thermal").join(&n);
                let name = read(path.join("type")).unwrap_or(n);
                let trip = (0..8)
                    .filter_map(|i| num::<f32>(path.join(format!("trip_point_{i}_temp"))))
                    .filter(|t| *t > 0.0)
                    .map(|t| t / 1000.0)
                    .reduce(f32::max);
                Zone { name: pretty_zone(&name), path, trip }
            })
            .collect();

        let mut idle_names = Vec::new();
        for s in 0.. {
            match read(format!("/sys/devices/system/cpu/cpu0/cpuidle/state{s}/name")) {
                Some(n) => idle_names.push(n),
                None => break,
            }
        }

        Sources { ncpu, net_if, disk, battery, charger, backlight, zones, idle_names }
    }
}

fn list(dir: &str) -> Vec<String> {
    let mut v: Vec<String> = fs::read_dir(dir)
        .map(|d| d.flatten().map(|e| e.file_name().to_string_lossy().into_owned()).collect())
        .unwrap_or_default();
    v.sort();
    v
}

fn pretty_zone(t: &str) -> String {
    match t {
        "tablet-soc" => "SoC".into(),
        "tablet-ap" => "AP (board)".into(),
        "tablet-battery" => "Battery (NTC)".into(),
        "sm5703-battery" => "Battery (fuel gauge)".into(),
        _ => t.into(),
    }
}

// ---------------------------------------------------------------- counters

#[derive(Clone, Copy, Default)]
pub struct CpuTimes {
    pub user: u64,
    pub nice: u64,
    pub system: u64,
    pub idle: u64,
    pub iowait: u64,
    pub irq: u64,
    pub softirq: u64,
    pub steal: u64,
}

impl CpuTimes {
    fn parse<'a>(mut it: impl Iterator<Item = &'a str>) -> Self {
        let mut n = || it.next().and_then(|v| v.parse().ok()).unwrap_or(0);
        CpuTimes {
            user: n(),
            nice: n(),
            system: n(),
            idle: n(),
            iowait: n(),
            irq: n(),
            softirq: n(),
            steal: n(),
        }
    }
    pub fn total(&self) -> u64 {
        self.user + self.nice + self.system + self.idle + self.iowait + self.irq + self.softirq + self.steal
    }
}

/// Share of time (0..1) spent in each state between two readings.
#[derive(Clone, Copy, Default)]
pub struct CpuUse {
    pub busy: f32,
    pub user: f32,
    pub system: f32,
    pub iowait: f32,
    pub irq: f32,
}

pub fn cpu_use(a: &CpuTimes, b: &CpuTimes) -> CpuUse {
    let total = b.total().saturating_sub(a.total()) as f32;
    if total <= 0.0 {
        return CpuUse::default();
    }
    let d = |x: u64, y: u64| y.saturating_sub(x) as f32 / total;
    let idle = d(a.idle, b.idle);
    let iowait = d(a.iowait, b.iowait);
    CpuUse {
        busy: (1.0 - idle - iowait).clamp(0.0, 1.0),
        user: d(a.user + a.nice, b.user + b.nice),
        system: d(a.system, b.system),
        iowait,
        irq: d(a.irq + a.softirq, b.irq + b.softirq),
    }
}

#[derive(Clone, Default)]
pub struct Net {
    pub rx_bytes: u64,
    pub tx_bytes: u64,
    pub rx_packets: u64,
    pub tx_packets: u64,
    pub rx_dropped: u64,
    pub tx_dropped: u64,
    pub rx_errors: u64,
    pub tx_errors: u64,
}

#[derive(Clone, Default)]
pub struct Disk {
    pub reads: u64,
    pub read_sectors: u64,
    pub writes: u64,
    pub write_sectors: u64,
    /// Time the device had I/O in flight (ms).
    pub busy_ms: u64,
}

/// Cumulative counters; rates come from the difference of two of these.
#[derive(Clone, Default)]
pub struct Counters {
    pub cpu: CpuTimes,
    pub cores: Vec<CpuTimes>,
    pub ctxt: u64,
    pub intr: u64,
    pub forks: u64,
    /// Per core, per cpuidle state: total residency (µs). Empty when not read.
    pub idle: Vec<Vec<u64>>,
    pub net: Net,
    pub disk: Disk,
}

pub fn counters(src: &Sources, with_idle: bool) -> Counters {
    let mut c = Counters::default();
    if let Some(stat) = read("/proc/stat") {
        for line in stat.lines() {
            let mut it = line.split_whitespace();
            match it.next() {
                Some("cpu") => c.cpu = CpuTimes::parse(it),
                Some(k) if k.starts_with("cpu") => c.cores.push(CpuTimes::parse(it)),
                Some("ctxt") => c.ctxt = it.next().and_then(|v| v.parse().ok()).unwrap_or(0),
                Some("intr") => c.intr = it.next().and_then(|v| v.parse().ok()).unwrap_or(0),
                Some("processes") => c.forks = it.next().and_then(|v| v.parse().ok()).unwrap_or(0),
                _ => {}
            }
        }
    }
    if with_idle {
        c.idle = (0..src.ncpu)
            .map(|cpu| {
                (0..src.idle_names.len())
                    .map(|s| num(format!("/sys/devices/system/cpu/cpu{cpu}/cpuidle/state{s}/time")).unwrap_or(0))
                    .collect()
            })
            .collect();
    }
    if let Some(i) = &src.net_if {
        let s = Path::new("/sys/class/net").join(i).join("statistics");
        let g = |f: &str| num(s.join(f)).unwrap_or(0);
        c.net = Net {
            rx_bytes: g("rx_bytes"),
            tx_bytes: g("tx_bytes"),
            rx_packets: g("rx_packets"),
            tx_packets: g("tx_packets"),
            rx_dropped: g("rx_dropped"),
            tx_dropped: g("tx_dropped"),
            rx_errors: g("rx_errors"),
            tx_errors: g("tx_errors"),
        };
    }
    if let Some(d) = &src.disk {
        if let Some(s) = read(format!("/sys/block/{d}/stat")) {
            let f: Vec<u64> = s.split_whitespace().map(|v| v.parse().unwrap_or(0)).collect();
            if f.len() >= 10 {
                c.disk = Disk { reads: f[0], read_sectors: f[2], writes: f[4], write_sectors: f[6], busy_ms: f[9] };
            }
        }
    }
    c
}

// ---------------------------------------------------------------- instant values

#[derive(Clone, Default)]
pub struct Mem {
    pub total: u64,
    pub free: u64,
    pub available: u64,
    pub buffers: u64,
    pub cached: u64,
    pub shmem: u64,
    pub slab: u64,
    pub swap_total: u64,
    pub swap_free: u64,
}

impl Mem {
    /// Memory programs hold (not reclaimable cache), in kB.
    pub fn used(&self) -> u64 {
        self.total.saturating_sub(self.available)
    }
}

pub fn mem() -> Mem {
    let mut m: HashMap<&str, u64> = HashMap::new();
    let text = read("/proc/meminfo").unwrap_or_default();
    for line in text.lines() {
        let mut it = line.split_whitespace();
        if let (Some(k), Some(v)) = (it.next(), it.next()) {
            m.insert(k.trim_end_matches(':'), v.parse().unwrap_or(0));
        }
    }
    let g = |k: &str| m.get(k).copied().unwrap_or(0);
    Mem {
        total: g("MemTotal"),
        free: g("MemFree"),
        available: g("MemAvailable"),
        buffers: g("Buffers"),
        cached: g("Cached") + g("SReclaimable"),
        shmem: g("Shmem"),
        slab: g("Slab"),
        swap_total: g("SwapTotal"),
        swap_free: g("SwapFree"),
    }
}

#[derive(Clone, Default)]
pub struct Load {
    pub avg: [f32; 3],
    pub running: u32,
    pub tasks: u32,
    pub uptime: f64,
}

pub fn load() -> Load {
    let mut l = Load::default();
    if let Some(s) = read("/proc/loadavg") {
        let f: Vec<&str> = s.split_whitespace().collect();
        for i in 0..3 {
            l.avg[i] = f.get(i).and_then(|v| v.parse().ok()).unwrap_or(0.0);
        }
        if let Some((r, t)) = f.get(3).and_then(|v| v.split_once('/')) {
            l.running = r.parse().unwrap_or(0);
            l.tasks = t.parse().unwrap_or(0);
        }
    }
    l.uptime = read("/proc/uptime")
        .and_then(|s| s.split_whitespace().next().and_then(|v| v.parse().ok()))
        .unwrap_or(0.0);
    l
}

#[derive(Clone, Default)]
pub struct Power {
    pub percent: Option<f32>,
    pub status: String,
    /// Negative = draining.
    pub current_ma: Option<f32>,
    pub voltage: Option<f32>,
    pub ocv: Option<f32>,
    pub temp: Option<f32>,
    pub technology: String,
    pub health: String,
    pub charger_online: Option<bool>,
    pub charger_kind: String,
    pub input_limit_ma: Option<f32>,
    pub charge_ma: Option<f32>,
    pub charge_v: Option<f32>,
    /// Backlight level 0..1.
    pub backlight: Option<f32>,
}

pub fn power(src: &Sources) -> Power {
    let mut p = Power::default();
    if let Some(b) = &src.battery {
        p.percent = num(b.join("capacity"));
        p.status = read(b.join("status")).unwrap_or_default();
        p.current_ma = num::<f32>(b.join("current_now")).map(|v| v / 1000.0);
        p.voltage = num::<f32>(b.join("voltage_now")).map(|v| v / 1e6);
        p.ocv = num::<f32>(b.join("voltage_ocv")).map(|v| v / 1e6);
        p.temp = num::<f32>(b.join("temp")).map(|v| v / 10.0);
        p.technology = read(b.join("technology")).unwrap_or_default();
        p.health = read(b.join("health")).unwrap_or_default();
    }
    if let Some(c) = &src.charger {
        p.charger_online = num::<u8>(c.join("online")).map(|v| v != 0);
        // usb_type looks like "[Unknown] SDP DCP CDP"; the bracketed one is active.
        let usb = read(c.join("usb_type")).unwrap_or_default();
        p.charger_kind = usb
            .split_whitespace()
            .find(|t| t.starts_with('['))
            .map(|t| t.trim_matches(|c| c == '[' || c == ']').to_string())
            .or_else(|| read(c.join("type")))
            .unwrap_or_default();
        p.input_limit_ma = num::<f32>(c.join("input_current_limit")).map(|v| v / 1000.0);
        p.charge_ma = num::<f32>(c.join("constant_charge_current")).map(|v| v / 1000.0);
        p.charge_v = num::<f32>(c.join("constant_charge_voltage")).map(|v| v / 1e6);
        if p.health.is_empty() {
            p.health = read(c.join("health")).unwrap_or_default();
        }
    }
    if let Some(b) = &src.backlight {
        if let (Some(v), Some(m)) = (num::<f32>(b.join("brightness")), num::<f32>(b.join("max_brightness"))) {
            if m > 0.0 {
                p.backlight = Some(v / m);
            }
        }
    }
    p
}

/// °C per thermal zone (same order as `Sources::zones`).
pub fn temps(src: &Sources) -> Vec<Option<f32>> {
    src.zones.iter().map(|z| num::<f32>(z.path.join("temp")).map(|t| t / 1000.0)).collect()
}

pub struct DriverReading {
    pub at: Instant,
    pub power: Power,
    pub temps: Vec<Option<f32>>,
}

/// Reads `power()` and `temps()` on one worker thread. Those reads go through the
/// battery, charger and thermal drivers, and a driver can block: the SM5703 fuel
/// gauge and charger deadlocked each other while charging (2026-12), and that read
/// on the UI thread froze the app with the screen off, so the power key did nothing.
/// The UI only takes finished readings and never waits. One request is queued at
/// most, so a stuck read costs one blocked thread, not a growing pile.
pub struct DriverReader {
    request: SyncSender<()>,
    results: Receiver<DriverReading>,
}

impl DriverReader {
    pub fn start(src: Sources) -> Self {
        let (request, requests) = sync_channel::<()>(1);
        let (done, results) = channel();
        std::thread::Builder::new()
            .name("stats-drivers".into())
            .spawn(move || {
                while requests.recv().is_ok() {
                    let r = DriverReading { power: power(&src), temps: temps(&src), at: Instant::now() };
                    if done.send(r).is_err() {
                        break;
                    }
                }
            })
            .expect("spawn stats-drivers thread");
        DriverReader { request, results }
    }

    /// Ask for a new reading (ignored while one is still pending).
    pub fn request(&self) {
        let _ = self.request.try_send(());
    }

    /// The newest reading finished since the last call, if any.
    pub fn take(&self) -> Option<DriverReading> {
        self.results.try_iter().last()
    }
}

pub struct Fs {
    pub mount: String,
    pub device: String,
    pub kind: String,
    pub total: u64,
    pub used: u64,
    pub avail: u64,
    pub files: u64,
    pub files_free: u64,
}

/// Mounted filesystems backed by a real device.
pub fn filesystems() -> Vec<Fs> {
    let mut out: Vec<Fs> = Vec::new();
    let mounts = read("/proc/mounts").unwrap_or_default();
    for line in mounts.lines() {
        let f: Vec<&str> = line.split_whitespace().collect();
        if f.len() < 3 || !f[0].starts_with("/dev/") || out.iter().any(|o| o.device == f[0]) {
            continue;
        }
        let Ok(c) = std::ffi::CString::new(f[1]) else { continue };
        let mut s: libc::statvfs = unsafe { std::mem::zeroed() };
        if unsafe { libc::statvfs(c.as_ptr(), &mut s) } != 0 || s.f_blocks == 0 {
            continue;
        }
        let bs = s.f_frsize as u64;
        out.push(Fs {
            mount: f[1].replace("\\040", " "),
            device: f[0].trim_start_matches("/dev/").to_string(),
            kind: f[2].to_string(),
            total: s.f_blocks as u64 * bs,
            used: (s.f_blocks - s.f_bfree) as u64 * bs,
            avail: s.f_bavail as u64 * bs,
            files: s.f_files as u64,
            files_free: s.f_ffree as u64,
        });
    }
    out
}

// ---------------------------------------------------------------- processes

pub struct Proc {
    pub pid: i32,
    pub name: String,
    pub state: char,
    /// utime + stime, in clock ticks.
    pub ticks: u64,
    pub rss_kb: u64,
    pub threads: u32,
}

pub fn processes() -> Vec<Proc> {
    let page_kb = (unsafe { libc::sysconf(libc::_SC_PAGESIZE) }.max(4096) / 1024) as u64;
    let Ok(dir) = fs::read_dir("/proc") else { return Vec::new() };
    dir.flatten()
        .filter_map(|e| {
            let pid: i32 = e.file_name().to_str()?.parse().ok()?;
            let s = fs::read_to_string(format!("/proc/{pid}/stat")).ok()?;
            let (open, close) = (s.find('(')?, s.rfind(')')?);
            let name = s[open + 1..close].to_string();
            let f: Vec<&str> = s[close + 1..].split_whitespace().collect();
            let n = |i: usize| f.get(i).and_then(|v| v.parse::<u64>().ok()).unwrap_or(0);
            Some(Proc {
                pid,
                name,
                state: f.first().and_then(|v| v.chars().next()).unwrap_or('?'),
                ticks: n(11) + n(12),
                threads: n(17) as u32,
                rss_kb: n(21) * page_kb,
            })
        })
        .collect()
}

pub fn clock_ticks() -> f32 {
    (unsafe { libc::sysconf(libc::_SC_CLK_TCK) }).max(1) as f32
}

// ---------------------------------------------------------------- network details

#[derive(Clone, Default)]
pub struct Wifi {
    pub ssid: String,
    pub signal: Option<i32>,
    pub freq: String,
    pub channel: String,
    pub rate: String,
    pub security: String,
    pub ip: String,
    pub gateway: String,
    pub dns: String,
    pub bluetooth: String,
}

fn run(cmd: &str, args: &[&str]) -> String {
    std::process::Command::new(cmd)
        .args(args)
        .output()
        .map(|o| String::from_utf8_lossy(&o.stdout).into_owned())
        .unwrap_or_default()
}

/// Slow (starts processes): call from a worker thread.
pub fn wifi(iface: &str) -> Wifi {
    let mut w = Wifi::default();
    // Cached scan results only: a rescan costs power and airtime.
    let list = run("nmcli", &["-t", "-f", "active,signal,ssid,freq,rate,security,chan", "dev", "wifi", "list", "--rescan", "no"]);
    if let Some(f) = list.lines().map(crate::modules::wifi::terse_fields).find(|f| f.first().map(String::as_str) == Some("yes")) {
        let g = |i: usize| f.get(i).cloned().unwrap_or_default();
        w.signal = g(1).parse().ok();
        w.ssid = g(2);
        w.freq = g(3);
        w.rate = g(4);
        w.security = g(5);
        w.channel = g(6);
    }
    w.ip = run("ip", &["-4", "-o", "addr", "show", "dev", iface])
        .split_whitespace()
        .skip_while(|t| *t != "inet")
        .nth(1)
        .unwrap_or("")
        .to_string();
    // Default route from /proc/net/route (gateway is little-endian hex).
    w.gateway = read("/proc/net/route")
        .unwrap_or_default()
        .lines()
        .skip(1)
        .map(|l| l.split_whitespace().collect::<Vec<_>>())
        .find(|f| f.len() > 2 && f[1] == "00000000")
        .and_then(|f| u32::from_str_radix(f[2], 16).ok())
        .map(|g| std::net::Ipv4Addr::from(g.swap_bytes()).to_string())
        .unwrap_or_default();
    w.dns = read("/etc/resolv.conf")
        .unwrap_or_default()
        .lines()
        .filter_map(|l| l.strip_prefix("nameserver").map(|s| s.trim().to_string()))
        .collect::<Vec<_>>()
        .join(", ");
    w.bluetooth = bluetooth();
    w
}

fn bluetooth() -> String {
    for r in list("/sys/class/rfkill") {
        let p = Path::new("/sys/class/rfkill").join(&r);
        if read(p.join("type")).as_deref() == Some("bluetooth") {
            let name = read(p.join("name")).unwrap_or(r);
            let soft = read(p.join("soft")).as_deref() == Some("1");
            let hard = read(p.join("hard")).as_deref() == Some("1");
            let state = if hard { "hardware blocked" } else if soft { "blocked (off)" } else { "on" };
            return format!("{name} · {state}");
        }
    }
    if Path::new("/sys/class/bluetooth/hci0").exists() { "hci0 · present".into() } else { "none".into() }
}

// ---------------------------------------------------------------- device

pub struct Device {
    pub model: String,
    pub hostname: String,
    pub os: String,
    pub kernel: String,
    pub kernel_build: String,
    pub cpu: String,
    pub display: String,
}

pub fn device(ncpu: usize) -> Device {
    let model = read("/proc/device-tree/model").map(|s| s.trim_end_matches('\0').to_string()).unwrap_or_default();
    let os = read("/etc/os-release")
        .unwrap_or_default()
        .lines()
        .find_map(|l| l.strip_prefix("PRETTY_NAME=").map(|v| v.trim_matches('"').to_string()))
        .unwrap_or_default();
    let os = match read("/etc/debian_version") {
        Some(v) if !os.is_empty() => format!("{os} ({v})"),
        _ => os,
    };
    let cpuinfo = read("/proc/cpuinfo").unwrap_or_default();
    let part = cpuinfo.lines().find_map(|l| l.strip_prefix("CPU part").map(|v| v.trim_start_matches([' ', '\t', ':']).to_string()));
    let core = match part.as_deref() {
        Some("0xd03") => "Cortex-A53",
        Some("0xd04") => "Cortex-A35",
        Some("0xd05") => "Cortex-A55",
        Some("0xd07") => "Cortex-A57",
        Some("0xd08") => "Cortex-A72",
        Some("0xd09") => "Cortex-A73",
        _ => std::env::consts::ARCH,
    };
    let freq = num::<u64>("/sys/devices/system/cpu/cpu0/cpufreq/cpuinfo_max_freq")
        .map(|k| format!(" @ {:.2} GHz", k as f32 / 1e6))
        .unwrap_or_else(|| " (no cpufreq)".into());
    let display = read("/sys/class/graphics/fb0/virtual_size")
        .map(|s| s.replace(',', "×"))
        .map(|s| format!("{s} · fb0 ({}fb)", read("/sys/class/graphics/fb0/name").unwrap_or_default()))
        .unwrap_or_default();
    Device {
        model,
        hostname: read("/proc/sys/kernel/hostname").unwrap_or_default(),
        os,
        kernel: read("/proc/sys/kernel/osrelease").unwrap_or_default(),
        kernel_build: read("/proc/sys/kernel/version").unwrap_or_default(),
        cpu: format!("{ncpu} × {core}{freq}"),
        display,
    }
}
