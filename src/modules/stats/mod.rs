//! Stats module: live statistics of the tablet with charts.
//!
//! Sampling:
//! - every 1 s while the screen is on: CPU, memory, network, disk, battery current,
//!   temperatures → "last 2 min" charts. (cpuidle residency and the process list are
//!   only read while their section is open.)
//! - every 30 s, also while the screen is off: battery level, average current, CPU,
//!   temperatures → "last 2 h" charts. That is two tiny wake-ups a minute.
//! - Wi-Fi details (nmcli) every 10 s, only while Overview or Network is open.
//!
//! Nothing is drawn unless the Stats page is open.

mod sample;

use crate::platform::power::ScreenPower;
use crate::{AppState, AppWindow, ChartData, CoreLoad, Meter, OvTile, Part, ProcRow, Series, Stat, StatsState};
use sample::*;
use slint::{Color, ComponentHandle, ModelRc, SharedString, Timer, TimerMode, VecModel};
use std::cell::RefCell;
use std::collections::{HashMap, VecDeque};
use std::fmt::Write as _;
use std::rc::Rc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

const FAST: Duration = Duration::from_secs(1);
const SHORT_N: usize = 120; // 2 min of 1 s samples
const SLOW: Duration = Duration::from_secs(30);
const LONG_N: usize = 240; // 2 h of 30 s samples
const SIGNAL_N: usize = 60; // 10 min of 10 s samples
/// SM-T585 battery (EB-BT585ABE), used for the time-left estimate.
const PACK_MAH: f32 = 7300.0;

const BLUE: u32 = 0x4c9aff;
const GREEN: u32 = 0x1db954;
const ORANGE: u32 = 0xf5a524;
const PURPLE: u32 = 0xa78bfa;
const PINK: u32 = 0xf472b6;
const CYAN: u32 = 0x22d3ee;
const RED: u32 = 0xe5484d;
const DIM: u32 = 0x3a3a46;
const ZONE_COLORS: [u32; 6] = [RED, ORANGE, GREEN, BLUE, PURPLE, CYAN];

fn rgb(c: u32) -> Color {
    Color::from_rgb_u8((c >> 16) as u8, (c >> 8) as u8, c as u8)
}

fn model<T: Clone + 'static>(v: Vec<T>) -> ModelRc<T> {
    ModelRc::new(VecModel::from(v))
}

fn stat(label: &str, value: impl Into<SharedString>) -> Stat {
    Stat { label: label.into(), value: value.into() }
}

// ---------------------------------------------------------------- formatting

fn bytes(b: f64) -> String {
    const U: [&str; 5] = ["B", "KB", "MB", "GB", "TB"];
    let mut v = b.max(0.0);
    let mut i = 0;
    while v >= 1000.0 && i < U.len() - 1 {
        v /= 1024.0;
        i += 1;
    }
    if i == 0 || v >= 100.0 {
        format!("{v:.0} {}", U[i])
    } else {
        format!("{v:.1} {}", U[i])
    }
}

fn kib(k: u64) -> String {
    bytes(k as f64 * 1024.0)
}

fn rate(b: f32) -> String {
    format!("{}/s", bytes(b as f64))
}

fn dur(secs: f64) -> String {
    let s = secs.max(0.0) as u64;
    match s {
        0..60 => format!("{s} s"),
        60..3600 => format!("{} min {} s", s / 60, s % 60),
        3600..86400 => format!("{} h {} min", s / 3600, s % 3600 / 60),
        _ => format!("{} d {} h", s / 86400, s % 86400 / 3600),
    }
}

fn pct(f: f32) -> String {
    format!("{:.0}%", f * 100.0)
}

fn per_s(v: f32) -> String {
    if v >= 10_000.0 { format!("{:.1} k/s", v / 1000.0) } else { format!("{v:.0}/s") }
}

fn or_dash<T>(o: Option<T>, f: impl Fn(T) -> String) -> String {
    o.map(f).unwrap_or_else(|| "—".into())
}

fn local_time(epoch: i64, fmt: &str) -> String {
    unsafe {
        let t: libc::time_t = epoch as _;
        let mut tm: libc::tm = std::mem::zeroed();
        libc::localtime_r(&t, &mut tm);
        let mut buf = [0u8; 64];
        let cfmt = std::ffi::CString::new(fmt).unwrap();
        let n = libc::strftime(buf.as_mut_ptr().cast(), buf.len(), cfmt.as_ptr(), &tm);
        String::from_utf8_lossy(&buf[..n]).into_owned()
    }
}

/// Smallest of 1, 2, 5 × 10^k that is ≥ v.
fn nice(v: f32) -> f32 {
    if v <= 0.0 {
        return 1.0;
    }
    let p = 10f32.powf(v.log10().floor());
    [1.0, 2.0, 5.0, 10.0].into_iter().map(|m| m * p).find(|c| *c >= v * 0.999).unwrap_or(10.0 * p)
}

// ---------------------------------------------------------------- history

struct Ring {
    cap: usize,
    v: VecDeque<f32>,
}

impl Ring {
    fn new(cap: usize) -> Self {
        Ring { cap, v: VecDeque::with_capacity(cap) }
    }
    fn push(&mut self, x: f32) {
        if !x.is_finite() {
            return;
        }
        if self.v.len() == self.cap {
            self.v.pop_front();
        }
        self.v.push_back(x);
    }
    fn max(&self) -> f32 {
        self.v.iter().copied().fold(f32::MIN, f32::max)
    }
    fn min(&self) -> f32 {
        self.v.iter().copied().fold(f32::MAX, f32::min)
    }
    fn last(&self) -> Option<f32> {
        self.v.back().copied()
    }

    /// (line, area) path commands in a 1000×1000 box; `lo` at the bottom, `hi` at the
    /// top. The newest sample is at the right edge.
    fn paths(&self, lo: f32, hi: f32) -> (SharedString, SharedString) {
        let n = self.v.len();
        if n < 2 {
            return ("M 0 1000".into(), "M 0 1000".into());
        }
        let off = self.cap - n;
        let span = (hi - lo).max(1e-6);
        let y = |v: f32| 1000.0 - ((v - lo) / span).clamp(0.0, 1.0) * 1000.0;
        let x = |i: usize| (off + i) as f32 * 1000.0 / (self.cap - 1).max(1) as f32;
        let mut line = String::with_capacity(n * 16);
        for (i, &v) in self.v.iter().enumerate() {
            let _ = write!(line, "{}{:.1} {:.1}", if i == 0 { "M " } else { " L " }, x(i), y(v));
        }
        let base = y(0f32.clamp(lo, hi));
        let area = format!("{line} L 1000 {base:.1} L {:.1} {base:.1} Z", x(0));
        (line.into(), area.into())
    }
}

struct Line<'a> {
    ring: &'a Ring,
    color: u32,
    label: &'a str,
    value: String,
}

fn chart(title: &str, value: String, span: &str, lo: f32, hi: f32, axis: impl Fn(f32) -> String, lines: Vec<Line>) -> ChartData {
    let zero = if lo < 0.0 && hi > 0.0 { hi / (hi - lo) } else { -1.0 };
    // Filled areas only for a single line: overlapping fills turn to mud.
    let fill = lines.len() == 1;
    let series = lines
        .into_iter()
        .map(|l| {
            let (line, area) = l.ring.paths(lo, hi);
            let area = if fill { area } else { "M 0 1000".into() };
            Series { line, area, color: rgb(l.color), label: l.label.into(), value: l.value.into() }
        })
        .collect();
    ChartData {
        title: title.into(),
        value: value.into(),
        top: axis(hi).into(),
        bottom: axis(lo).into(),
        span: span.into(),
        zero,
        series: model(series),
    }
}

/// 0-based scale for byte rates: round KB / MB steps, at least `floor`.
fn scale(rings: &[&Ring], floor: f32) -> f32 {
    let max = rings.iter().map(|r| r.max()).fold(floor, f32::max);
    let unit = if max >= 1024.0 * 1024.0 { 1024.0 * 1024.0 } else { 1024.0 };
    nice(max / unit) * unit
}

/// Scale for signed values (current): symmetric steps around 0.
fn signed_scale(r: &Ring) -> (f32, f32) {
    if r.v.is_empty() {
        return (-1000.0, 0.0);
    }
    let lo = if r.min() < 0.0 { -nice(-r.min()) } else { 0.0 };
    let hi = if r.max() > 0.0 { nice(r.max()) } else { 0.0 };
    if lo == 0.0 && hi == 0.0 { (-100.0, 0.0) } else { (lo, hi) }
}

fn temp_scale(rings: &[Ring]) -> (f32, f32) {
    let (mut lo, mut hi) = (f32::MAX, f32::MIN);
    for r in rings.iter().filter(|r| !r.v.is_empty()) {
        lo = lo.min(r.min());
        hi = hi.max(r.max());
    }
    if lo > hi {
        return (20.0, 50.0);
    }
    let lo = ((lo - 2.0) / 10.0).floor() * 10.0;
    let hi = (((hi + 2.0) / 10.0).ceil() * 10.0).max(lo + 10.0);
    (lo, hi)
}

// ---------------------------------------------------------------- state

#[derive(Default)]
struct Rates {
    valid: bool,
    cpu: CpuUse,
    cores: Vec<CpuUse>,
    /// Per core, per cpuidle state: share of the last interval (0..1).
    idle: Vec<Vec<f32>>,
    ctxt: f32,
    intr: f32,
    forks: f32,
    rx: f32,
    tx: f32,
    read: f32,
    write: f32,
    read_iops: f32,
    write_iops: f32,
    disk_busy: f32,
}

struct Short {
    cpu: Ring,
    cpu_sys: Ring,
    cpu_io: Ring,
    mem: Ring,
    cache: Ring,
    rx: Ring,
    tx: Ring,
    read: Ring,
    write: Ring,
    busy: Ring,
    current: Ring,
    temps: Vec<Ring>,
}

impl Short {
    fn new(zones: usize) -> Self {
        let r = || Ring::new(SHORT_N);
        Short {
            cpu: r(),
            cpu_sys: r(),
            cpu_io: r(),
            mem: r(),
            cache: r(),
            rx: r(),
            tx: r(),
            read: r(),
            write: r(),
            busy: r(),
            current: r(),
            temps: (0..zones).map(|_| r()).collect(),
        }
    }
}

struct Long {
    level: Ring,
    current: Ring,
    cpu: Ring,
    temps: Vec<Ring>,
}

#[derive(Default)]
struct WifiBox {
    info: Wifi,
    seq: u64,
}

struct Stats {
    src: Sources,
    device: Device,
    started: Instant,
    prev: Option<(Instant, Counters)>,
    last: Counters,
    rates: Rates,
    mem: Mem,
    /// Reads battery, charger and temperatures off the UI thread.
    driver: DriverReader,
    /// Newest reading from `driver` and when it was taken.
    power: Power,
    temps: Vec<Option<f32>>,
    driver_at: Option<Instant>,
    load: Load,
    short: Short,
    long: Long,
    long_prev: Option<sample::CpuTimes>,
    /// Current samples since the last 30 s point, averaged into `long.current`.
    current_acc: (f64, u32),
    wifi: Arc<Mutex<WifiBox>>,
    wifi_busy: Arc<AtomicBool>,
    wifi_seen: u64,
    signal: Ring,
    ticks: u64,
    procs: Vec<(Proc, f32)>,
    proc_prev: HashMap<i32, u64>,
    proc_at: Option<Instant>,
    filesystems: Vec<Fs>,
}

impl Stats {
    fn new() -> Self {
        let src = Sources::find();
        let zones = src.zones.len();
        let device = device(src.ncpu);
        let mut s = Stats {
            device,
            started: Instant::now(),
            prev: None,
            last: Counters::default(),
            rates: Rates::default(),
            mem: mem(),
            driver: DriverReader::start(src.clone()),
            power: Power::default(),
            temps: vec![None; zones],
            driver_at: None,
            load: load(),
            short: Short::new(zones),
            long: Long {
                level: Ring::new(LONG_N),
                current: Ring::new(LONG_N),
                cpu: Ring::new(LONG_N),
                temps: (0..zones).map(|_| Ring::new(LONG_N)).collect(),
            },
            long_prev: None,
            current_acc: (0.0, 0),
            wifi: Arc::default(),
            wifi_busy: Arc::default(),
            wifi_seen: 0,
            signal: Ring::new(SIGNAL_N),
            ticks: 0,
            procs: Vec::new(),
            proc_prev: HashMap::new(),
            proc_at: None,
            filesystems: filesystems(),
            src,
        };
        s.slow();
        s
    }

    /// Screen came back on: the 2-minute charts restart (they'd otherwise join
    /// samples from before and after the gap).
    fn resume(&mut self) {
        self.prev = None;
        self.rates.valid = false;
        self.short = Short::new(self.src.zones.len());
    }

    /// 1 s sample (screen on). `section` is the open section when the page is visible.
    fn fast(&mut self, section: Option<&str>) {
        let now = Instant::now();
        let c = counters(&self.src, section == Some("cpu"));
        if let Some((t, p)) = &self.prev {
            let dt = (now - *t).as_secs_f32().max(0.001);
            let d = |a: u64, b: u64| b.saturating_sub(a) as f32 / dt;
            let r = &mut self.rates;
            r.valid = true;
            r.cpu = cpu_use(&p.cpu, &c.cpu);
            r.cores = p.cores.iter().zip(&c.cores).map(|(a, b)| cpu_use(a, b)).collect();
            r.idle = if !p.idle.is_empty() && p.idle.len() == c.idle.len() {
                p.idle
                    .iter()
                    .zip(&c.idle)
                    .map(|(a, b)| a.iter().zip(b).map(|(x, y)| (y.saturating_sub(*x) as f32 / (dt * 1e6)).clamp(0.0, 1.0)).collect())
                    .collect()
            } else {
                Vec::new()
            };
            r.ctxt = d(p.ctxt, c.ctxt);
            r.intr = d(p.intr, c.intr);
            r.forks = d(p.forks, c.forks);
            r.rx = d(p.net.rx_bytes, c.net.rx_bytes);
            r.tx = d(p.net.tx_bytes, c.net.tx_bytes);
            r.read = d(p.disk.read_sectors, c.disk.read_sectors) * 512.0;
            r.write = d(p.disk.write_sectors, c.disk.write_sectors) * 512.0;
            r.read_iops = d(p.disk.reads, c.disk.reads);
            r.write_iops = d(p.disk.writes, c.disk.writes);
            r.disk_busy = (d(p.disk.busy_ms, c.disk.busy_ms) / 1000.0).clamp(0.0, 1.0);

            let s = &mut self.short;
            s.cpu.push(r.cpu.busy * 100.0);
            s.cpu_sys.push((r.cpu.system + r.cpu.irq) * 100.0);
            s.cpu_io.push(r.cpu.iowait * 100.0);
            s.rx.push(r.rx);
            s.tx.push(r.tx);
            s.read.push(r.read);
            s.write.push(r.write);
            s.busy.push(r.disk_busy * 100.0);
        }
        self.last = c.clone();
        self.prev = Some((now, c));

        self.mem = mem();
        if self.mem.total > 0 {
            let t = self.mem.total as f32;
            self.short.mem.push(self.mem.used() as f32 / t * 100.0);
            self.short.cache.push((self.mem.cached + self.mem.buffers) as f32 / t * 100.0);
        }
        if self.driver_values() {
            if let Some(c) = self.power.current_ma {
                self.short.current.push(c);
                self.current_acc.0 += c as f64;
                self.current_acc.1 += 1;
            }
            for (r, t) in self.short.temps.iter_mut().zip(&self.temps) {
                if let Some(t) = t {
                    r.push(*t);
                }
            }
        }
        self.load = load();

        if section == Some("processes") {
            self.sample_procs();
        } else {
            self.proc_at = None;
        }
        if matches!(section, Some("memory" | "device")) && self.ticks % 10 == 0 {
            self.filesystems = filesystems();
        }
        if matches!(section, Some("overview" | "network")) && (self.ticks % 10 == 0 || self.wifi_seen == 0) {
            self.refresh_wifi();
        }
        let (seq, signal) = {
            let w = self.wifi.lock().unwrap();
            (w.seq, w.info.signal)
        };
        if seq != self.wifi_seen {
            self.wifi_seen = seq;
            if let Some(sig) = signal {
                self.signal.push(sig as f32);
            }
        }
        self.ticks += 1;
    }

    /// 30 s sample (screen on or off).
    fn slow(&mut self) {
        self.driver_values();
        // Only a reading from this period counts: if a driver is stuck, the charts
        // stop instead of repeating its last value.
        let recent = self.driver_at.is_some_and(|t| t.elapsed() < SLOW + Duration::from_secs(5));
        if recent {
            if let Some(l) = self.power.percent {
                self.long.level.push(l);
            }
        }
        let (sum, n) = std::mem::take(&mut self.current_acc);
        let avg = if n > 0 {
            Some((sum / n as f64) as f32)
        } else if recent {
            self.power.current_ma
        } else {
            None
        };
        if let Some(a) = avg {
            self.long.current.push(a);
        }
        if recent {
            for (r, t) in self.long.temps.iter_mut().zip(&self.temps) {
                if let Some(t) = t {
                    r.push(*t);
                }
            }
        }
        let c = counters(&self.src, false).cpu;
        if let Some(prev) = &self.long_prev {
            self.long.cpu.push(cpu_use(prev, &c).busy * 100.0);
        }
        self.long_prev = Some(c);
    }

    /// Takes the newest battery/charger/temperature reading, if one arrived, and
    /// asks the reader thread for the next one. True if a new reading arrived.
    fn driver_values(&mut self) -> bool {
        let fresh = match self.driver.take() {
            Some(r) => {
                self.power = r.power;
                self.temps = r.temps;
                self.driver_at = Some(r.at);
                true
            }
            None => false,
        };
        self.driver.request();
        fresh
    }

    fn sample_procs(&mut self) {
        let now = Instant::now();
        let dt = self.proc_at.map(|t| (now - t).as_secs_f32().max(0.001));
        let hz = clock_ticks();
        let list: Vec<(Proc, f32)> = processes()
            .into_iter()
            .map(|p| {
                let cpu = match (dt, self.proc_prev.get(&p.pid)) {
                    (Some(dt), Some(&old)) => p.ticks.saturating_sub(old) as f32 / hz / dt,
                    _ => 0.0,
                };
                (p, cpu)
            })
            .collect();
        self.proc_prev = list.iter().map(|(p, _)| (p.pid, p.ticks)).collect();
        self.proc_at = Some(now);
        self.procs = list;
    }

    fn refresh_wifi(&self) {
        let Some(iface) = self.src.net_if.clone() else { return };
        if self.wifi_busy.swap(true, Ordering::SeqCst) {
            return;
        }
        let (w, busy) = (self.wifi.clone(), self.wifi_busy.clone());
        std::thread::spawn(move || {
            let info = sample::wifi(&iface);
            let mut b = w.lock().unwrap();
            b.info = info;
            b.seq += 1;
            busy.store(false, Ordering::SeqCst);
        });
    }

    // ------------------------------------------------------------ UI

    fn show(&self, ui: &AppWindow) {
        let st = ui.global::<StatsState>();
        match st.get_section().as_str() {
            "cpu" => self.show_cpu(&st),
            "memory" => self.show_memory(&st),
            "battery" => self.show_battery(&st),
            "network" => self.show_network(&st),
            "thermal" => self.show_thermal(&st),
            "processes" => self.show_processes(&st),
            "device" => self.show_device(&st),
            _ => self.show_overview(&st),
        }
    }

    fn cpu_now(&self) -> String {
        if self.rates.valid { pct(self.rates.cpu.busy) } else { "…".into() }
    }

    fn load_text(&self) -> String {
        let a = self.load.avg;
        format!("{:.2}  {:.2}  {:.2}", a[0], a[1], a[2])
    }

    fn power_w(&self) -> Option<f32> {
        Some(self.power.voltage? * self.power.current_ma?.abs() / 1000.0)
    }

    fn show_overview(&self, st: &StatsState) {
        let r = &self.rates;
        let (s, l) = (&self.short, &self.long);
        let tile = |title: &str, value: String, sub: String, color: u32, ring: &Ring, lo: f32, hi: f32, target: &str| {
            let (line, area) = ring.paths(lo, hi);
            OvTile {
                title: title.into(),
                value: value.into(),
                sub: sub.into(),
                color: rgb(color),
                line,
                area,
                target: target.into(),
            }
        };
        let m = &self.mem;
        let p = &self.power;
        let battery_sub = format!(
            "{} · {} · {}",
            p.status,
            or_dash(p.current_ma, |c| format!("{c:.0} mA")),
            or_dash(self.power_w(), |w| format!("{w:.2} W"))
        );
        let zone = |i: usize| self.temps.get(i).copied().flatten();
        let temp_sub = self
            .src
            .zones
            .iter()
            .enumerate()
            .skip(1)
            .map(|(i, z)| format!("{} {}", z.name, or_dash(zone(i), |t| format!("{t:.0}°"))))
            .collect::<Vec<_>>()
            .join(" · ");
        let (tlo, thi) = temp_scale(&s.temps[..s.temps.len().min(1)]);
        let wifi = self.wifi.lock().unwrap().info.clone();
        let root = self.filesystems.iter().find(|f| f.mount == "/");
        let tiles = vec![
            tile("CPU", self.cpu_now(), format!("load {:.2} · {} cores", self.load.avg[0], self.src.ncpu), BLUE, &s.cpu, 0.0, 100.0, "cpu"),
            tile(
                "Memory",
                kib(m.used()),
                format!("of {} · {} available", kib(m.total), kib(m.available)),
                PURPLE,
                &s.mem,
                0.0,
                100.0,
                "memory",
            ),
            tile("Battery · 2 h", or_dash(p.percent, |v| format!("{v:.0}%")), battery_sub, if p.charger_online == Some(true) { ORANGE } else { GREEN }, &l.level, 0.0, 100.0, "battery"),
            tile(
                &format!("Temperature · {}", self.src.zones.first().map(|z| z.name.as_str()).unwrap_or("")),
                or_dash(zone(0), |t| format!("{t:.1} °C")),
                temp_sub,
                RED,
                s.temps.first().unwrap_or(&Ring::new(1)),
                tlo,
                thi,
                "thermal",
            ),
            tile(
                "Wi-Fi",
                if r.valid { format!("↓ {}", rate(r.rx)) } else { "…".into() },
                format!(
                    "↑ {} · {} · {}",
                    rate(r.tx),
                    if wifi.ssid.is_empty() { "—".to_string() } else { wifi.ssid.clone() },
                    or_dash(wifi.signal, |v| format!("{v}%"))
                ),
                CYAN,
                &s.rx,
                0.0,
                scale(&[&s.rx], 10_240.0),
                "network",
            ),
            tile(
                "Disk",
                or_dash(root, |f| format!("{} free", bytes(f.avail as f64))),
                format!("read {} · write {}", rate(r.read), rate(r.write)),
                PINK,
                &s.write,
                0.0,
                scale(&[&s.write], 10_240.0),
                "memory",
            ),
        ];
        st.set_overview(model(tiles));
        st.set_overview_facts(model(vec![
            stat("Uptime", dur(self.load.uptime)),
            stat("Load (1/5/15 min)", self.load_text()),
            stat("Tasks", format!("{} · {} running", self.load.tasks, self.load.running)),
            stat("Context switches", per_s(r.ctxt)),
            stat("Interrupts", per_s(r.intr)),
            stat("Screen brightness", or_dash(p.backlight, pct)),
            stat("Battery voltage", or_dash(p.voltage, |v| format!("{v:.3} V"))),
            stat("Wi-Fi IP", if wifi.ip.is_empty() { "—".into() } else { wifi.ip.clone() }),
            stat("This app", kib(self_rss())),
        ]));
    }

    fn show_cpu(&self, st: &StatsState) {
        let r = &self.rates;
        let s = &self.short;
        st.set_cpu_chart(chart(
            "CPU usage (all cores)",
            self.cpu_now(),
            "last 2 min · 1 s samples",
            0.0,
            100.0,
            |v| format!("{v:.0}%"),
            vec![
                Line { ring: &s.cpu, color: BLUE, label: "total", value: or_dash(s.cpu.last(), |v| format!("{v:.0}%")) },
                Line { ring: &s.cpu_sys, color: ORANGE, label: "kernel + IRQ", value: or_dash(s.cpu_sys.last(), |v| format!("{v:.0}%")) },
                Line { ring: &s.cpu_io, color: RED, label: "I/O wait", value: or_dash(s.cpu_io.last(), |v| format!("{v:.0}%")) },
            ],
        ));
        st.set_cpu_long_chart(chart(
            "CPU usage, 30 s averages",
            or_dash(self.long.cpu.last(), |v| format!("{v:.0}%")),
            "last 2 h · also while the screen is off",
            0.0,
            100.0,
            |v| format!("{v:.0}%"),
            vec![Line { ring: &self.long.cpu, color: BLUE, label: "total", value: String::new() }],
        ));

        let names = &self.src.idle_names;
        st.set_idle_shallow(names.first().cloned().unwrap_or_else(|| "shallow idle".into()).into());
        st.set_idle_deep(if names.len() > 1 { names[1..].join(" + ") } else { "deep idle".into() }.into());
        let cores = r
            .cores
            .iter()
            .enumerate()
            .map(|(i, u)| {
                let idle = r.idle.get(i);
                let shallow = idle.and_then(|v| v.first().copied()).unwrap_or(0.0);
                let deep: f32 = idle.map(|v| v.iter().skip(1).sum()).unwrap_or(0.0);
                // Residency can overlap rounding; keep the bar within 100%.
                let busy = u.busy;
                let scale = if busy + shallow + deep > 1.0 { 1.0 / (busy + shallow + deep) } else { 1.0 };
                let deep_off = (1..names.len()).all(|s| read(format!("/sys/devices/system/cpu/cpu{i}/cpuidle/state{s}/disable")).as_deref() == Some("1"));
                let note = if idle.is_none() {
                    "measuring…".to_string()
                } else if deep_off && names.len() > 1 {
                    format!("{} {}  ·  deep off", names[0], pct(shallow))
                } else {
                    format!("deep {}  ·  {} {}", pct(deep), names.first().map(String::as_str).unwrap_or(""), pct(shallow))
                };
                CoreLoad {
                    name: format!("cpu{i}").into(),
                    busy: busy * scale,
                    shallow: shallow * scale,
                    deep: deep * scale,
                    text: pct(busy).into(),
                    note: note.into(),
                }
            })
            .collect();
        st.set_cores(model(cores));

        let c = &r.cpu;
        let idle = (1.0 - c.user - c.system - c.irq - c.iowait).max(0.0);
        let mut start = 0.0;
        let mut parts = Vec::new();
        for (label, size, color) in [("user", c.user, BLUE), ("kernel", c.system, ORANGE), ("IRQ", c.irq, PURPLE), ("I/O wait", c.iowait, RED), ("idle", idle, DIM)] {
            parts.push(Part { label: label.into(), start, size, text: pct(size).into(), color: rgb(color) });
            start += size;
        }
        st.set_cpu_split(model(parts));

        let since_boot = {
            let t = &self.last.cpu;
            let total = t.total().max(1) as f32;
            1.0 - (t.idle + t.iowait) as f32 / total
        };
        st.set_cpu_facts(model(vec![
            stat("Load (1/5/15 min)", self.load_text()),
            stat("Tasks", format!("{} · {} running", self.load.tasks, self.load.running)),
            stat("Context switches", per_s(r.ctxt)),
            stat("Interrupts", per_s(r.intr)),
            stat("New processes", per_s(r.forks)),
            stat("Busy since boot", pct(since_boot)),
            stat("Cores online", read("/sys/devices/system/cpu/online").unwrap_or_default()),
            stat("Idle states", names.join(", ")),
            stat("Uptime", dur(self.load.uptime)),
            stat("Frequency", "fixed (no cpufreq)"),
        ]));
    }

    fn show_memory(&self, st: &StatsState) {
        let m = &self.mem;
        let s = &self.short;
        let r = &self.rates;
        st.set_mem_chart(chart(
            "Memory",
            format!("{} / {}", kib(m.used()), kib(m.total)),
            "last 2 min",
            0.0,
            100.0,
            |v| format!("{v:.0}%"),
            vec![
                Line { ring: &s.mem, color: PURPLE, label: "programs", value: or_dash(s.mem.last(), |v| format!("{v:.0}%")) },
                Line { ring: &s.cache, color: CYAN, label: "cache + buffers", value: or_dash(s.cache.last(), |v| format!("{v:.0}%")) },
            ],
        ));
        let t = m.total.max(1) as f32;
        let apps = m.total.saturating_sub(m.free + m.buffers + m.cached);
        let mut start = 0.0;
        let mut parts = Vec::new();
        for (label, kb, color) in [("programs", apps, PURPLE), ("buffers", m.buffers, ORANGE), ("cache", m.cached, CYAN), ("free", m.free, DIM)] {
            let size = kb as f32 / t;
            parts.push(Part { label: label.into(), start, size, text: kib(kb).into(), color: rgb(color) });
            start += size;
        }
        st.set_mem_parts(model(parts));
        st.set_mem_facts(model(vec![
            stat("Total", kib(m.total)),
            stat("In use", format!("{} ({})", kib(m.used()), pct(m.used() as f32 / t))),
            stat("Available", kib(m.available)),
            stat("Free (unused)", kib(m.free)),
            stat("Page cache", kib(m.cached)),
            stat("Buffers", kib(m.buffers)),
            stat("Shared / tmpfs", kib(m.shmem)),
            stat("Kernel slab", kib(m.slab)),
            stat(
                "Swap",
                if m.swap_total == 0 { "none".into() } else { format!("{} / {}", kib(m.swap_total - m.swap_free), kib(m.swap_total)) },
            ),
            stat("This app", kib(self_rss())),
        ]));

        let meters = self
            .filesystems
            .iter()
            .map(|f| {
                let u = f.used as f32 / f.total.max(1) as f32;
                Meter {
                    label: format!("{}  ({})", f.mount, f.device).into(),
                    value: u,
                    text: format!("{} / {}", bytes(f.used as f64), bytes(f.total as f64)).into(),
                    color: rgb(if u > 0.9 { RED } else if u > 0.75 { ORANGE } else { GREEN }),
                }
            })
            .collect();
        st.set_storage(model(meters));

        let hi = scale(&[&s.read, &s.write], 10_240.0);
        st.set_disk_chart(chart(
            &format!("Disk throughput ({})", self.src.disk.as_deref().unwrap_or("?")),
            format!("R {}  W {}", rate(r.read), rate(r.write)),
            "last 2 min",
            0.0,
            hi,
            |v| bytes(v as f64),
            vec![
                Line { ring: &s.read, color: GREEN, label: "read", value: rate(r.read) },
                Line { ring: &s.write, color: ORANGE, label: "write", value: rate(r.write) },
            ],
        ));
        st.set_disk_busy_chart(chart(
            "Disk busy",
            pct(r.disk_busy),
            "time with I/O in flight",
            0.0,
            100.0,
            |v| format!("{v:.0}%"),
            vec![Line { ring: &s.busy, color: PINK, label: "busy", value: String::new() }],
        ));
        let d = &self.last.disk;
        let root = self.filesystems.iter().find(|f| f.mount == "/");
        st.set_storage_facts(model(vec![
            stat("Device", self.src.disk.clone().unwrap_or_default()),
            stat("Root filesystem", or_dash(root, |f| format!("{} on {}", f.kind, f.device))),
            stat("Read since boot", bytes(d.read_sectors as f64 * 512.0)),
            stat("Written since boot", bytes(d.write_sectors as f64 * 512.0)),
            stat("Read operations", format!("{} · {}", d.reads, per_s(r.read_iops))),
            stat("Write operations", format!("{} · {}", d.writes, per_s(r.write_iops))),
            stat("Root files (inodes)", or_dash(root, |f| format!("{} / {}", f.files - f.files_free, f.files))),
            stat("Root free", or_dash(root, |f| bytes(f.avail as f64))),
        ]));
    }

    fn show_battery(&self, st: &StatsState) {
        let p = &self.power;
        let level = p.percent.unwrap_or(0.0);
        let plugged = p.charger_online == Some(true);
        let cur = p.current_ma;
        st.set_battery_big(or_dash(p.percent, |v| format!("{v:.0}%")).into());
        st.set_battery_level(level / 100.0);
        st.set_battery_color(rgb(if plugged {
            ORANGE
        } else if level <= 15.0 {
            RED
        } else {
            GREEN
        }));
        st.set_battery_status(
            format!(
                "{}{}",
                p.status,
                if plugged { format!(" · plugged in ({})", p.charger_kind) } else { " · on battery".into() }
            )
            .into(),
        );
        st.set_battery_side(format!("{}  {}", or_dash(cur, |c| format!("{c:.0} mA")), or_dash(self.power_w(), |w| format!("{w:.2} W"))).into());
        // Time estimate from the 1-minute average of the current.
        let recent: Vec<f32> = self.short.current.v.iter().rev().take(60).copied().collect();
        let avg = if recent.is_empty() { cur } else { Some(recent.iter().sum::<f32>() / recent.len() as f32) };
        let eta = match avg {
            Some(a) if a < -1.0 && plugged => "Plugged in but draining: the charger gives less than the tablet uses".to_string(),
            Some(a) if a < -1.0 => {
                format!("≈ {} left at this rate ({:.0} mAh pack, 1 min average)", dur((level / 100.0 * PACK_MAH / -a * 3600.0) as f64), PACK_MAH)
            }
            Some(a) if a > 1.0 && level < 100.0 => {
                format!("≈ {} to full at {:.0} mA", dur(((100.0 - level) / 100.0 * PACK_MAH / a * 3600.0) as f64), a)
            }
            _ => String::new(),
        };
        st.set_battery_eta(eta.into());

        let (lo, hi) = signed_scale(&self.short.current);
        st.set_current_chart(chart(
            "Battery current",
            or_dash(cur, |c| format!("{c:.0} mA")),
            "last 2 min · below 0 = draining",
            lo,
            hi,
            |v| format!("{v:.0}"),
            vec![Line { ring: &self.short.current, color: ORANGE, label: "mA", value: String::new() }],
        ));
        st.set_level_chart(chart(
            "Battery level",
            or_dash(p.percent, |v| format!("{v:.0}%")),
            "last 2 h · also while the screen is off",
            0.0,
            100.0,
            |v| format!("{v:.0}%"),
            vec![Line { ring: &self.long.level, color: GREEN, label: "level", value: String::new() }],
        ));
        let (lo, hi) = signed_scale(&self.long.current);
        let off_avg = {
            let v: Vec<f32> = self.long.current.v.iter().copied().collect();
            if v.is_empty() { None } else { Some(v.iter().sum::<f32>() / v.len() as f32) }
        };
        st.set_current_long_chart(chart(
            "Average current, 30 s steps",
            or_dash(off_avg, |a| format!("avg {a:.0} mA")),
            "last 2 h · includes screen-off time",
            lo,
            hi,
            |v| format!("{v:.0}"),
            vec![Line { ring: &self.long.current, color: ORANGE, label: "mA", value: String::new() }],
        ));
        st.set_battery_facts(model(vec![
            stat("Status", p.status.clone()),
            stat("Level", or_dash(p.percent, |v| format!("{v:.0}%"))),
            stat("Current", or_dash(cur, |c| format!("{c:.0} mA"))),
            stat("Power", or_dash(self.power_w(), |w| format!("{w:.2} W"))),
            stat("Voltage", or_dash(p.voltage, |v| format!("{v:.3} V"))),
            stat("Open-circuit voltage", or_dash(p.ocv, |v| format!("{v:.3} V"))),
            stat("Temperature", or_dash(p.temp, |t| format!("{t:.1} °C"))),
            stat("Technology", p.technology.clone()),
            stat("Health", if p.health.is_empty() { "—".into() } else { p.health.clone() }),
            stat("Capacity (design)", format!("{PACK_MAH:.0} mAh")),
            stat("Charger", or_dash(p.charger_online, |o| if o { "connected".into() } else { "not connected".into() })),
            stat("Charger type", p.charger_kind.clone()),
            stat("Input current limit", or_dash(p.input_limit_ma, |v| format!("{v:.0} mA"))),
            stat("Charge current", or_dash(p.charge_ma, |v| format!("{v:.0} mA"))),
            stat("Charge voltage", or_dash(p.charge_v, |v| format!("{v:.2} V"))),
            stat("Screen brightness", or_dash(p.backlight, pct)),
        ]));
    }

    fn show_network(&self, st: &StatsState) {
        let r = &self.rates;
        let s = &self.short;
        let hi = scale(&[&s.rx, &s.tx], 10_240.0);
        st.set_net_chart(chart(
            &format!("Traffic ({})", self.src.net_if.as_deref().unwrap_or("?")),
            format!("↓ {}  ↑ {}", rate(r.rx), rate(r.tx)),
            "last 2 min",
            0.0,
            hi,
            |v| bytes(v as f64),
            vec![
                Line { ring: &s.rx, color: CYAN, label: "download", value: rate(r.rx) },
                Line { ring: &s.tx, color: PINK, label: "upload", value: rate(r.tx) },
            ],
        ));
        let w = self.wifi.lock().unwrap().info.clone();
        st.set_signal_chart(chart(
            "Wi-Fi signal",
            or_dash(w.signal, |v| format!("{v}%")),
            "every 10 s while this page is open",
            0.0,
            100.0,
            |v| format!("{v:.0}%"),
            vec![Line { ring: &self.signal, color: GREEN, label: "signal", value: String::new() }],
        ));
        let n = &self.last.net;
        let iface = self.src.net_if.clone().unwrap_or_default();
        let or = |s: &str| if s.is_empty() { "—".to_string() } else { s.to_string() };
        st.set_net_facts(model(vec![
            stat("Network", or(&w.ssid)),
            stat("Signal", or_dash(w.signal, |v| format!("{v}%"))),
            stat("Frequency", or(&w.freq)),
            stat("Channel", or(&w.channel)),
            stat("Link rate", or(&w.rate)),
            stat("Security", or(&w.security)),
            stat("IP address", or(&w.ip)),
            stat("Gateway", or(&w.gateway)),
            stat("DNS", or(&w.dns)),
            stat("MAC", read(format!("/sys/class/net/{iface}/address")).unwrap_or_default()),
            stat("Received", format!("{} · {} pkts", bytes(n.rx_bytes as f64), n.rx_packets)),
            stat("Sent", format!("{} · {} pkts", bytes(n.tx_bytes as f64), n.tx_packets)),
            stat("Dropped (in / out)", format!("{} / {}", n.rx_dropped, n.tx_dropped)),
            stat("Errors (in / out)", format!("{} / {}", n.rx_errors, n.tx_errors)),
            stat("Interface", format!("{iface} · {}", read(format!("/sys/class/net/{iface}/operstate")).unwrap_or_default())),
            stat("Bluetooth", or(&w.bluetooth)),
        ]));
    }

    fn show_thermal(&self, st: &StatsState) {
        let meters = self
            .src
            .zones
            .iter()
            .zip(&self.temps)
            .map(|(z, t)| {
                let trip = z.trip.unwrap_or(100.0);
                let f = t.map(|t| t / trip).unwrap_or(0.0);
                let now = or_dash(*t, |t| format!("{t:.1} °C"));
                Meter {
                    label: z.name.clone().into(),
                    value: f,
                    text: match z.trip {
                        Some(trip) => format!("{now}  /  trip {trip:.0} °C"),
                        None => format!("{now}  ·  no trip point"),
                    }
                    .into(),
                    color: rgb(if f > 0.8 { RED } else if f > 0.6 { ORANGE } else { GREEN }),
                }
            })
            .collect();
        st.set_temps(model(meters));
        fn lines<'a>(rings: &'a [Ring], zones: &'a [Zone]) -> Vec<Line<'a>> {
            rings
                .iter()
                .zip(zones)
                .enumerate()
                .map(|(i, (r, z))| Line {
                    ring: r,
                    color: ZONE_COLORS[i % ZONE_COLORS.len()],
                    label: z.name.as_str(),
                    value: or_dash(r.last(), |t| format!("{t:.1}°")),
                })
                .collect()
        }
        let hottest = self.temps.iter().flatten().copied().fold(f32::MIN, f32::max);
        let (lo, hi) = temp_scale(&self.short.temps);
        st.set_temp_chart(chart(
            "Temperatures",
            if hottest > f32::MIN { format!("max {hottest:.1} °C") } else { "—".into() },
            "last 2 min",
            lo,
            hi,
            |v| format!("{v:.0}°"),
            lines(&self.short.temps, &self.src.zones),
        ));
        let (lo, hi) = temp_scale(&self.long.temps);
        st.set_temp_long_chart(chart(
            "Temperatures, 30 s samples",
            String::new(),
            "last 2 h · also while the screen is off",
            lo,
            hi,
            |v| format!("{v:.0}°"),
            lines(&self.long.temps, &self.src.zones),
        ));
    }

    fn show_processes(&self, st: &StatsState) {
        let by_mem = st.get_procs_by_mem();
        let mut v: Vec<&(Proc, f32)> = self.procs.iter().collect();
        if by_mem {
            v.sort_by(|a, b| b.0.rss_kb.cmp(&a.0.rss_kb));
        } else {
            v.sort_by(|a, b| b.1.total_cmp(&a.1).then(b.0.rss_kb.cmp(&a.0.rss_kb)));
        }
        let measuring = self.proc_prev.is_empty() || self.procs.iter().all(|p| p.1 == 0.0);
        let rows = v
            .into_iter()
            .take(14)
            .map(|(p, cpu)| ProcRow {
                pid: p.pid,
                name: p.name.clone().into(),
                state: p.state.to_string().into(),
                cpu: *cpu,
                cpu_text: format!("{:.0}%", cpu * 100.0).into(),
                mem_text: if p.rss_kb > 0 { kib(p.rss_kb) } else { "—".into() }.into(),
                threads: p.threads as i32,
            })
            .collect();
        st.set_procs(model(rows));
        let threads: u32 = self.procs.iter().map(|p| p.0.threads).sum();
        st.set_procs_summary(
            format!(
                "{} processes · {} threads · {} running{}",
                self.procs.len(),
                threads,
                self.load.running,
                if measuring { " · measuring CPU…" } else { " · CPU 100% = one core" }
            )
            .into(),
        );
    }

    fn show_device(&self, st: &StatsState) {
        let d = &self.device;
        let now = unsafe { libc::time(std::ptr::null_mut()) } as i64;
        let boot = now - self.load.uptime as i64;
        let root = self.filesystems.iter().find(|f| f.mount == "/");
        let name = |p: &Option<std::path::PathBuf>| {
            p.as_ref().and_then(|p| p.file_name()).map(|n| n.to_string_lossy().into_owned()).unwrap_or_else(|| "—".into())
        };
        st.set_device_facts(model(vec![
            stat("Model", d.model.clone()),
            stat("Hostname", d.hostname.clone()),
            stat("Operating system", d.os.clone()),
            stat("Kernel", d.kernel.clone()),
            stat("Kernel build", d.kernel_build.clone()),
            stat("CPU", d.cpu.clone()),
            stat("Memory", kib(self.mem.total)),
            stat("Storage", or_dash(root, |f| format!("{} ({} free)", bytes(f.total as f64), bytes(f.avail as f64)))),
            stat("Display", d.display.clone()),
            stat("Battery / charger", format!("{} / {}", name(&self.src.battery), name(&self.src.charger))),
            stat("Thermal zones", self.src.zones.iter().map(|z| z.name.as_str()).collect::<Vec<_>>().join(", ")),
            stat("Booted", local_time(boot, "%a %-d %b, %H:%M")),
            stat("Uptime", dur(self.load.uptime)),
        ]));
        let (ticks, threads) = self_cpu();
        st.set_app_facts(model(vec![
            stat("Version", env!("CARGO_PKG_VERSION")),
            stat("PID", std::process::id().to_string()),
            stat("Memory (RSS)", kib(self_rss())),
            stat("Threads", threads.to_string()),
            stat("CPU time used", dur((ticks / clock_ticks()) as f64)),
            stat("Running for", dur(self.started.elapsed().as_secs_f64())),
        ]));
    }
}

fn self_rss() -> u64 {
    read("/proc/self/status")
        .unwrap_or_default()
        .lines()
        .find_map(|l| l.strip_prefix("VmRSS:").and_then(|v| v.split_whitespace().next()?.parse().ok()))
        .unwrap_or(0)
}

/// (utime + stime ticks, threads) of this process.
fn self_cpu() -> (f32, u32) {
    let s = read("/proc/self/stat").unwrap_or_default();
    let f: Vec<&str> = s.rsplit_once(')').map(|(_, r)| r.split_whitespace().collect()).unwrap_or_default();
    let n = |i: usize| f.get(i).and_then(|v| v.parse::<u64>().ok()).unwrap_or(0);
    ((n(11) + n(12)) as f32, n(17) as u32)
}

// ---------------------------------------------------------------- wiring

pub struct Handle {
    stats: Rc<RefCell<Stats>>,
    ui: slint::Weak<AppWindow>,
    _fast: Rc<Timer>,
    _slow: Timer,
}

impl Handle {
    /// The page is about to be shown: fill it at once instead of after the next tick.
    pub fn opened(&self) {
        if let Some(ui) = self.ui.upgrade() {
            self.stats.borrow().show(&ui);
        }
    }
}

pub fn init(ui: &AppWindow, screen: &Rc<ScreenPower>) -> Handle {
    let stats = Rc::new(RefCell::new(Stats::new()));

    let tick = {
        let (stats, weak) = (stats.clone(), ui.as_weak());
        move || {
            let Some(ui) = weak.upgrade() else { return };
            let visible = ui.global::<AppState>().get_current() == "stats";
            let section = ui.global::<StatsState>().get_section();
            let mut s = stats.borrow_mut();
            s.fast(visible.then_some(section.as_str()));
            if visible {
                s.show(&ui);
            }
        }
    };
    let fast = Rc::new(Timer::default());
    fast.start(TimerMode::Repeated, FAST, tick.clone());
    {
        let (fast, stats) = (fast.clone(), stats.clone());
        screen.on_change(move |on| {
            if on {
                stats.borrow_mut().resume();
                fast.start(TimerMode::Repeated, FAST, tick.clone());
            } else {
                fast.stop();
            }
        });
    }

    let slow = Timer::default();
    {
        let (stats, weak) = (stats.clone(), ui.as_weak());
        slow.start(TimerMode::Repeated, SLOW, move || {
            stats.borrow_mut().slow();
            if let Some(ui) = weak.upgrade() {
                if ui.global::<AppState>().get_current() == "stats" {
                    stats.borrow().show(&ui);
                }
            }
        });
    }

    let st = ui.global::<StatsState>();
    {
        let (stats, weak) = (stats.clone(), ui.as_weak());
        st.on_select(move |id| {
            let Some(ui) = weak.upgrade() else { return };
            ui.global::<StatsState>().set_section(id.clone());
            let mut s = stats.borrow_mut();
            // Sections that sample extra data get a first reading right away.
            match id.as_str() {
                "processes" => s.sample_procs(),
                "memory" | "device" => s.filesystems = filesystems(),
                "overview" | "network" => s.refresh_wifi(),
                _ => {}
            }
            s.show(&ui);
        });
    }
    {
        let (stats, weak) = (stats.clone(), ui.as_weak());
        st.on_sort_procs(move |by_mem| {
            let Some(ui) = weak.upgrade() else { return };
            ui.global::<StatsState>().set_procs_by_mem(by_mem);
            stats.borrow().show(&ui);
        });
    }

    Handle { stats, ui: ui.as_weak(), _fast: fast, _slow: slow }
}
