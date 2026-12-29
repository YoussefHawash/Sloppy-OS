//! The two pictures: the globe with satellites, and the night sky. Runs on its own thread:
//! it reads `View`, paints, hands the frame to the UI thread and waits for the next change.

use super::paint::{Canvas, Rgb, blend};
use super::sky::{self, BODIES, Body, EARTH, ISS, Place, Sat, Shared, TIANGONG, V3, az_alt, dot, vec};
use slint::{Rgb8Pixel, SharedPixelBuffer};
use std::sync::{Arc, Condvar, LazyLock, Mutex};
use std::time::{Duration, Instant};

/// Size of the picture in logical pixels (ui/space.slint) and physical pixels per logical one.
pub const W: f64 = 640.0;
pub const H: f64 = 510.0;
const PX: f64 = crate::SCALE as f64;
const PW: usize = (W * PX) as usize;
const PH: usize = (H * PX) as usize;

// Matches Theme in ui/theme.slint.
const BG: Rgb = [0x07, 0x09, 0x0c];
const ACCENT: Rgb = [0x22, 0xd3, 0xee];
const WARN: Rgb = [0xf5, 0xb9, 0x42];

#[derive(Clone, PartialEq, Debug)]
pub enum Pick {
    Sat(u64),
    Star(usize),
    Body(Body),
}

#[derive(Clone)]
pub struct View {
    /// On screen; nothing is drawn otherwise.
    pub active: bool,
    pub sky: bool,
    // Globe: the point facing you, and how many Earth radii reach from the centre to the edge.
    pub lon: f64,
    pub lat: f64,
    pub zoom: f64,
    pub zoom_to: f64,
    pub sats: Arc<Vec<Sat>>,
    pub chosen: Option<u64>,
    /// The globe's clock: `base` at `wall`, running `rate` times as fast as real time.
    pub rate: f64,
    pub base: f64,
    pub wall: Instant,
    // Sky: where you look, the field of view, and seconds from now.
    pub az: f64,
    pub alt: f64,
    pub fov: f64,
    pub aim: Option<(f64, f64)>,
    pub fov_to: f64,
    pub offset: f64,
    pub bright: Arc<Vec<Shared>>,
    pub pick: Option<Pick>,
}

impl View {
    pub fn time(&self) -> f64 {
        if self.rate == 1.0 { sky::now() } else { self.base + self.wall.elapsed().as_secs_f64() * self.rate }
    }
    pub fn set_rate(&mut self, rate: f64) {
        self.base = if rate == 1.0 { sky::now() } else { self.time() };
        self.wall = Instant::now();
        self.rate = rate;
    }
    /// One step towards where the view is heading. False once it is there.
    fn ease(&mut self) -> bool {
        let mut moving = false;
        for (v, to) in [(&mut self.zoom, self.zoom_to), (&mut self.fov, self.fov_to)] {
            if (*v / to - 1.0).abs() > 0.004 {
                *v += (to - *v) * 0.25;
                moving = true;
            } else {
                *v = to;
            }
        }
        if let Some((az, alt)) = self.aim {
            let turn = (az - self.az + 540.0).rem_euclid(360.0) - 180.0;
            if turn.abs() + (alt - self.alt).abs() > 0.3 {
                self.az = (self.az + turn * 0.25).rem_euclid(360.0);
                self.alt += (alt - self.alt) * 0.25;
                moving = true;
            } else {
                (self.az, self.alt, self.aim) = (az, alt, None);
            }
        }
        moving
    }
}

pub struct Label {
    pub x: f32,
    pub y: f32,
    pub text: String,
    pub color: Rgb,
    pub strong: bool,
    pub centre: bool,
}

/// Something that can be tapped, in logical pixels.
pub struct Spot {
    pub x: f64,
    pub y: f64,
    pub what: Pick,
}

pub struct Frame {
    pub picture: SharedPixelBuffer<Rgb8Pixel>,
    pub labels: Vec<Label>,
    pub time: f64,
    pub sky: bool,
    /// The chosen satellite: rows of name and value.
    pub facts: Option<Vec<(&'static str, String)>>,
    /// What was tapped in the sky: name and description.
    pub what: Option<(String, String)>,
}

struct State {
    view: View,
    changed: bool,
    /// The UI thread has taken the last frame.
    taken: bool,
}

pub struct Scene {
    state: Mutex<State>,
    wake: Condvar,
    spots: Mutex<Vec<Spot>>,
    pub place: Place,
    place_name: String,
}

impl Scene {
    pub fn new(place: Place, place_name: String) -> Arc<Self> {
        let view = View {
            active: false,
            sky: false,
            lon: place.lon,
            lat: 22.0,
            zoom: 1.3,
            zoom_to: 1.3,
            sats: Default::default(),
            chosen: None,
            rate: 1.0,
            base: 0.0,
            wall: Instant::now(),
            az: if place.lat >= 0.0 { 180.0 } else { 0.0 },
            alt: 24.0,
            fov: 95.0,
            aim: None,
            fov_to: 95.0,
            offset: 0.0,
            bright: Default::default(),
            pick: None,
        };
        Arc::new(Self { state: Mutex::new(State { view, changed: true, taken: true }), wake: Condvar::new(), spots: Mutex::default(), place, place_name })
    }

    /// Change the view and draw it again.
    pub fn change<R>(&self, f: impl FnOnce(&mut View) -> R) -> R {
        let mut s = self.state.lock().unwrap();
        let r = f(&mut s.view);
        s.changed = true;
        self.wake.notify_all();
        r
    }
    pub fn read<R>(&self, f: impl FnOnce(&View) -> R) -> R {
        f(&self.state.lock().unwrap().view)
    }
    pub fn taken(&self) {
        self.state.lock().unwrap().taken = true;
        self.wake.notify_all();
    }
    /// What is under a tap, if anything is near.
    pub fn at(&self, x: f64, y: f64) -> Option<Pick> {
        let spots = self.spots.lock().unwrap();
        // Bodies win a tie: they are the biggest.
        let far = |s: &Spot| (s.x - x).hypot(s.y - y) - if matches!(s.what, Pick::Body(_)) { 8.0 } else { 0.0 };
        spots.iter().filter(|s| far(s) < 24.0).min_by(|a, b| far(a).total_cmp(&far(b))).map(|s| s.what.clone())
    }

    /// Draws until the program ends.
    pub fn run(&self, show: impl Fn(Frame)) {
        let mut globe = Globe::default();
        let mut last = Instant::now();
        let mut pause = Duration::ZERO;
        loop {
            let (view, moving) = {
                let mut s = self.state.lock().unwrap();
                loop {
                    let due = last + pause;
                    let left = due.saturating_duration_since(Instant::now());
                    if s.view.active && s.taken && (s.changed || left.is_zero()) {
                        break;
                    }
                    s = if s.view.active && s.taken { self.wake.wait_timeout(s, left).unwrap().0 } else { self.wake.wait(s).unwrap() };
                }
                (s.changed, s.taken) = (false, false);
                let moving = s.view.ease();
                (s.view.clone(), moving)
            };
            last = Instant::now();
            let (frame, spots) = if view.sky { self.sky(&view) } else { globe.draw(&view, self, moving) };
            *self.spots.lock().unwrap() = spots;
            pause = Duration::from_millis(match () {
                _ if moving => 0,
                _ if view.sky => 1000,
                _ if view.rate > 1.0 => 66,
                _ => 500,
            });
            show(frame);
        }
    }
}

fn px(v: f64) -> f32 {
    (v * PX) as f32
}
pub fn thousands(v: f64) -> String {
    let s = format!("{}", v.abs().round() as u64);
    let mut out = String::new();
    for (i, c) in s.chars().enumerate() {
        if i > 0 && (s.len() - i) % 3 == 0 {
            out.push(',');
        }
        out.push(c);
    }
    out
}

// ---------------------------------------------------------------- globe

static LAND: LazyLock<Vec<V3>> = LazyLock::new(|| {
    let n = |b: &[u8]| i16::from_le_bytes([b[0], b[1]]) as f64 / 10.0;
    include_bytes!("../../../assets/space/land.bin").chunks_exact(4).map(|b| vec(n(b), n(&b[2..]))).collect()
});

#[derive(Default)]
struct Globe {
    /// The Earth's disc and glow for one radius.
    back: Vec<Rgb8Pixel>,
    back_for: f64,
    /// Ground positions in Earth radii at `at`, for the satellites in `of`.
    places: Vec<Option<V3>>,
    of: Option<Arc<Vec<Sat>>>,
    at: f64,
    path: Vec<V3>,
    path_for: (Option<u64>, f64),
}

const CENTRE: (f64, f64) = (W / 2.0, H * 0.475);

impl Globe {
    fn backdrop(&mut self, r: f64) {
        if self.back_for == r && !self.back.is_empty() {
            return;
        }
        self.back_for = r;
        self.back.resize(PW * PH, Rgb8Pixel::default());
        let (cx, cy, r) = (px(CENTRE.0), px(CENTRE.1), px(r));
        let halo = (r * 0.09).max(4.0);
        for (j, row) in self.back.chunks_exact_mut(PW).enumerate() {
            let dy = j as f32 + 0.5 - cy;
            for (i, p) in row.iter_mut().enumerate() {
                let d = (i as f32 + 0.5 - cx).hypot(dy);
                let out = d - r;
                let space = blend(BG, ACCENT, if out < halo { 0.20 * (1.0 - out.max(0.0) / halo).powi(2) } else { 0.0 });
                let c = if out > 0.5 {
                    space
                } else {
                    let edge = (d / r).powi(6);
                    let sea = blend([0x0b, 0x12, 0x1b], [0x16, 0x46, 0x58], edge);
                    blend(sea, space, out + 0.5)
                };
                *p = Rgb8Pixel { r: c[0], g: c[1], b: c[2] };
            }
        }
    }

    fn draw(&mut self, v: &View, scene: &Scene, moving: bool) -> (Frame, Vec<Spot>) {
        let t = v.time();
        // While zooming, whole pixels save repainting the backdrop for nothing.
        let r = (H / 2.0 / v.zoom * PX).round() / PX;
        self.backdrop(r);
        let mut c = Canvas::from(&self.back, PW, PH);
        let (mut labels, mut spots) = (Vec::new(), Vec::new());

        let (front, up) = (vec(v.lon, v.lat), vec(v.lon, v.lat + 90.0));
        let right = vec(v.lon + 90.0, 0.0);
        // (right, up, towards you) in Earth radii
        let cam = |p: V3| [dot(p, right), dot(p, up), dot(p, front)];
        let at = |p: V3| (CENTRE.0 + p[0] * r, CENTRE.1 - p[1] * r);
        let hidden = |p: V3| p[2] < 0.0 && p[0] * p[0] + p[1] * p[1] < 1.0;

        let sun = sky::to_ground(sky::sun(t), t);
        let size = r / 185.0;
        for &p in LAND.iter() {
            let q = cam(p);
            if q[2] < 0.03 {
                continue;
            }
            let day = ((dot(p, sun) + 0.1) / 0.2).clamp(0.0, 1.0) as f32;
            let (x, y) = at(q);
            c.dot(px(x), px(y), px(size * (0.45 + 0.55 * q[2])).max(0.5), blend([0x38, 0x48, 0x58], [0xc2, 0xd6, 0xe2], day), 1.0);
        }
        let here = cam(vec(scene.place.lon, scene.place.lat));
        if here[2] > 0.0 {
            let (x, y) = at(here);
            c.ring(px(x), px(y), px(4.5), px(1.5), WARN, 1.0);
            if r > 100.0 {
                labels.push(Label { x: x as f32 + 9.0, y: y as f32, text: scene.place_name.clone(), color: WARN, strong: false, centre: false });
            }
        }

        // Real time: satellites move less than a pixel between these.
        let fresh = if v.sats.len() > 2000 { 1.5 } else { 0.4 };
        let same = self.of.as_ref().is_some_and(|o| Arc::ptr_eq(o, &v.sats));
        if !same || (t - self.at).abs() > if v.rate == 1.0 && !moving { fresh } else if v.rate == 1.0 { 3.0 } else { 0.0 } {
            self.places = v.sats.iter().map(|s| Some(sky::to_ground(s.at(t)?.0, t).map(|x| x / EARTH))).collect();
            (self.of, self.at) = (Some(v.sats.clone()), t);
        }

        let chosen = v.chosen.and_then(|id| v.sats.iter().find(|s| s.id == id));
        if let Some(s) = chosen {
            let old = (t - self.path_for.1).abs() > if v.rate == 1.0 { 5.0 } else { 30.0 };
            if self.path_for.0 != Some(s.id) || old {
                self.path_for = (Some(s.id), t);
                // One orbit around where it is now, frozen in space.
                let at = |i: i32| s.at(t + i as f64 / 180.0 * s.period * 30.0);
                self.path = (-180..=180).filter_map(|i| Some(sky::to_ground(at(i)?.0, t).map(|x| x / EARTH))).collect();
            }
            for w in self.path.windows(2) {
                let (a, b) = (cam(w[0]), cam(w[1]));
                let alpha = if hidden(a) || hidden(b) { 0.12 } else if a[2] < 0.0 { 0.35 } else { 0.8 };
                let ((ax, ay), (bx, by)) = (at(a), at(b));
                c.line((px(ax), px(ay)), (px(bx), px(by)), px(0.8), ACCENT, alpha);
            }
        }
        let size = match v.sats.len() {
            0..60 => 3.2,
            60..1000 => 2.4,
            _ => 1.2,
        };
        for (s, p) in v.sats.iter().zip(&self.places) {
            let Some(q) = p.map(cam) else { continue };
            let on = v.chosen == Some(s.id);
            if hidden(q) && !on {
                continue;
            }
            let (x, y) = at(q);
            if !(-10.0..W + 10.0).contains(&x) || !(-10.0..H + 10.0).contains(&y) {
                continue;
            }
            let alpha = if hidden(q) { 0.25 } else if q[2] < 0.0 { 0.45 } else { 1.0 };
            c.dot(px(x), px(y), px(if on { 4.2 } else { size }), if on { [0xff; 3] } else { ACCENT }, alpha);
            if on {
                c.ring(px(x), px(y), px(9.0), px(1.5), ACCENT, alpha);
            }
            spots.push(Spot { x, y, what: Pick::Sat(s.id) });
        }

        let facts = chosen.and_then(|s| {
            let (p, speed) = s.at(t)?;
            let (lat, lon, height) = sky::geodetic(sky::to_ground(p, t));
            let side = |v: f64, a: &str, b: &str| format!("{:.1}° {}", v.abs(), if v < 0.0 { b } else { a });
            Some(vec![
                ("Over", format!("{}, {}", side(lat, "N", "S"), side(lon, "E", "W"))),
                ("Height", format!("{} km", thousands(height))),
                ("Speed", format!("{} km/h", thousands(sky::norm(speed) * 3600.0))),
                ("One orbit", if s.period < 180.0 { format!("{:.0} min", s.period) } else { format!("{:.1} hours", s.period / 60.0) }),
                ("Launched", s.launched.clone()),
                ("In sunlight", if sky::sunlit(p, sky::sun(t)) { "Yes" } else { "No" }.into()),
            ])
        });
        (Frame { picture: c.done(), labels, time: t, sky: false, facts, what: None }, spots)
    }
}

// ---------------------------------------------------------------- night sky

struct Star {
    dir: V3,
    mag: f64,
    color: Rgb,
    name: String,
}
struct Stars {
    stars: Vec<Star>,
    /// Name, where to write it, and 1 (big) to 3 (small).
    constellations: Vec<(String, V3, u8)>,
    lines: Vec<Vec<V3>>,
}

static STARS: LazyLock<Stars> = LazyLock::new(|| {
    #[derive(serde::Deserialize)]
    struct File {
        stars: Vec<(f64, f64, f64, f64, String)>,
        constellations: Vec<(String, u8, f64, f64)>,
        lines: Vec<Vec<(f64, f64)>>,
    }
    let f: File = serde_json::from_str(include_str!("../../../assets/space/sky.json")).expect("sky.json");
    let t = sky::now();
    let dir = |ra: f64, de: f64| sky::precess(vec(ra, de), t);
    let color = |bv: f64| match bv {
        _ if bv < 0.0 => [0xb4, 0xcb, 0xff],
        _ if bv < 0.3 => [0xdb, 0xe6, 0xff],
        _ if bv < 0.6 => [0xff, 0xfa, 0xf0],
        _ if bv < 1.1 => [0xff, 0xe6, 0xc0],
        _ => [0xff, 0xc7, 0x9a],
    };
    Stars {
        stars: f.stars.into_iter().map(|(ra, de, mag, bv, name)| Star { dir: dir(ra, de), mag, color: color(bv), name }).collect(),
        constellations: f.constellations.into_iter().map(|(name, rank, ra, de)| (name, dir(ra, de), rank)).collect(),
        lines: f
            .lines
            .into_iter()
            .map(|l| {
                // Long lines are cut up so that they curve with the sky.
                let mut out: Vec<V3> = Vec::new();
                for (ra, de) in l {
                    let b = dir(ra, de);
                    if let Some(&a) = out.last() {
                        let n = (dot(a, b).min(1.0).acos().to_degrees() / 6.0).ceil().max(1.0) as i32;
                        for k in 1..n {
                            let f = k as f64 / n as f64;
                            out.push(sky::unit([0, 1, 2].map(|i| a[i] + (b[i] - a[i]) * f)));
                        }
                    }
                    out.push(b);
                }
                out
            })
            .collect(),
    }
});

fn body_look(b: Body) -> (Rgb, f64) {
    match b {
        Body::Sun => ([0xff, 0xd7, 0x6a], 13.0),
        Body::Moon => ([0xe9, 0xed, 0xf2], 13.0),
        Body::Venus => ([0xff, 0xf3, 0xd1], 5.5),
        Body::Jupiter => ([0xf3, 0xdc, 0xb7], 5.0),
        Body::Mars => ([0xff, 0x94, 0x66], 4.0),
        Body::Saturn => ([0xec, 0xd9, 0xa4], 4.0),
        Body::Mercury => ([0xd9, 0xd3, 0xc9], 3.4),
    }
}

/// Stereographic view of the dome: circles stay circles.
struct Dome {
    front: V3,
    right: V3,
    up: V3,
    scale: f64,
}

impl Dome {
    fn new(v: &View) -> Self {
        let front = sky::from_az_alt(v.az, v.alt);
        let right = sky::from_az_alt(v.az + 90.0, 0.0);
        let up = sky::from_az_alt(v.az, v.alt + 90.0);
        Self { front, right, up, scale: W.min(H * 1.5) / 2.0 / (2.0 * (v.fov.to_radians() / 4.0).tan()) }
    }
    fn at(&self, p: V3) -> Option<(f64, f64)> {
        let f = dot(p, self.front);
        let k = 2.0 / (1.0 + f) * self.scale;
        (f > -0.55).then(|| (W / 2.0 + dot(p, self.right) * k, H / 2.0 - dot(p, self.up) * k))
    }
    /// Half the width of the sky in the row `y`: beyond that is ground.
    fn sky_width(&self, y: f64) -> Option<f64> {
        let v = (H / 2.0 - y) / self.scale;
        let b = 4.0 - v * v + 4.0 * v * self.up[2] / self.front[2].max(1e-3);
        (b > 0.0).then(|| b.sqrt() * self.scale)
    }
}

fn inside((x, y): (f64, f64), by: f64) -> bool {
    (-by..W + by).contains(&x) && (-by..H + by).contains(&y)
}

impl Scene {
    fn sky(&self, v: &View) -> (Frame, Vec<Spot>) {
        let t = sky::now() + v.offset;
        let h = self.place.view(t);
        let dome = Dome::new(v);
        let (mut labels, mut spots) = (Vec::new(), Vec::new());
        let sun = Body::Sun.look(t, &h);
        let day = ((az_alt(sun).1 + 14.0) / 16.0).clamp(0.0, 1.0) as f32;
        let (top, low) = (blend([6, 9, 18], [24, 43, 78], day), blend([12, 18, 32], [42, 70, 104], day));
        let ground = Rgb8Pixel { r: 0x0a, g: 0x0d, b: 0x10 };

        let mut c = Canvas::new(PW, PH);
        for (j, row) in c.rows().enumerate() {
            let s = blend(top, low, j as f32 / PH as f32);
            let width = dome.sky_width((j as f64 + 0.5) / PX).map_or(0, |w| (w * PX).min(PW as f64) as usize);
            let (a, b) = ((PW / 2).saturating_sub(width), (PW / 2 + width).min(PW));
            row[..a].fill(ground);
            row[a..b].fill(Rgb8Pixel { r: s[0], g: s[1], b: s[2] });
            row[b..].fill(ground);
        }
        let mut before = None;
        for a in 0..=72 {
            let p = dome.at(sky::from_az_alt(v.az - 180.0 + a as f64 * 5.0, 0.0));
            if let (Some((ax, ay)), Some((bx, by))) = (before, p)
                && (inside((ax, ay), 200.0) || inside((bx, by), 200.0))
            {
                c.line((px(ax), px(ay)), (px(bx), px(by)), px(1.2), [0x3d, 0x5c, 0x72], 0.9);
            }
            before = p;
        }

        for l in &STARS.lines {
            let mut before: Option<(f64, f64)> = None;
            for &p in l {
                let d = h.dir(p);
                let p = if d[2] > -0.02 { dome.at(d) } else { None };
                if let (Some(a), Some(b)) = (before, p)
                    && (inside(a, 100.0) || inside(b, 100.0))
                {
                    c.line((px(a.0), px(a.1)), (px(b.0), px(b.1)), px(0.8), [0x5f, 0x86, 0xad], 0.42);
                }
                before = p;
            }
        }
        let closer = 95.0 / v.fov;
        let faint = 4.6 + closer.log2() * 1.4 + 0.6;
        // Daylight hides the stars; keep the brighter ones as a hint of where they are.
        let faint = faint - day as f64 * 2.5;
        for (i, s) in STARS.stars.iter().enumerate() {
            if s.mag > faint {
                break; // sorted by brightness
            }
            let d = h.dir(s.dir);
            let Some((x, y)) = (if d[2] > 0.0 { dome.at(d) } else { None }).filter(|p| inside(*p, 10.0)) else { continue };
            let r = ((3.1 - s.mag * 0.48) * closer.sqrt() * 0.75).max(0.6);
            c.dot(px(x), px(y), px(r), s.color, (1.15 - s.mag * 0.12).min(1.0) as f32 * (1.0 - day * 0.6));
            if !s.name.is_empty() {
                if s.mag < 1.4 + (closer - 1.0) * 1.6 {
                    labels.push(Label { x: (x + r + 6.0) as f32, y: y as f32, text: s.name.clone(), color: [0xaa, 0xb8, 0xc8], strong: false, centre: false });
                }
                spots.push(Spot { x, y, what: Pick::Star(i) });
            }
        }
        for (name, p, rank) in &STARS.constellations {
            if *rank > if v.fov > 80.0 { 1 } else if v.fov > 45.0 { 2 } else { 3 } {
                continue;
            }
            let d = h.dir(*p);
            if let Some((x, y)) = (if d[2] > 0.05 { dome.at(d) } else { None }).filter(|p| inside(*p, -20.0)) {
                labels.push(Label { x: x as f32, y: y as f32, text: name.clone(), color: [0x6d, 0x92, 0xb8], strong: false, centre: true });
            }
        }

        for b in BODIES.into_iter().rev() {
            let d = b.look(t, &h);
            let d = sky::unit(d);
            let Some((x, y)) = (if d[2] > -0.01 { dome.at(d) } else { None }).filter(|p| inside(*p, 40.0)) else { continue };
            let (color, r) = body_look(b);
            if b == Body::Moon {
                // Its lit side faces the Sun.
                let s = dome.at(sky::unit([0, 1, 2].map(|i| d[i] + sky::unit(sun)[i] * 0.02))).unwrap_or((x + 1.0, y));
                c.moon(px(x), px(y), px(r), (s.1 - y).atan2(s.0 - x) as f32, sky::moon_phase(t, &h) as f32, color, [0x2b, 0x34, 0x42]);
            } else {
                c.glow(px(x), px(y), px(r * 3.4), color, 0.55);
                c.dot(px(x), px(y), px(r), color, 1.0);
            }
            labels.push(Label { x: (x + r + 7.0) as f32, y: y as f32, text: b.name().into(), color: [0xf3, 0xe6, 0xc4], strong: true, centre: false });
            spots.push(Spot { x, y, what: Pick::Body(b) });
        }

        let lit = sky::sun(t);
        for s in v.bright.iter().map(Shared::sat) {
            let Some((p, _)) = s.at(t) else { continue };
            let d = sky::unit(h.pos(p));
            let Some((x, y)) = (if d[2] > 0.0 { dome.at(d) } else { None }).filter(|p| inside(*p, 10.0)) else { continue };
            let on = v.pick == Some(Pick::Sat(s.id));
            c.diamond(px(x), px(y), px(4.5), if sky::sunlit(p, lit) { ACCENT } else { [0x3f, 0x6d, 0x78] }, 1.0);
            if on || s.id == ISS || s.id == TIANGONG {
                labels.push(Label { x: x as f32 + if on { 23.0 } else { 10.0 }, y: y as f32, text: s.name.clone(), color: [0x7f, 0xe3, 0xf2], strong: false, centre: false });
            }
            spots.push(Spot { x, y, what: Pick::Sat(s.id) });
        }

        for (name, az) in [("North", 0.0), ("NE", 45.0), ("East", 90.0), ("SE", 135.0), ("South", 180.0), ("SW", 225.0), ("West", 270.0), ("NW", 315.0)] {
            if let Some((x, y)) = dome.at(sky::from_az_alt(az, -3.0)).filter(|p| inside(*p, 0.0)) {
                let main = name.len() > 2;
                labels.push(Label { x: x as f32, y: y as f32 + 4.0, text: name.into(), color: if main { [0xe6, 0xed, 0xf3] } else { [0x7d, 0x8b, 0x9a] }, strong: main, centre: true });
            }
        }

        let what = v.pick.as_ref().and_then(|pick| {
            if let Some(s) = spots.iter().find(|s| s.what == *pick) {
                c.ring(px(s.x), px(s.y), px(17.0), px(1.6), ACCENT, 1.0);
            }
            let (name, kind, d) = match pick {
                Pick::Star(i) => {
                    let s = &STARS.stars[*i];
                    (s.name.clone(), format!("Star, magnitude {:.1}", s.mag), h.dir(s.dir))
                }
                Pick::Body(b) => {
                    let kind = match b {
                        Body::Sun => "Our star".into(),
                        Body::Moon => format!("{:.0}% lit", (1.0 - sky::moon_phase(t, &h)) * 50.0),
                        _ => "Planet".into(),
                    };
                    (b.name().into(), kind, b.look(t, &h))
                }
                Pick::Sat(id) => {
                    let s = v.bright.iter().map(Shared::sat).find(|s| s.id == *id)?;
                    let p = s.at(t)?.0;
                    let d = h.pos(p);
                    let kind = format!("{} km away{}", thousands(sky::norm(d)), if sky::sunlit(p, lit) { "" } else { ", in Earth's shadow" });
                    (s.name.clone(), kind, d)
                }
            };
            let (az, alt) = az_alt(d);
            let place = if alt < 0.0 { "below the horizon".into() } else { format!("look {}, {alt:.0}° up", sky::compass(az)) };
            Some((name, format!("{kind} · {place}")))
        });
        (Frame { picture: c.done(), labels, time: t, sky: true, facts: None, what }, spots)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn both_pictures_draw_and_can_be_tapped() {
        let scene = Scene::new(Place::new(30.0444, 31.2357), "Cairo".into());
        let sats = Arc::new(vec![sky::tests::iss()]);
        scene.change(|v| {
            (v.sats, v.bright, v.chosen) = (sats.clone(), Arc::new(vec![Shared(sats, 0)]), Some(ISS));
            (v.zoom, v.zoom_to) = (3.0, 3.0);
        });
        let view = scene.read(View::clone);
        let (f, spots) = Globe::default().draw(&view, &scene, false);
        assert_eq!((f.picture.width() as usize, f.picture.height() as usize), (PW, PH));
        assert_eq!(f.facts.unwrap()[4].1, "1998");
        assert!(spots.iter().any(|s| s.what == Pick::Sat(ISS)));
        for alt in [3.0, 45.0, 89.0] {
            scene.change(|v| (v.alt, v.pick) = (alt, Some(Pick::Body(Body::Moon))));
            let (f, spots) = scene.sky(&scene.read(View::clone));
            assert!(f.what.unwrap().0 == "Moon" && !spots.is_empty());
        }
    }

    #[test]
    fn the_horizon_is_where_the_ground_starts() {
        let scene = Scene::new(Place::new(30.0, 31.0), String::new());
        for (alt, az) in [(5.0, 0.0), (34.0, 20.0), (60.0, 0.0)] {
            scene.change(|v| v.alt = alt);
            let v = scene.read(View::clone);
            let d = Dome::new(&v);
            let (x, y) = d.at(sky::from_az_alt(v.az + az, 0.0)).unwrap();
            assert!((d.sky_width(y).unwrap_or(0.0) - (x - W / 2.0).abs()).abs() < if az == 0.0 { 30.0 } else { 0.5 }, "{alt} {az} {x} {y}");
        }
    }

    #[test]
    fn numbers_are_grouped() {
        assert_eq!((thousands(417.6), thousands(27547.0), thousands(1234567.0)), ("418".into(), "27,547".into(), "1,234,567".into()));
    }
}
