//! Where things are: satellites (SGP4), the Sun, the Moon, planets and stars, as seen
//! from one place. Times are Unix seconds (f64), angles degrees unless noted.
//!
//! Frames: "equatorial" is the equator and equinox of the date, which is what SGP4 gives
//! (TEME) to well under a pixel. "ground" is fixed to the Earth. "horizon" is x north,
//! y west, z up at the observer.

use sgp4::chrono;

pub type V3 = [f64; 3];
pub const EARTH: f64 = 6371.0;
const DEG: f64 = std::f64::consts::PI / 180.0;

pub fn dot(a: V3, b: V3) -> f64 {
    a[0] * b[0] + a[1] * b[1] + a[2] * b[2]
}
pub fn norm(a: V3) -> f64 {
    dot(a, a).sqrt()
}
pub fn unit(a: V3) -> V3 {
    let n = norm(a);
    a.map(|x| x / n)
}
fn rot_z(v: V3, a: f64) -> V3 {
    let (s, c) = a.sin_cos();
    [c * v[0] + s * v[1], -s * v[0] + c * v[1], v[2]]
}
/// Unit vector from a longitude-like and a latitude-like angle.
pub fn vec(lon: f64, lat: f64) -> V3 {
    let ((sa, ca), (sb, cb)) = ((lon * DEG).sin_cos(), (lat * DEG).sin_cos());
    [cb * ca, cb * sa, sb]
}

fn days_j2000(t: f64) -> f64 {
    t / 86400.0 + 2440587.5 - 2451545.0
}
/// Greenwich sidereal angle, radians.
fn gmst(t: f64) -> f64 {
    let d = days_j2000(t);
    (280.46061837 + 360.98564736629 * d + 0.000387933 * (d / 36525.0).powi(2)).rem_euclid(360.0) * DEG
}
pub fn to_ground(v: V3, t: f64) -> V3 {
    rot_z(v, gmst(t))
}

// ---------------------------------------------------------------- observer

#[derive(Clone, Copy)]
pub struct Place {
    pub lat: f64,
    pub lon: f64,
    /// In the ground frame, km.
    pos: V3,
}

/// WGS84.
const A: f64 = 6378.137;
const F: f64 = 1.0 / 298.257223563;

impl Place {
    pub fn new(lat: f64, lon: f64) -> Self {
        let e2 = F * (2.0 - F);
        let (s, c) = (lat * DEG).sin_cos();
        let n = A / (1.0 - e2 * s * s).sqrt();
        let (sl, cl) = (lon * DEG).sin_cos();
        Self { lat, lon, pos: [n * c * cl, n * c * sl, n * (1.0 - e2) * s] }
    }
    pub fn view(&self, t: f64) -> Horizon {
        Horizon { turn: gmst(t) + self.lon * DEG, lat: (self.lat * DEG).sin_cos(), at: rot_z(self.pos, -gmst(t)) }
    }
}

/// Turns equatorial directions into horizon ones for one moment.
pub struct Horizon {
    turn: f64,
    lat: (f64, f64),
    at: V3,
}

impl Horizon {
    /// A direction, for things far away.
    pub fn dir(&self, v: V3) -> V3 {
        let ([x, y, z], (s, c)) = (rot_z(v, self.turn), self.lat);
        [z * c - x * s, -y, x * c + z * s]
    }
    /// A position in km from the Earth's centre; not normalised, its length is the distance.
    pub fn pos(&self, p: V3) -> V3 {
        self.dir([p[0] - self.at[0], p[1] - self.at[1], p[2] - self.at[2]])
    }
}

/// (azimuth, altitude) of a horizon vector.
pub fn az_alt(v: V3) -> (f64, f64) {
    ((-v[1]).atan2(v[0]).to_degrees().rem_euclid(360.0), (v[2] / norm(v)).asin().to_degrees())
}
pub fn from_az_alt(az: f64, alt: f64) -> V3 {
    vec(-az, alt)
}
pub fn compass(az: f64) -> &'static str {
    const N: [&str; 16] = ["N", "NNE", "NE", "ENE", "E", "ESE", "SE", "SSE", "S", "SSW", "SW", "WSW", "W", "WNW", "NW", "NNW"];
    N[(az.rem_euclid(360.0) / 22.5).round() as usize % 16]
}

/// (latitude, longitude, height in km) under a ground-frame position.
pub fn geodetic(p: V3) -> (f64, f64, f64) {
    let e2 = F * (2.0 - F);
    let r = p[0].hypot(p[1]);
    let mut lat = p[2].atan2(r);
    let mut c = 1.0;
    for _ in 0..6 {
        c = 1.0 / (1.0 - e2 * lat.sin().powi(2)).sqrt();
        lat = (p[2] + A * c * e2 * lat.sin()).atan2(r);
    }
    let height = if r > 1.0 { r / lat.cos() - A * c } else { p[2].abs() - A * (1.0 - F) };
    (lat / DEG, p[1].atan2(p[0]) / DEG, height)
}

// ---------------------------------------------------------------- satellites

pub struct Sat {
    pub id: u64,
    pub name: String,
    pub launched: String,
    /// Minutes for one orbit.
    pub period: f64,
    epoch: f64,
    orbit: sgp4::Constants,
}

/// One satellite out of a downloaded group.
pub struct Shared(pub std::sync::Arc<Vec<Sat>>, pub usize);
impl Shared {
    pub fn sat(&self) -> &Sat {
        &self.0[self.1]
    }
}

pub const ISS: u64 = 25544;
pub const TIANGONG: u64 = 48274;
const HUBBLE: u64 = 20580;

impl Sat {
    pub fn new(e: &sgp4::Elements) -> Option<Self> {
        let name = match e.norad_id {
            ISS => "International Space Station".into(),
            TIANGONG => "Tiangong space station".into(),
            HUBBLE => "Hubble Space Telescope".into(),
            _ => pretty(e.object_name.as_deref().unwrap_or("Unnamed")),
        };
        Some(Self {
            id: e.norad_id,
            name,
            launched: e.international_designator.as_deref().and_then(|d| d.get(..4)).unwrap_or("").into(),
            period: 1440.0 / e.mean_motion,
            epoch: e.datetime.and_utc().timestamp_micros() as f64 / 1e6,
            orbit: sgp4::Constants::from_elements(e).ok()?,
        })
    }
    /// Equatorial position (km) and velocity (km/s).
    pub fn at(&self, t: f64) -> Option<(V3, V3)> {
        let p = self.orbit.propagate(sgp4::MinutesSinceEpoch((t - self.epoch) / 60.0)).ok()?;
        p.position[0].is_finite().then_some((p.position, p.velocity))
    }
}

/// CelesTrak writes everything in capitals.
fn pretty(s: &str) -> String {
    const KEEP: &[&str] = &["NOAA", "GOES", "BIIR", "BIIRM", "BIIF", "BIII", "SAOCOM", "COSMO"];
    let s = s.replace(" R/B", " rocket body").replace(" DEB", " debris");
    let mut out = String::new();
    let word = |out: &mut String, w: &str| {
        if w.len() < 4 || KEEP.contains(&w) || w.chars().any(|c| !c.is_ascii_uppercase()) {
            out.push_str(w);
        } else {
            out.push_str(&w[..1]);
            out.push_str(&w[1..].to_lowercase());
        }
    };
    let mut from = 0;
    for (i, c) in s.char_indices() {
        if !c.is_ascii_alphanumeric() {
            word(&mut out, &s[from..i]);
            out.push(c);
            from = i + c.len_utf8();
        }
    }
    word(&mut out, &s[from..]);
    out
}

/// Whether sunlight reaches an equatorial position (km); `sun` is a unit vector.
pub fn sunlit(p: V3, sun: V3) -> bool {
    let d = dot(p, sun);
    d > 0.0 || norm([p[0] - d * sun[0], p[1] - d * sun[1], p[2] - d * sun[2]]) > EARTH
}

#[derive(Clone, Debug, Default)]
pub struct Pass {
    pub rise: f64,
    pub set: f64,
    /// Highest altitude, and the azimuth at the start.
    pub top: f64,
    pub az: f64,
    /// While it is in sunlight and the sky here is dark.
    pub seen: Option<Seen>,
}
#[derive(Clone, Copy, Debug, Default)]
pub struct Seen {
    pub from: f64,
    pub to: f64,
    pub az: f64,
    pub top: f64,
}

/// Passes higher than `min` degrees between two times. `go` is asked now and then whether
/// to carry on.
pub fn passes(s: &Sat, place: &Place, from: f64, to: f64, min: f64, go: &dyn Fn() -> bool) -> Vec<Pass> {
    let mut out = Vec::new();
    if s.period > 600.0 {
        return out; // too slow to have passes in the usual sense
    }
    let look = |t: f64| s.at(t).map(|(p, _)| (az_alt(place.view(t).pos(p)), p));
    let alt = |t: f64| look(t).map_or(-90.0, |l| l.0.1);
    let cross = |mut a: f64, mut b: f64, up: bool| {
        for _ in 0..12 {
            let m = (a + b) / 2.0;
            if (alt(m) > min) == up { b = m } else { a = m }
        }
        b
    };
    let step = (s.period * 0.6).min(60.0);
    let mut rise = (alt(from) > min).then_some(from);
    let mut t = from;
    let mut n = 0;
    while t < to {
        t += step;
        n += 1;
        if n % 500 == 0 && !go() {
            return out;
        }
        let up = alt(t) > min;
        if up && rise.is_none() {
            rise = Some(cross(t - step, t, true));
        } else if !up && let Some(r) = rise.take() {
            let set = cross(t - step, t, false);
            let mut p = Pass { rise: r, set, top: -90.0, ..Default::default() };
            for i in 0..=40 {
                let at = r + (set - r) * i as f64 / 40.0;
                let Some(((az, el), pos)) = look(at) else { continue };
                if i == 0 {
                    p.az = az;
                }
                p.top = p.top.max(el);
                let sun = sun(at);
                if sunlit(pos, sun) && az_alt(place.view(at).dir(sun)).1 < DARK {
                    let seen = p.seen.get_or_insert(Seen { from: at, az, ..Default::default() });
                    (seen.to, seen.top) = (at, seen.top.max(el));
                }
            }
            out.push(p);
        }
    }
    out
}

/// The Sun this far below the horizon makes the sky dark enough to see satellites.
pub const DARK: f64 = -6.0;

/// The next (or current) stretch of dark sky within a day and a half.
pub fn night(place: &Place, from: f64) -> Option<(f64, f64)> {
    let dark = |t: f64| az_alt(place.view(t).dir(sun(t))).1 < DARK;
    let mut start = None;
    for i in 0..=36 * 12 {
        let t = from + i as f64 * 300.0;
        match (dark(t), start) {
            (true, None) => start = Some(t),
            (false, Some(s)) => return Some((s, t)),
            _ => {}
        }
    }
    start.map(|s| (s, from + 36.0 * 3600.0))
}

// ---------------------------------------------------------------- Sun, Moon, planets

/// Paul Schlyter's low-precision formulas: a few arc minutes, less than a pixel here.
struct Kepler {
    n: f64,
    i: f64,
    w: f64,
    a: f64,
    e: f64,
    m: f64,
}

impl Kepler {
    /// (longitude, latitude, distance) in degrees along the ecliptic, and `a`'s unit.
    fn place(&self) -> (f64, f64, f64) {
        let m = self.m.rem_euclid(360.0) * DEG;
        let mut e = m + self.e * m.sin() * (1.0 + self.e * m.cos());
        for _ in 0..6 {
            e -= (e - self.e * e.sin() - m) / (1.0 - self.e * e.cos());
        }
        let (x, y) = (self.a * (e.cos() - self.e), self.a * (1.0 - self.e * self.e).sqrt() * e.sin());
        let (r, u) = (x.hypot(y), y.atan2(x) + self.w * DEG);
        let (n, i) = (self.n * DEG, self.i * DEG);
        let v = [n.cos() * u.cos() - n.sin() * u.sin() * i.cos(), n.sin() * u.cos() + n.cos() * u.sin() * i.cos(), u.sin() * i.sin()];
        (v[1].atan2(v[0]) / DEG, v[2].asin() / DEG, r)
    }
}

/// Schlyter's day number.
fn day(t: f64) -> f64 {
    days_j2000(t) + 1.5
}
fn sun_orbit(d: f64) -> Kepler {
    Kepler { n: 0.0, i: 0.0, w: 282.9404 + 4.70935e-5 * d, a: 1.0, e: 0.016709 - 1.151e-9 * d, m: 356.0470 + 0.9856002585 * d }
}
fn ecliptic_to_equator(v: V3, d: f64) -> V3 {
    let (s, c) = ((23.4393 - 3.563e-7 * d) * DEG).sin_cos();
    [v[0], v[1] * c - v[2] * s, v[1] * s + v[2] * c]
}
fn scaled((lon, lat, r): (f64, f64, f64)) -> V3 {
    vec(lon, lat).map(|x| x * r)
}
/// Equatorial unit vector to the Sun.
pub fn sun(t: f64) -> V3 {
    let d = day(t);
    unit(ecliptic_to_equator(scaled(sun_orbit(d).place()), d))
}

#[derive(Clone, Copy, PartialEq, Debug)]
pub enum Body {
    Sun,
    Moon,
    Venus,
    Jupiter,
    Mars,
    Saturn,
    Mercury,
}
pub const BODIES: [Body; 7] = [Body::Sun, Body::Moon, Body::Venus, Body::Jupiter, Body::Mars, Body::Saturn, Body::Mercury];

impl Body {
    pub fn name(self) -> &'static str {
        match self {
            Body::Sun => "Sun",
            Body::Moon => "Moon",
            Body::Venus => "Venus",
            Body::Jupiter => "Jupiter",
            Body::Mars => "Mars",
            Body::Saturn => "Saturn",
            Body::Mercury => "Mercury",
        }
    }

    fn orbit(self, d: f64) -> Kepler {
        let k = |n: [f64; 2], i: [f64; 2], w: [f64; 2], a: f64, e: [f64; 2], m: [f64; 2]| {
            let at = |c: [f64; 2]| c[0] + c[1] * d;
            Kepler { n: at(n), i: at(i), w: at(w), a, e: at(e), m: at(m) }
        };
        match self {
            Body::Sun => sun_orbit(d),
            Body::Moon => k([125.1228, -0.0529538083], [5.1454, 0.0], [318.0634, 0.1643573223], 60.2666, [0.0549, 0.0], [115.3654, 13.0649929509]),
            Body::Mercury => k([48.3313, 3.24587e-5], [7.0047, 5e-8], [29.1241, 1.01444e-5], 0.387098, [0.205635, 5.59e-10], [168.6562, 4.0923344368]),
            Body::Venus => k([76.6799, 2.4659e-5], [3.3946, 2.75e-8], [54.891, 1.38374e-5], 0.72333, [0.006773, -1.302e-9], [48.0052, 1.6021302244]),
            Body::Mars => k([49.5574, 2.11081e-5], [1.8497, -1.78e-8], [286.5016, 2.92961e-5], 1.523688, [0.093405, 2.516e-9], [18.6021, 0.5240207766]),
            Body::Jupiter => k([100.4542, 2.76854e-5], [1.303, -1.557e-7], [273.8777, 1.64505e-5], 5.20256, [0.048498, 4.469e-9], [19.895, 0.0830853001]),
            Body::Saturn => k([113.6634, 2.3898e-5], [2.4886, -1.081e-7], [339.3939, 2.97661e-5], 9.55475, [0.055546, -9.499e-9], [316.967, 0.0334442282]),
        }
    }

    /// Horizon vector to the body; only its direction means anything.
    pub fn look(self, t: f64, h: &Horizon) -> V3 {
        let d = day(t);
        if self == Body::Sun {
            return h.dir(sun(t));
        }
        let o = self.orbit(d);
        let (mut lon, mut lat, mut r) = o.place();
        let sin = |deg: f64| (deg * DEG).sin();
        let cos = |deg: f64| (deg * DEG).cos();
        let (mj, ms) = (Body::Jupiter.orbit(d).m, Body::Saturn.orbit(d).m);
        match self {
            Body::Moon => {
                let s = sun_orbit(d);
                let (ms, mm) = (s.m, o.m);
                let l = mm + o.w + o.n;
                let (e, f) = (l - ms - s.w, l - o.n);
                lon += -1.274 * sin(mm - 2.0 * e) + 0.658 * sin(2.0 * e) - 0.186 * sin(ms) - 0.059 * sin(2.0 * mm - 2.0 * e)
                    - 0.057 * sin(mm - 2.0 * e + ms) + 0.053 * sin(mm + 2.0 * e) + 0.046 * sin(2.0 * e - ms) + 0.041 * sin(mm - ms)
                    - 0.035 * sin(e) - 0.031 * sin(mm + ms) - 0.015 * sin(2.0 * f - 2.0 * e) + 0.011 * sin(mm - 4.0 * e);
                lat += -0.173 * sin(f - 2.0 * e) - 0.055 * sin(mm - f - 2.0 * e) - 0.046 * sin(mm + f - 2.0 * e)
                    + 0.033 * sin(f + 2.0 * e) + 0.017 * sin(2.0 * mm + f);
                r += -0.58 * cos(mm - 2.0 * e) - 0.46 * cos(2.0 * e);
                // Close enough that it matters where on Earth you stand.
                return h.pos(ecliptic_to_equator(scaled((lon, lat, r * A)), d));
            }
            Body::Jupiter => {
                lon += -0.332 * sin(2.0 * mj - 5.0 * ms - 67.6) - 0.056 * sin(2.0 * mj - 2.0 * ms + 21.0) + 0.042 * sin(3.0 * mj - 5.0 * ms + 21.0)
                    - 0.036 * sin(mj - 2.0 * ms) + 0.022 * cos(mj - ms) + 0.023 * sin(2.0 * mj - 3.0 * ms + 52.0) - 0.016 * sin(mj - 5.0 * ms - 69.0);
            }
            Body::Saturn => {
                lon += 0.812 * sin(2.0 * mj - 5.0 * ms - 67.6) - 0.229 * cos(2.0 * mj - 4.0 * ms - 2.0) + 0.119 * sin(mj - 2.0 * ms - 3.0)
                    + 0.046 * sin(2.0 * mj - 6.0 * ms - 69.0) + 0.014 * sin(mj - 3.0 * ms + 32.0);
                lat += -0.02 * cos(2.0 * mj - 4.0 * ms - 2.0) + 0.018 * sin(2.0 * mj - 6.0 * ms - 49.0);
            }
            _ => {}
        }
        let (p, s) = (scaled((lon, lat, r)), scaled(sun_orbit(d).place()));
        h.dir(ecliptic_to_equator([p[0] + s[0], p[1] + s[1], p[2] + s[2]], d))
    }
}

/// How far the Moon is from the Sun in the sky, as the cosine: 1 new, -1 full.
pub fn moon_phase(t: f64, h: &Horizon) -> f64 {
    dot(unit(Body::Moon.look(t, h)), unit(Body::Sun.look(t, h)))
}

/// Star positions are for the year 2000: turn them to the equinox of `t`.
pub fn precess(v: V3, t: f64) -> V3 {
    let c = days_j2000(t) / 36525.0;
    let (zeta, theta) = (0.6406161 * c * DEG, 0.5567530 * c * DEG);
    let a = rot_z(v, -zeta);
    let (s, k) = theta.sin_cos();
    rot_z([k * a[0] - s * a[2], a[1], s * a[0] + k * a[2]], -zeta)
}

// ---------------------------------------------------------------- the clock on the wall

pub fn now() -> f64 {
    std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0.0, |d| d.as_secs_f64())
}
pub fn parse_time(s: &str) -> Option<f64> {
    chrono::DateTime::parse_from_rfc3339(s).ok().map(|d| d.timestamp() as f64)
}
fn local(t: f64) -> libc::tm {
    let t = t as libc::time_t;
    unsafe {
        let mut tm = std::mem::zeroed();
        libc::localtime_r(&t, &mut tm);
        tm
    }
}
/// "6:09 AM"
pub fn clock(t: f64) -> String {
    let tm = local(t);
    format!("{}:{:02} {}", (tm.tm_hour + 11) % 12 + 1, tm.tm_min, if tm.tm_hour < 12 { "AM" } else { "PM" })
}
pub const MONTHS: [&str; 12] = ["Jan", "Feb", "Mar", "Apr", "May", "Jun", "Jul", "Aug", "Sep", "Oct", "Nov", "Dec"];
/// "Today", "Tomorrow" or "Wed 30 Dec"
pub fn date(t: f64) -> String {
    let (a, b) = (local(now()), local(t));
    let same = |x: &libc::tm| (x.tm_year, x.tm_yday) == (b.tm_year, b.tm_yday);
    if same(&a) {
        "Today".into()
    } else if same(&local(now() + 86400.0)) {
        "Tomorrow".into()
    } else {
        format!("{} {} {}", ["Sun", "Mon", "Tue", "Wed", "Thu", "Fri", "Sat"][b.tm_wday as usize % 7], b.tm_mday, MONTHS[b.tm_mon as usize % 12])
    }
}
/// "January 2027"
pub fn month(t: f64) -> String {
    const LONG: [&str; 12] = ["January", "February", "March", "April", "May", "June", "July", "August", "September", "October", "November", "December"];
    let tm = local(t);
    format!("{} {}", LONG[tm.tm_mon as usize % 12], tm.tm_year + 1900)
}

#[cfg(test)]
pub mod tests {
    use super::*;

    const ISS_ELEMENTS: &str = r#"{"OBJECT_NAME": "ISS (ZARYA)", "OBJECT_ID": "1998-067A", "EPOCH": "2026-12-27T15:16:57.428256", "MEAN_MOTION": 15.50019224,
        "ECCENTRICITY": 0.00065181, "INCLINATION": 51.6323, "RA_OF_ASC_NODE": 62.597, "ARG_OF_PERICENTER": 173.8499, "MEAN_ANOMALY": 186.2571,
        "EPHEMERIS_TYPE": 0, "CLASSIFICATION_TYPE": "U", "NORAD_CAT_ID": 25544, "ELEMENT_SET_NO": 999, "REV_AT_EPOCH": 60174, "BSTAR": 9.9677441e-05,
        "MEAN_MOTION_DOT": 5.241e-05, "MEAN_MOTION_DDOT": 0}"#;

    pub fn iss() -> Sat {
        Sat::new(&serde_json::from_str(ISS_ELEMENTS).unwrap()).unwrap()
    }
    fn cairo() -> Place {
        Place::new(30.0444, 31.2357)
    }
    fn close(got: (f64, f64), want: (f64, f64), by: f64, what: &str) {
        let away = dot(from_az_alt(got.0, got.1), from_az_alt(want.0, want.1)).min(1.0).acos().to_degrees();
        assert!(away < by, "{what}: {got:?}, expected {want:?}");
    }

    // Expected values: astronomy-engine and satellite.js, as used by Sloppy Web.
    #[test]
    fn planets_and_stars_are_where_they_should_be() {
        for (time, bodies, sirius, phase) in [
            ("2026-12-29T01:00:00Z", [(91.802, -48.780), (137.136, 55.758), (105.018, -3.335), (162.015, 72.724), (134.044, 64.283), (297.735, -37.275), (95.071, -47.359)], (226.738, 28.053), 248.34f64),
            ("2027-06-15T18:30:00Z", [(311.258, -17.325), (167.588, 36.344), (322.595, -28.989), (272.297, 26.803), (252.113, 40.565), (13.027, -51.523), (302.092, -10.478)], (265.020, -26.150), 142.76),
        ] {
            let t = parse_time(time).unwrap();
            let h = cairo().view(t);
            for (b, want) in BODIES.iter().zip(bodies) {
                close(az_alt(b.look(t, &h)), want, 0.1, b.name());
            }
            close(az_alt(h.dir(precess(vec(101.287, -16.716), t))), sirius, 0.02, "Sirius");
            assert!((moon_phase(t, &h) - phase.to_radians().cos()).abs() < 0.02);
        }
    }

    #[test]
    fn the_space_station_is_where_it_should_be() {
        let (s, t) = (iss(), parse_time("2026-12-30T04:10:00Z").unwrap());
        let (p, v) = s.at(t).unwrap();
        let (lat, lon, height) = geodetic(to_ground(p, t));
        assert!((lat - 39.942).abs() < 0.01 && (lon - 27.657).abs() < 0.01 && (height - 417.64).abs() < 0.5, "{lat} {lon} {height}");
        assert!((norm(v) - 7.667).abs() < 0.001);
        let l = cairo().view(t).pos(p);
        close(az_alt(l), (344.439, 14.232), 0.02, "ISS");
        assert!((norm(l) - 1252.47).abs() < 1.0);
    }

    #[test]
    fn passes_match() {
        let from = parse_time("2026-12-29T01:00:00Z").unwrap();
        let all = passes(&iss(), &cairo(), from, from + 72.0 * 3600.0, 10.0, &|| true);
        let want = [(1798520248.0, 58.10), (1798574364.0, 31.27), (1798580208.0, 18.01), (1798603760.0, 29.26), (1798609599.0, 16.42), (1798657919.0, 15.99)];
        assert_eq!(all.len(), 10);
        for (p, (rise, top)) in all.iter().zip(want) {
            assert!((p.rise - rise).abs() < 3.0 && (p.top - top).abs() < 0.1, "{p:?}");
        }
        assert_eq!(all.iter().enumerate().filter(|p| p.1.seen.is_some()).map(|p| p.0).collect::<Vec<_>>(), [3, 7]);
        let seen = all[7].seen.unwrap();
        assert!((seen.from - 1798687342.0).abs() < 8.0 && (seen.az - 7.27).abs() < 1.0);
    }

    #[test]
    fn names_read_well() {
        assert_eq!(pretty("SL-16 R/B"), "SL-16 rocket body");
        assert_eq!(pretty("ATLAS CENTAUR 2"), "Atlas Centaur 2");
        assert_eq!(pretty("STARLINK-1008"), "Starlink-1008");
        assert_eq!(pretty("GPS BIIF-1  (PRN 25)"), "GPS BIIF-1  (PRN 25)");
    }
}
